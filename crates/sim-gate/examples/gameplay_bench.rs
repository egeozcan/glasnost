//! Opt-in gameplay Lua cost on identical, deterministic volleys.
//! cargo run --release --locked -p glasnost-sim-gate --example gameplay_bench
//! Time Game::step only. Compilation, staging shots, hashing, diagnostics and
//! effect checks are outside the timed interval. No wall-clock assertions.

use std::{sync::Arc, time::Instant};

use glasnost_ai::{fixture, game::Game, gameplay::Program};
use glasnost_sim::combat::{effects::Effect, projectile};
use glasnost_sim::gameplay::percent;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::testkit;
use glasnost_sim::world::{ObjectId, Target};

const SEED: u32 = 193;
const ROUNDS: usize = 7;
const WARMUP: usize = 30;
const TICKS: usize = 180;

struct Case {
    name: &'static str,
    targets: usize,
    shots: usize,
    write_targets: usize,
    scripts: Vec<Program>,
}

fn cases() -> Vec<Case> {
    let damage = |code: &str, units| Program::compile(code, &["damaged"], None, units).unwrap();
    let idle = damage("missing()", true); // Any invocation fails the run.
    let timer = Program::compile(
        "memory.n = (memory.n or 0) + #game.units",
        &[],
        Some(15),
        true,
    )
    .unwrap();
    let busy = damage(
        r#"
        memory.n = (memory.n or 0) + #game.events
        if memory.n ~= game.tick * 16 or game.dropped ~= 0 then missing() end
        for _, e in ipairs(game.events) do unit.set_firepower(e.unit, 100 + game.tick % 2) end
    "#,
        false,
    );
    let storm = damage(
        r#"
        if #game.units ~= 256 or not game.units_truncated or #game.events ~= 128
            or game.dropped ~= 32 then missing() end
        memory.n = (memory.n or 0) + #game.events
        -- Each script must see the previous script's committed change.
        local delta = 2 * (game.tick % 2) - 1
        for _, e in ipairs(game.events) do unit.set_firepower(e.unit, e.unit.firepower + delta) end
    "#,
        true,
    );
    let case = |name, targets, shots, write_targets, scripts| Case {
        name,
        targets,
        shots,
        write_targets,
        scripts,
    };
    vec![
        case("quiet / base", 16, 0, 0, vec![]),
        case("quiet / idle", 16, 0, 0, vec![idle]),
        case("quiet / timer", 16, 0, 0, vec![timer]),
        case("16 hits / base", 16, 16, 0, vec![]),
        case("16 hits / no-op", 16, 16, 0, vec![damage("", false)]),
        case("16 hits / writes", 16, 16, 16, vec![busy]),
        case("160 hits / base", 260, 160, 0, vec![]),
        case("160 hits / 4 no-op", 260, 160, 0, vec![damage("", true); 4]),
        case("160 hits / 4 writes", 260, 160, 128, vec![storm; 4]),
    ]
}

fn setup(case: &Case) -> (Game, ObjectId, Vec<ObjectId>) {
    let mut setup = fixture::setup(SEED);
    for house in &mut setup.houses {
        house.ai = false;
    }
    let mut rules = fixture::ruleset();
    // spec: S-0203 claim 11. Removing a spent projectile must not skip
    // the next one in this controlled volley.
    rules.globals.quirks.update_order_removal_skip = false;
    // Unarmed targets, far from other players, with HP to survive the run.
    rules.sim.vehicles.get_mut("BUGGY").unwrap().strength = Some(100_000);
    let rules = Arc::new(SimRules::new(&rules, "gameplay-bench"));
    let mut game = Game::new(rules, &fixture::map(), "bench", fixture::catalogue(), setup).unwrap();
    let w = &mut game.world;
    let firer = testkit::spawn(w, Kind::Infantry, "WALKER", 0, fixture::at(0, -10), 0);
    let targets = (0..case.targets as i32)
        .map(|i| {
            let cell = fixture::at(i % 20 - 10, i / 20 - 6);
            testkit::spawn(w, Kind::Vehicle, "BUGGY", 0, cell, 0)
        })
        .collect();
    if !case.scripts.is_empty() {
        game.set_gameplay_scripts(&case.scripts).unwrap();
    }
    (game, firer, targets)
}

fn sample(case: &Case, times: &mut Vec<u64>) -> String {
    let (mut game, firer, targets) = setup(case);
    let gun = glasnost_sim::combat::weapon::current_weapon(&game.world, firer).unwrap();
    let from = game.world.obj(firer).unwrap().pos;
    for tick in 0..WARMUP + TICKS {
        let w = &mut game.world;
        w.effects.clear();
        // spec: S-0306 and S-0302. The synthetic rifle's invisible shots
        // land during the turn pass, exactly one per selected target.
        for &id in &targets[..case.shots] {
            projectile::launch(w, firer, gun, Target::Object(id), from, 20).unwrap();
        }
        let start = Instant::now();
        game.step();
        let ns = start.elapsed().as_nanos() as u64;
        if tick >= WARMUP {
            times.push(ns);
        }
        assert_eq!(game.gameplay_faults().next(), None, "{}", case.name);
        // Check the committed writes independently of the Lua assertions.
        // Those alone would silently pass if a whole batch went missing.
        let w = &game.world;
        let mut hits = 0;
        for effect in &w.effects {
            if let Effect::Hit {
                id, health: (a, b), ..
            } = effect
                && a > b
            {
                let boost = if hits < case.write_targets && tick % 2 == 0 {
                    case.scripts.len() as i32
                } else {
                    0
                };
                let actual = percent(w.obj(*id).unwrap().combat.firepower_mult, w.rules().mode);
                assert_eq!(actual, 100 + boost, "{} at tick {tick}", case.name);
                hits += 1;
            }
        }
        assert_eq!(hits, case.shots, "{} at tick {tick}", case.name);
        assert!(game.outcome().is_none());
    }
    game.state_hash()
}

#[derive(Default)]
struct Results {
    hash: Option<String>,
    times: Vec<u64>,
}

fn main() {
    let cases = cases();
    let mut results: Vec<_> = cases.iter().map(|_| Results::default()).collect();
    // Rotate the order between runs. Check each case repeats exactly.
    for round in 0..ROUNDS {
        for j in 0..cases.len() {
            let i = (j + round) % cases.len();
            let result = &mut results[i];
            let hash = sample(&cases[i], &mut result.times);
            assert_eq!(result.hash.get_or_insert_with(|| hash.clone()), &hash);
        }
    }
    println!("seed {SEED}, {ROUNDS} runs x {TICKS} timed ticks after {WARMUP} warm-up ticks");
    println!(
        "microseconds / tick      median       mean        p95        p99   final hash prefix"
    );
    for (case, mut result) in cases.iter().zip(results) {
        result.times.sort_unstable();
        let n = result.times.len();
        let us = |p: usize| result.times[(p * n).div_ceil(100) - 1] as f64 / 1000.0;
        let mean = result.times.iter().sum::<u64>() as f64 / n as f64 / 1000.0;
        println!(
            "{:<21} {:>9.2} {:>10.2} {:>10.2} {:>10.2}   {}",
            case.name,
            us(50),
            mean,
            us(95),
            us(99),
            &result.hash.unwrap()[..16]
        );
    }
}
