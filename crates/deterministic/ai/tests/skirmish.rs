//! The scripted skirmish on the synthetic fixture (M5a): each house deploys
//! its MASON, builds power, a refinery and factories by orders, harvests and
//! produces units, and the game is played to the last side (S-0414). The
//! replay of the recorded orders reproduces the game, also across a save
//! and load.

use std::collections::BTreeMap;

use glasnost_ai::{fixture, skirmish};
use glasnost_rules::layers::Layers;
use glasnost_sim::econ::tech;
use glasnost_sim::rules::Kind;
use glasnost_sim::save;
use glasnost_sim::world::{HouseId, World};

/// Ticks the synthetic game may take at most. A test budget, not a rule:
/// since S-0501 r150 claim 29 (an aircraft outside a team at exactly cruise
/// height is processed again after 1 tick), the synthetic game ends at tick
/// 43 618 with house 1 the winner (before: 26 793, house 0), its last fights
/// being jet sorties between the pad and the target.
const LIMIT: i32 = 60_000; // nocite: a test budget with margin over the measured end, not a behaviour

/// The seed of the synthetic game.
const SEED: u32 = 5;

/// The seed of the naval game: the plain game's, not one picked for
/// passing. On the island map (`fixture::map_islands`, M8 step B9) no land
/// war ends the game before the ships meet, and all of the seeds 1 to 32
/// pass (on `fixture::map_naval` 18 did once the refinery stood beside the
/// field, M8 step B8).
const NAVAL_SEED: u32 = SEED;

fn run_for(ticks: i32) -> skirmish::Run {
    skirmish::run(
        fixture::rules(),
        &fixture::map(),
        "synthetic-skirmish",
        fixture::catalogue(),
        fixture::setup(SEED),
        &fixture::plan(),
        ticks,
    )
    .expect("the synthetic skirmish loads")
}

/// The house's objects on the map by type name.
fn counts(w: &World, h: u8) -> BTreeMap<String, usize> {
    let r = w.rules();
    let mut out = BTreeMap::new();
    for o in w
        .objects
        .values()
        .filter(|o| o.owner == Some(HouseId(h)) && o.on_map && o.health > 0)
    {
        let t = tech::type_of(o);
        let name = match t.kind {
            Kind::Building => r.buildings.get(t.index as usize).map(|b| b.name.clone()),
            Kind::Vehicle => r.vehicles.get(t.index as usize).map(|u| u.name.clone()),
            Kind::Infantry => r.infantry.get(t.index as usize).map(|u| u.name.clone()),
            _ => None,
        };
        if let Some(n) = name {
            *out.entry(n).or_default() += 1;
        }
    }
    out
}

// The game is played through orders to the last side, and every house
// went through the M5a loop on the way.
#[test]
#[ignore = "long in debug builds; run in release (`cargo test --release -p glasnost-ai -- --include-ignored`)"]
fn plays_to_the_last_side() {
    let run = run_for(LIMIT);
    assert!(run.over, "the game is over within {LIMIT} ticks");
    assert!(run.winner.is_some(), "one house won");
    // Replaying the orders, watch each house's highest counts and credits.
    let mut most: [BTreeMap<String, usize>; 2] = Default::default();
    let mut credit_rises = [0u32; 2];
    let mut last_credits = [i32::MAX; 2];
    let world = run
        .replay
        .run(
            fixture::rules(),
            &fixture::map(),
            fixture::catalogue(),
            |w| {
                for h in 0..2u8 {
                    for (k, v) in counts(w, h) {
                        let e = most[usize::from(h)].entry(k).or_default();
                        *e = (*e).max(v);
                    }
                    let c = w.houses[usize::from(h)].credits;
                    if c > last_credits[usize::from(h)] {
                        credit_rises[usize::from(h)] += 1;
                    }
                    last_credits[usize::from(h)] = c;
                }
            },
        )
        .expect("the replay runs");
    for h in 0..2 {
        for name in [
            "YARD",
            "POWERPLANT",
            "REFINERY",
            "PARADEGROUND",
            "FOUNDRY",
            "MINER",
        ] {
            assert!(
                most[h].get(name).copied().unwrap_or(0) >= 1,
                "house {h} had a {name}: {:?}",
                most[h]
            );
        }
        let army = most[h].get("GUNNER").copied().unwrap_or(0)
            + most[h].get("WALKER").copied().unwrap_or(0);
        assert!(army >= 3, "house {h} produced an army: {:?}", most[h]);
        assert!(credit_rises[h] > 0, "house {h} was paid for ore");
    }
    // The replay reproduces the game without the scripts.
    assert_eq!(save::state_hash(&world), save::state_hash(&run.world));
}

// A save in mid-game, loaded and continued, ends in the same state.
#[test]
#[ignore = "long in debug builds; run in release (`cargo test --release -p glasnost-ai -- --include-ignored`)"]
fn save_and_load_mid_game() {
    let run = run_for(LIMIT);
    let rep = &run.replay;
    let mut w = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &rep.setup,
    )
    .expect("loads");
    rep.run_on(&mut w, rep.ticks / 2, |_| {});
    let bytes = save::save(&w);
    let mut loaded =
        save::load(&bytes, fixture::rules(), fixture::catalogue()).expect("the save loads");
    assert_eq!(save::state_hash(&loaded), save::state_hash(&w));
    rep.run_on(&mut loaded, rep.ticks, |_| {});
    assert_eq!(save::state_hash(&loaded), save::state_hash(&run.world));
}

// The opening: both MASONs deploy by order and a build order follows.
#[test]
fn opening_by_orders() {
    let run = run_for(300);
    for h in 0..2u8 {
        let c = counts(&run.world, h);
        assert_eq!(c.get("YARD"), Some(&1), "house {h}: {c:?}");
        assert_eq!(c.get("MASON"), None, "house {h}: {c:?}");
    }
    assert!(
        run.replay
            .orders
            .iter()
            .any(|o| matches!(o.2, glasnost_sim::orders::Order::Build { .. })),
        "a build order was issued"
    );
}

// The tech climb: with the base standing, each house builds the chain
// SCANNER then LAB that unlocks the long-range launcher LOBBER, builds launchers
// and fires their rockets (S-0506) in play. It is played on the island map
// (`fixture::map_islands`, as the naval game since M8 step B9) at the
// plain seed, so that no land war ends the game before the climb: since
// the M8 AI seams a guard unit drops a target it may not hurt, the waves
// are stronger, and on the open map the game was won (about tick 13 600)
// before either house got to the launcher (about tick 16 000 before).
// Since sim issues S15 (#229, S-0309 r142 claim 23 (a): the attack-move
// search starts *attack* with the readiness start) the island war went
// otherwise and house 0's war factory was lost between ticks 17 000 and
// 18 000, with its launcher on the line. So house 1 is now kept on its
// island ([`climb_rules`]): only house 0 may build what crosses the water or
// strikes across it. House 1 still climbs to LAB, and its waves wait on its
// own shore, within the launcher's range of house 0's shore. Since sim
// issues S18 (#263, S-0212 r100 claim 20: the refresh as the last stored
// step begins keeps the old step and takes the track from the new path's
// second step) the game went otherwise from tick 12 080 (a house 1 vehicle
// took a curve where it had driven straight): house 0's two boats destroyed
// house 1's war factory, pillbox and power plant between ticks 17 000 and
// 17 700, house 1's waves were gone by tick 23 000, and house 0 won at tick
// 37 168 with its launcher never within 18 cells of an enemy, so no rocket
// flew. So the naval yard and its boat are now closed to both houses (the
// naval game is played by `builds_a_navy_on_a_water_map`), and house 1's
// waves again wait on its shore until the launchers fire at them.
#[test]
#[ignore = "long in debug builds; run in release (`cargo test --release -p glasnost-ai -- --include-ignored`)"]
fn climbs_to_the_launcher_and_fires() {
    let map = fixture::map_islands();
    let rules = climb_rules();
    let run = skirmish::run(
        rules.clone(),
        &map,
        "synthetic-climb",
        fixture::catalogue(),
        fixture::setup(SEED),
        &fixture::plan(),
        LIMIT,
    )
    .expect("the climb skirmish loads");
    let mut most: [BTreeMap<String, usize>; 2] = Default::default();
    let mut first: [BTreeMap<String, i32>; 2] = Default::default();
    let mut rockets = 0usize;
    run.replay
        .run(rules, &map, fixture::catalogue(), |w| {
            for h in 0..2u8 {
                for (k, v) in counts(w, h) {
                    let e = most[usize::from(h)].entry(k.clone()).or_default();
                    *e = (*e).max(v);
                    first[usize::from(h)].entry(k).or_insert(w.tick);
                }
            }
            rockets += w
                .objects
                .values()
                .filter(|o| o.on_map && o.rocket.as_ref().is_some_and(|r| r.phase.is_some()))
                .count();
        })
        .expect("the replay runs");
    let mut launchers = 0;
    for h in 0..2 {
        let f = &first[h];
        if let (Some(r), Some(t)) = (f.get("SCANNER"), f.get("LAB")) {
            assert!(r < t, "house {h}: SCANNER before LAB: {f:?}");
        }
        if let (Some(t), Some(l)) = (f.get("LAB"), f.get("LOBBER")) {
            assert!(t < l, "house {h}: LAB before LOBBER: {f:?}");
        }
        launchers += most[h].get("LOBBER").copied().unwrap_or(0);
    }
    assert!(launchers > 0, "a house built a launcher: {most:?}");
    assert!(rockets > 0, "a rocket flew");
}

/// The climb's rules: the skirmish rules with the naval yard and its boat
/// closed to both houses, and every other type that crosses the island
/// map's water or strikes across it open to house 0's country (Alphaland)
/// only. These are the hovercraft, the hovering transport, the aircraft pad
/// and its jet, the missile silo and the launcher. What house 1 keeps cannot
/// reach house 0's island: its ground units and wheeled transport keep to
/// their own island, and the gun (5.5 cells) is short of the 9-column
/// strait.
fn climb_rules() -> std::sync::Arc<glasnost_sim::rules::SimRules> {
    let mut r = fixture::ruleset();
    // spec: S-0407 claim 5 (c) (a required list of only unknown names is an empty set: no house may build the type)
    let nobody = || Some(vec!["Nowhere".to_string()]);
    r.sim
        .buildings
        .get_mut("NAVY")
        .expect("the naval yard")
        .econ
        .required_houses = nobody();
    r.sim
        .vehicles
        .get_mut("BOAT")
        .expect("the boat")
        .econ
        .required_houses = nobody();
    let only_alpha = || Some(vec!["Alphaland".to_string()]);
    // spec: S-0407 claim 5 (b) (a required list refuses a type unless the house's country is in it)
    for n in ["HELIPAD", "SILO"] {
        r.sim
            .buildings
            .get_mut(n)
            .expect("a climb building")
            .econ
            .required_houses = only_alpha();
    }
    for n in ["HOVERCRAFT", "LIFT", "LOBBER"] {
        r.sim
            .vehicles
            .get_mut(n)
            .expect("a climb vehicle")
            .econ
            .required_houses = only_alpha();
    }
    r.sim
        .aircraft
        .get_mut("JET")
        .expect("the jet")
        .econ
        .required_houses = only_alpha();
    std::sync::Arc::new(glasnost_sim::rules::SimRules::new(&r, "synthetic-skirmish"))
}

// On a map of two islands the houses build a naval yard on the sea, then
// ships, and send the ships to the water off the enemy base; ships fight
// and sink. One fixed seed is played; `naval_seed_sweep` reports how many
// seeds of a range show all of it.
#[test]
#[ignore = "long in debug builds; run in release (`cargo test --release -p glasnost-ai -- --include-ignored`)"]
fn builds_a_navy_on_a_water_map() {
    navy_game(NAVAL_SEED, Layers::REFERENCE).unwrap_or_else(|e| panic!("seed {NAVAL_SEED}: {e:?}"));
}

// spec: S-0404 claim 13, S-0211 claims 10 and 12, S-0504 claim 4.
// design: C7-P7. Check the entire voyage under the client's default layer,
// including production, movement, combat and the replay of the game.
#[test]
#[ignore = "long in debug builds; run in release with the naval skirmish"]
fn ships_stay_on_water_and_fight_with_play_fixes() {
    navy_game(NAVAL_SEED, Layers::PLAY_FIXES)
        .unwrap_or_else(|e| panic!("seed {NAVAL_SEED}: {e:?}"));
}

/// The pass count of `navy_game` over a range of seeds
/// (`GLASNOST_SWEEP=1-32 cargo test --release -p glasnost-ai --test skirmish naval_seed_sweep -- --ignored --nocapture`).
#[test]
#[ignore = "a sweep of whole games; set GLASNOST_SWEEP=<from>-<to>"]
#[allow(clippy::disallowed_methods, clippy::disallowed_macros)] // a local diagnostic: reads the host environment and prints, no simulation
fn naval_seed_sweep() {
    let range = std::env::var("GLASNOST_SWEEP").unwrap_or_else(|_| "1-8".into());
    let (a, b) = range.split_once('-').expect("GLASNOST_SWEEP=<from>-<to>");
    let (a, b): (u32, u32) = (a.parse().expect("from"), b.parse().expect("to"));
    let mut passed = 0;
    let mut failing: BTreeMap<String, u32> = BTreeMap::new();
    for seed in a..=b {
        match navy_game(seed, Layers::REFERENCE) {
            Ok(()) => passed += 1,
            Err(e) => {
                println!("seed {seed}: {e:?}");
                for c in e {
                    *failing.entry(c).or_default() += 1;
                }
            }
        }
    }
    println!(
        "naval games passing: {passed} of {}; failing claims: {failing:?}",
        b - a + 1
    );
}

/// One seed's naval game, checked; the error names the first claim that fails.
fn navy_game(seed: u32, layers: Layers) -> Result<(), Vec<String>> {
    use glasnost_sim::rules::SimRules;
    use std::sync::Arc;
    let mut r = fixture::ruleset();
    r.globals.quirks = layers.apply_quirks(r.globals.quirks).unwrap();
    let rules = Arc::new(SimRules::new(&r, "synthetic-skirmish"));
    let map = fixture::map_islands();
    let run = skirmish::run(
        rules.clone(),
        &map,
        "synthetic-naval",
        fixture::catalogue(),
        fixture::setup(seed),
        &fixture::plan(),
        LIMIT,
    )
    .expect("the naval skirmish loads");
    let mut most: [BTreeMap<String, usize>; 2] = Default::default();
    let mut yard_on_water = true;
    let mut ships_on_water = true;
    let mut furthest = [0i32; 2];
    let mut ship_fired = false;
    let mut sunk = 0usize;
    let mut sinking_seen = std::collections::BTreeSet::new();
    run.replay
        .run(rules, &map, fixture::catalogue(), |w| {
            for h in 0..2u8 {
                for (k, v) in counts(w, h) {
                    let e = most[usize::from(h)].entry(k).or_default();
                    *e = (*e).max(v);
                }
            }
            let r = w.rules();
            for o in w.objects.values().filter(|o| o.on_map) {
                let t = tech::type_of(o);
                let name = match t.kind {
                    Kind::Building => r.buildings.get(t.index as usize).map(|b| b.name.as_str()),
                    Kind::Vehicle => r.vehicles.get(t.index as usize).map(|u| u.name.as_str()),
                    _ => None,
                };
                let Some(h) = o.owner else { continue };
                match name {
                    Some("NAVY") => {
                        let c = o.pos.cell();
                        let (fw, fh) = o.foundation;
                        for dx in 0..fw {
                            for dy in 0..fh {
                                let k = glasnost_map::CellXY::new(c.x + dx, c.y + dy);
                                yard_on_water &= map
                                    .cells
                                    .get(k)
                                    .is_some_and(|x| x.tile == fixture::WATER_TILE);
                            }
                        }
                    }
                    Some("BOAT") => {
                        ships_on_water &= map
                            .cells
                            .get(o.pos.cell())
                            .is_some_and(|x| x.tile == fixture::WATER_TILE);
                        let i = usize::from(h.0);
                        // How far east (house 0) or west (house 1) of its start the ship got.
                        let x = o.pos.cell().x - fixture::at(0, 0).x;
                        let gone = if i == 0 { x } else { -x };
                        furthest[i] = furthest[i].max(gone);
                        ship_fired |= o.target.is_some();
                        if glasnost_sim::naval::sinking(w, o.id) && sinking_seen.insert(o.id) {
                            sunk += 1;
                        }
                    }
                    _ => {}
                }
            }
        })
        .expect("the replay runs");
    // Every claim is checked, so a sweep can say which ones fail how often.
    let mut failed: Vec<String> = Vec::new();
    if !yard_on_water {
        failed.push("every naval yard stands on water".into());
    }
    if !ships_on_water {
        failed.push("every ship stays on water".into());
    }
    for name in ["NAVY", "BOAT"] {
        if !most.iter().any(|m| m.get(name).copied().unwrap_or(0) > 0) {
            failed.push(format!("a house built {name}"));
        }
    }
    // The hovercraft (S-0503) needs a lab, which comes after the naval yard; most games end
    // before it is built, so `builds_a_hovercraft_once_a_naval_yard_and_a_lab_stand` (ai.rs) checks it.
    if !furthest.iter().any(|&d| d > 0) {
        failed.push(format!("a ship crossed towards the enemy: {furthest:?}"));
    }
    if !ship_fired {
        failed.push("a ship took a target".into());
    }
    // spec: S-0504 claim 4 (a killed ship on water sinks)
    if sunk == 0 {
        failed.push("a ship sank".into());
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed)
    }
}

// The houses climb to an aircraft pad, build planes on it, send idle
// planes with ammunition against seen enemies, and the planes fly back to
// their pads and rearm (S-0501 claims 21 to 30).
#[test]
#[ignore = "long in debug builds; run in release (`cargo test --release -p glasnost-ai -- --include-ignored`)"]
fn flies_aircraft_from_pads() {
    let run = run_for(LIMIT);
    let mut most: [BTreeMap<String, usize>; 2] = Default::default();
    // Per plane: seen in the air with a target, spent a round, back on the
    // ground after that, rearmed there.
    #[derive(Default)]
    struct Seen {
        attacked: bool,
        spent: bool,
        landed: bool,
        rearmed: bool,
    }
    let mut planes: BTreeMap<u32, Seen> = BTreeMap::new();
    run.replay
        .run(
            fixture::rules(),
            &fixture::map(),
            fixture::catalogue(),
            |w| {
                for h in 0..2u8 {
                    for (k, v) in counts(w, h) {
                        let e = most[usize::from(h)].entry(k).or_default();
                        *e = (*e).max(v);
                    }
                }
                let jet = w.rules().index_of(Kind::Aircraft, "JET");
                for o in w
                    .objects
                    .values()
                    .filter(|o| o.on_map && o.kind == Kind::Aircraft && Some(o.type_index) == jet)
                {
                    let s = planes.entry(o.id.0).or_default();
                    let up = glasnost_sim::air::in_the_air(w, o.id);
                    if up && o.target.is_some() {
                        s.attacked = true;
                    }
                    if o.combat.ammo < 2 {
                        s.spent = true;
                    }
                    if s.spent && !up && glasnost_sim::air::on_ground(w, o.id) {
                        s.landed = true;
                        if o.combat.ammo == 2 {
                            s.rearmed = true;
                        }
                    }
                }
            },
        )
        .expect("the replay runs");
    let pads: usize = most
        .iter()
        .map(|m| m.get("HELIPAD").copied().unwrap_or(0))
        .sum();
    assert!(pads > 0, "a house built a pad: {most:?}");
    assert!(!planes.is_empty(), "a house built planes: {most:?}");
    assert!(planes.values().any(|s| s.attacked), "a plane attacked");
    assert!(planes.values().any(|s| s.spent), "a plane fired");
    assert!(planes.values().any(|s| s.landed), "a plane came back down");
    assert!(planes.values().any(|s| s.rearmed), "a plane rearmed");
}
