//! Real games over the simulated network: every peer runs its own
//! `glasnost_ai::game::Game` on the synthetic skirmish (invented rules and
//! map, `glasnost_ai::fixture`), some persons' slots played by scripted
//! orders, some by a brain of our AI on the person's own peer (its orders
//! cross the network like a person's), and the computer slots by our AI
//! inside the tick on every peer. Under bad links every peer's state hash
//! after every tick equals the others' and a single-process run of the same
//! orders. Our own netcode; no spec applies.

mod common;

use std::collections::BTreeMap;

use common::{Harness, bad_link, human_slots};
use glasnost_ai::brain::Brain;
use glasnost_ai::fixture;
use glasnost_ai::game::Game;
use glasnost_map::Map;
use glasnost_net::simnet::SplitMix;
use glasnost_net::{Config, Params, Simulation, SlotKind, StartInfo};
use glasnost_sim::econ::setup::{self, Player, Settings};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::world::{GameSetup, HouseId, Target};

const TICK_MS: u32 = 33;

/// Who plays a seat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seat {
    /// A person, by scripted orders.
    Scripted,
    /// A person, by a brain of our AI on the person's peer.
    Brained,
    /// A computer player.
    Computer,
}

/// The synthetic skirmish map with six more start waypoints.
fn map8() -> Map {
    let mut m = fixture::map();
    for (k, dx, dy) in [
        (2u16, -14, -18),
        (3, 14, 18),
        (4, -14, 18),
        (5, 14, -18),
        (6, 0, -24),
        (7, 0, 24),
    ] {
        let c = fixture::at(dx, dy);
        m.waypoints.insert(k, (c.x as i16, c.y as i16));
    }
    m
}

fn setup_of(seats: &[Seat], seed: u32) -> GameSetup {
    let players: Vec<Player> = seats
        .iter()
        .enumerate()
        .map(|(i, &s)| Player {
            name: format!("P{i}"),
            country: if i % 2 == 0 { "Alphaland" } else { "Betaland" }.into(),
            start: Some(i as u32),
            ai: s == Seat::Computer,
            values: Default::default(),
        })
        .collect();
    setup::skirmish(&fixture::rules(), &players, Settings::default(), 0, seed)
}

fn game(map: &Map, setup: &GameSetup) -> Game {
    Game::new(
        fixture::rules(),
        map,
        "synthetic-8",
        fixture::catalogue(),
        setup.clone(),
    )
    .expect("the synthetic skirmish loads")
}

/// A person's scripted orders: deploy the first vehicle early, then now and
/// then send one of the house's units somewhere.
fn scripted(g: &Game, house: HouseId, tick: u32, rng: &mut SplitMix) -> Vec<Order> {
    let units: Vec<_> = g
        .world
        .objects
        .iter()
        .filter(|(_, o)| {
            o.owner == Some(house)
                && o.on_map
                && o.health > 0
                && matches!(o.kind, Kind::Vehicle | Kind::Infantry)
        })
        .map(|(&id, o)| (id, o.kind))
        .collect();
    let mut out = Vec::new();
    if tick == 3
        && let Some(&(id, _)) = units.iter().find(|(_, k)| *k == Kind::Vehicle)
    {
        out.push(Order::Deploy { actor: id });
    }
    if tick.is_multiple_of(17) && !units.is_empty() {
        let (id, _) = units[rng.below(units.len() as u64) as usize];
        let dx = rng.below(41) as i32 - 20;
        let dy = rng.below(41) as i32 - 20;
        out.push(Order::Behaviour {
            actor: id,
            behaviour: Behaviour::Move,
            attack_move: rng.below(2) == 0,
            target: None,
            dest: Some(Target::Cell(fixture::at(dx, dy))),
        });
    }
    out
}

/// Plays `seats` over a bad network for `ticks` ticks and checks every
/// peer, tick by tick, against the others and a single-process run.
fn play(seats: &[Seat], seed: u64, ticks: u32, params: Params) -> Harness<Game> {
    let map = map8();
    let setup = setup_of(seats, seed as u32);
    let rules = fixture::rules();
    let info = StartInfo::new("test-build", &rules.hash, "synthetic-8", &setup, params);
    for (slot, seat) in info.slots.iter().zip(seats) {
        assert_eq!(slot.kind == SlotKind::Computer, *seat == Seat::Computer);
    }
    let mut rng = SplitMix::new(seed);
    let mut h = Harness::new(
        &info,
        Config::new(TICK_MS),
        seed,
        bad_link(&mut rng),
        || game(&map, &setup),
    );
    let humans = human_slots(&info);
    for &a in &humans {
        for &b in &humans {
            if a != b {
                h.net.set_link(a, b, bad_link(&mut rng));
            }
        }
    }
    h.hash_every_tick = true;
    let start = game(&map, &setup);
    let mut brains: BTreeMap<u8, Brain> = BTreeMap::new();
    let mut rngs: BTreeMap<u8, SplitMix> = BTreeMap::new();
    for &s in &humans {
        let house = HouseId(info.slots[usize::from(s)].house);
        match seats[usize::from(s)] {
            Seat::Brained => {
                brains.insert(s, Brain::new(&start.world, &map, house));
            }
            _ => {
                rngs.insert(s, SplitMix::new(seed * 7 + u64::from(s)));
            }
        }
    }
    let slots = info.slots.clone();
    h.run_ticks(ticks, 600_000, &mut |slot, g: &Game, tick| {
        let house = HouseId(slots[usize::from(slot)].house);
        if let Some(b) = brains.get_mut(&slot) {
            b.think(&g.world)
        } else {
            scripted(
                g,
                house,
                tick,
                rngs.get_mut(&slot).expect("a scripted slot"),
            )
        }
    });
    h.assert_same_schedule();
    h.assert_no_trouble();
    // The single-process run: one game, the same orders on the same ticks.
    let mut one = game(&map, &setup);
    let n = h.peers.iter().map(|p| p.hashes.len()).max().unwrap_or(0);
    let longest = h
        .peers
        .iter()
        .find(|p| p.hashes.len() == n)
        .expect("a peer");
    let mut reference = Vec::new();
    for t in &longest.ticks {
        for a in &t.orders {
            one.issue(a.house, a.order.clone());
        }
        Simulation::step(&mut one);
        reference.push(Simulation::state_hash(&one));
    }
    for p in &h.peers {
        assert_eq!(
            p.hashes[..],
            reference[..p.hashes.len()],
            "slot {} differs from the single-process run",
            p.slot
        );
        assert_eq!(
            p.sim.replay().orders,
            one.replay().orders[..p.sim.replay().orders.len()]
        );
    }
    // The persons' orders crossed the network and were taken by the games.
    let taken = longest
        .ticks
        .iter()
        .flat_map(|t| &t.orders)
        .filter(|a| a.taken)
        .count();
    assert!(taken > 0, "some orders were taken");
    // Computer slots gave no frame orders: each game plays their houses.
    for t in &longest.ticks {
        for a in &t.orders {
            assert_ne!(seats[usize::from(a.slot)], Seat::Computer);
        }
    }
    h
}

fn params() -> Params {
    Params {
        initial_delay: 2,
        min_delay: 1,
        max_delay: 20,
        hash_every: 10,
        ..Params::default()
    }
}

#[test]
fn two_peers_with_a_computer_agree_with_one_game() {
    let h = play(
        &[Seat::Brained, Seat::Computer, Seat::Scripted],
        1,
        240,
        params(),
    );
    assert_eq!(h.peers.len(), 2);
}

#[test]
fn four_peers_agree_with_one_game() {
    play(
        &[
            Seat::Scripted,
            Seat::Brained,
            Seat::Computer,
            Seat::Scripted,
            Seat::Brained,
        ],
        2,
        200,
        params(),
    );
}

#[test]
fn eight_peers_agree_with_one_game() {
    play(
        &[
            Seat::Brained,
            Seat::Scripted,
            Seat::Scripted,
            Seat::Brained,
            Seat::Scripted,
            Seat::Brained,
            Seat::Scripted,
            Seat::Scripted,
        ],
        3,
        120,
        params(),
    );
}

#[test]
fn seeded_sweep_of_small_games() {
    for seed in 4..=7u64 {
        let mut rng = SplitMix::new(seed);
        let n = 2 + rng.below(3) as usize;
        let mut seats: Vec<Seat> = (0..n)
            .map(|_| match rng.below(3) {
                0 => Seat::Scripted,
                1 => Seat::Brained,
                _ => Seat::Computer,
            })
            .collect();
        if seats.iter().filter(|s| **s != Seat::Computer).count() < 2 {
            seats.push(Seat::Scripted);
            seats.push(Seat::Brained);
        }
        play(&seats, seed, 90, params());
    }
}

#[test]
fn upgrade_purchases_cross_the_network_once_for_the_issuing_house() {
    use glasnost_sim::combat::damage::{self, Hit};
    use glasnost_sim::rules::SimRules;
    use glasnost_sim::upgrades::{self, Effect, UpgradeOffer, Upgrades};
    use std::sync::Arc;

    let mut r = fixture::ruleset();
    r.sim.general.upgrades = Some(Upgrades {
        xp_per_kill: 20,
        tanks: vec!["GUNNER".into()],
        offers: vec![UpgradeOffer {
            effect: Effect::TankSpeed,
            cost: 20,
            percent: 5,
        }],
    });
    let rules = Arc::new(SimRules::new(&r, "upgrade-test"));
    let mut setup = setup_of(&[Seat::Scripted, Seat::Scripted], 31);
    setup.skirmish.network = true;
    let info = StartInfo::new("test-build", &rules.hash, "duel", &setup, params());
    let a = HouseId(info.slots[0].house);
    let b = HouseId(info.slots[1].house);
    let mut h = Harness::new(
        &info,
        Config::new(TICK_MS),
        31,
        bad_link(&mut SplitMix::new(31)),
        || {
            let mut game = Game::new(
                rules.clone(),
                &fixture::map(),
                "duel",
                fixture::catalogue(),
                setup.clone(),
            )
            .unwrap();
            let victim = glasnost_sim::testkit::spawn(
                &mut game.world,
                Kind::Vehicle,
                "GUNNER",
                b.0,
                fixture::at(0, 0),
                0,
            );
            damage::apply(
                &mut game.world,
                victim,
                Hit {
                    amount: 10000,
                    warhead: None,
                    distance: 0,
                    attacker: None,
                    house: Some(a),
                    ignore_defences: true,
                    no_escape: true,
                },
            );
            game
        },
    );
    // Both people try the same upgrade twice on the same frame.
    h.hash_every_tick = true;
    h.run_ticks(40, 60_000, &mut |_, _, tick| {
        if tick == 6 {
            vec![Order::BuyUpgrade(Effect::TankSpeed); 2]
        } else {
            Vec::new()
        }
    });
    h.assert_same_schedule();
    h.assert_no_trouble();
    for p in &h.peers {
        let g = &p.sim;
        let account = |house| upgrades::account(&g.world, house).unwrap();
        assert_eq!((account(a).xp, account(b).xp), (0, 0));
        assert!(account(a).owns(Effect::TankSpeed));
        assert!(!account(b).owns(Effect::TankSpeed));
        assert_eq!(g.replay().orders.len(), 1);
        let (save, hash) = g.save_and_state_hash();
        assert!(save == g.save());
        assert_eq!(
            Game::load(&save, rules.clone(), fixture::catalogue())
                .unwrap()
                .state_hash(),
            hash
        );
    }
    assert_eq!(h.peers[0].hashes[..40], h.peers[1].hashes[..40]);
}

#[test]
fn mod_actions_bind_the_issuing_seat_and_survive_snapshot_and_replay() {
    use glasnost_ai::gameplay::Program;
    use glasnost_rules::{de, jsonc};
    use glasnost_sim::mod_actions::{self, ModTarget};
    use glasnost_sim::mod_options::{Entry, ModOptions, Value};
    use glasnost_sim::rules::SimRules;
    use glasnost_sim::save::Replay;
    use glasnost_sim::world::ObjectId;
    use std::sync::Arc;

    let mut r = fixture::ruleset();
    let defs = jsonc::parse(
        r#"{
        "resources": [{"id":"signal","label":"Signal","cap":9,"initial":3}],
        "actions": [
            {"id":"relay","label":"Relay","kind":"doctrine","target":"none",
             "effect":{"grant":{"id":"signal","amount":2}}},
            {"id":"scan","label":"Scan","kind":"ability","target":"cell",
             "requires":["relay"],"cooldown_ticks":8,"charges":2,
             "cost":{"resource":{"id":"signal","amount":4}},"effect":{"reveal":{"radius":3}}},
            {"id":"report","label":"Report","kind":"ability","target":"none",
             "cost":{"resource":{"id":"signal","amount":1}},"effect":"custom"}
        ]
    }"#,
    )
    .unwrap();
    r.sim.general.mod_actions = Some(de::from_node(&defs).unwrap());
    let rules = Arc::new(SimRules::new(&r, "mod-action-room"));
    let scripts = [Program::compile(
        r#"for _, event in ipairs(game.events) do
            if event.action_id == "report" then
                house.add_credits(event.house, game.options.reward)
            end
        end"#,
        &["mod_action"],
        None,
        false,
    )
    .unwrap()];
    let mut setup = setup_of(&[Seat::Scripted, Seat::Scripted], 37);
    setup.skirmish.network = true;
    let make = |reward| {
        let mut game = Game::new(
            rules.clone(),
            &fixture::map(),
            "duel",
            fixture::catalogue(),
            setup.clone(),
        )
        .unwrap();
        game.set_mod_options(
            ModOptions::new(vec![Entry {
                mod_id: "radio".into(),
                key: "reward".into(),
                value: Value::Int(reward),
            }])
            .unwrap(),
        )
        .unwrap();
        assert!(game.validate_action_scripts().is_err());
        game.install_room_scripts(None, &scripts).unwrap();
        game
    };
    let opening = make(15);
    let other = make(16);
    let info = StartInfo::for_game("test-build", &opening, "duel", params(), Some([7; 32]));
    let wrong = StartInfo::for_game("test-build", &other, "duel", params(), Some([7; 32]));
    assert!(info.mismatch(&wrong).is_some());
    let a = HouseId(info.slots[0].house);
    let b = HouseId(info.slots[1].house);
    let mut h = Harness::new(
        &info,
        Config::new(TICK_MS),
        37,
        bad_link(&mut SplitMix::new(37)),
        || make(15),
    );
    let relay = mod_actions::order(0, None, ModTarget::None);
    let scan = mod_actions::order(1, None, ModTarget::Cell(fixture::at(0, 0)));
    let report = mod_actions::order(2, None, ModTarget::None);
    let clean = [relay.clone(), scan.clone(), report.clone()];
    h.hash_every_tick = true;
    h.run_ticks(60, 60_000, &mut |slot, _, tick| match (slot, tick) {
        (0, 6) => vec![scan.clone(), relay.clone(), relay.clone()],
        (0, 20) => vec![scan.clone(), scan.clone()],
        (0, 34) => vec![report.clone()],
        (1, 6) => vec![mod_actions::order(
            0,
            Some(ObjectId(u32::MAX)),
            ModTarget::None,
        )],
        (1, 20) => vec![scan.clone()],
        _ => Vec::new(),
    });
    h.assert_same_schedule();
    h.assert_no_trouble();
    assert_eq!(h.peers[0].hashes[..60], h.peers[1].hashes[..60]);
    for peer in &h.peers {
        let game = &peer.sim;
        assert_eq!(mod_actions::resource(&game.world, a, "signal"), Some(0));
        assert_eq!(mod_actions::resource(&game.world, b, "signal"), Some(3));
        assert_eq!(
            game.world.houses[a.0 as usize].credits,
            opening.world.houses[a.0 as usize].credits + 15
        );
        assert!(game.gameplay_faults().next().is_none());
        let replay = Replay::from_bytes(&game.replay().to_bytes()).unwrap();
        assert_eq!(replay.orders.len(), clean.len());
        for ((_, house, order), expected) in replay.orders.iter().zip(&clean) {
            assert_eq!((*house, order), (a, expected));
        }
        let (save, hash) = game.save_and_state_hash();
        assert!(save == game.save());
        assert!(other.restore_snapshot(&save).is_err());
        assert_eq!(opening.restore_snapshot(&save).unwrap().state_hash(), hash);
        let played = Game::run_replay_with_scripts(
            &replay,
            rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            None,
            &scripts,
            |_| {},
        )
        .unwrap();
        assert_eq!(played.state_hash(), hash);
    }
}
