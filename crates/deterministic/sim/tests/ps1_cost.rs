//! The costs of perf batch PS1 (#532 to #538): the state hash, the table
//! square root, object clones, gas deflection, a smoke system's turn and a
//! synthetic battle's ticks. A measurement only, on synthetic data, our own
//! tooling rather than game behaviour, so it is ignored by default. Run it
//! in a release build:
//!
//! ```sh
//! cargo test --release -p glasnost-sim --test ps1_cost -- --ignored --nocapture --test-threads 1
//! ```

// The clock, the figures and the printing belong to the bench, not to the
// simulation, which only runs the calls timed.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    clippy::float_arithmetic,
    clippy::cast_precision_loss
)]

use std::hint::black_box;
use std::time::Instant;

use glasnost_num::geom;
use glasnost_num::soft::{F64, Rounding};
use glasnost_rules::schema::Ruleset;
use glasnost_rules::sim::{ParticleSystemType, ParticleType};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::world::{HouseId, ObjectId, Pos, Target, World};
use glasnost_sim::{gas, save, testkit};

const SIZE: i32 = 100;

/// The median of `xs`.
fn median(mut xs: Vec<f64>) -> f64 {
    xs.sort_by(f64::total_cmp);
    xs[xs.len() / 2]
}

/// A battle: `n` carts and `n` walkers a side, each side attack-moving
/// across to the other, run `warm` ticks.
fn battle(n: i32, warm: i32) -> (World, Vec<ObjectId>) {
    let mut w = testkit::game_with(&testkit::combat_ruleset(), SIZE, 3);
    let mut ids = Vec::new();
    let side = 10;
    for h in 0..2u8 {
        let x0 = if h == 0 { -30 } else { 22 };
        for i in 0..n {
            let (dx, dy) = (x0 + i % side, i / side * 2 - n / side);
            ids.push(testkit::spawn(
                &mut w,
                Kind::Vehicle,
                "CART",
                h,
                testkit::mid(SIZE, dx, dy),
                0,
            ));
            ids.push(testkit::spawn(
                &mut w,
                Kind::Infantry,
                "WALKER",
                h,
                testkit::mid(SIZE, dx, dy + 1),
                0,
            ));
        }
    }
    for &id in &ids {
        let Some(o) = w.obj(id) else { continue };
        let h = o.owner.map_or(0, |x| x.0);
        let c = o.pos.cell();
        let goal = glasnost_map::CellXY::new(c.x + if h == 0 { 50 } else { -50 }, c.y);
        orders::issue(
            &mut w,
            HouseId(h),
            Order::Behaviour {
                actor: id,
                behaviour: Behaviour::Move,
                attack_move: true,
                target: None,
                dest: Some(Target::Cell(goal)),
            },
        );
    }
    testkit::run(&mut w, warm);
    (w, ids)
}

// #538: the state hash of a battle's world.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_state_hash() {
    let (w, _) = battle(60, 40);
    let _ = save::state_hash(&w);
    let mut xs = Vec::new();
    let mut h = String::new();
    for _ in 0..15 {
        let t = Instant::now();
        h = black_box(save::state_hash(black_box(&w)));
        xs.push(t.elapsed().as_secs_f64() * 1e6);
    }
    println!(
        "state_hash: {} objects, median {:.1} us; hash {h}",
        w.objects.len(),
        median(xs)
    );
}

// #532: the table square root and the plain root, nanoseconds a call.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_roots() {
    let rz = Rounding::TowardZero;
    // Squared lepton distances up to about 64 cells, and a few far ones.
    let ns: Vec<u64> = (0..200_000u64)
        .map(|i| i.wrapping_mul(2_654_435_761) % (1 << 28))
        .collect();
    let reals: Vec<F64> = ns.iter().map(|&n| F64::from_i64(n as i64, rz)).collect();
    let time = |label: &str, f: &dyn Fn() -> u64| {
        let mut xs = Vec::new();
        let mut acc = 0;
        for _ in 0..7 {
            let t = Instant::now();
            acc = black_box(f());
            xs.push(t.elapsed().as_secs_f64() * 1e9 / ns.len() as f64);
        }
        println!("{label}: median {:.1} ns a call (check {acc})", median(xs));
    };
    time("root_floor table", &|| {
        ns.iter().fold(0, |a, &n| {
            a ^ geom::root_floor(black_box(n), true, rz)
        })
    });
    time("root_floor plain", &|| {
        ns.iter().fold(0, |a, &n| {
            a ^ geom::root_floor(black_box(n), false, rz)
        })
    });
    time("table_root", &|| {
        ns.iter().fold(0, |a, &n| {
            a ^ u64::from(geom::table_root(black_box(n), rz).0)
        })
    });
    time("table_root_real table", &|| {
        reals.iter().fold(0, |a, &x| {
            a ^ geom::table_root_real(black_box(x), true, rz).0
        })
    });
    time("table_root_real plain", &|| {
        reals.iter().fold(0, |a, &x| {
            a ^ geom::table_root_real(black_box(x), false, rz).0
        })
    });
}

// #535: one whole-object clone of a battle's units, nanoseconds.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_object_clone() {
    let (w, ids) = battle(60, 40);
    let mut xs = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        for &id in &ids {
            black_box(w.obj(black_box(id)).cloned());
        }
        xs.push(t.elapsed().as_secs_f64() * 1e9 / ids.len() as f64);
    }
    println!("object clone: median {:.1} ns", median(xs));
}

// #537: one gas deflection at the ground, nanoseconds.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_deflection() {
    let w = testkit::game_with(&testkit::combat_ruleset(), SIZE, 3);
    let p = Pos::centre(testkit::mid(SIZE, 0, 0), 0);
    let n = 200_000;
    let mut xs = Vec::new();
    for _ in 0..7 {
        let t = Instant::now();
        for _ in 0..n {
            black_box(gas::deflection(black_box(&w), black_box(p)));
        }
        xs.push(t.elapsed().as_secs_f64() * 1e9 / f64::from(n));
    }
    println!("deflection: median {:.1} ns a call", median(xs));
}

fn smoke_rules() -> Ruleset {
    let mut r = testkit::combat_ruleset();
    r.registries
        .entry("particles".into())
        .or_default()
        .push("PUFF".into());
    r.sim.particles.insert(
        "PUFF".into(),
        ParticleType {
            behaves_like: Some("smoke".into()),
            max_ec: Some(4),
            end_state_ai: Some(1000),
            radius: Some(40),
            ..Default::default()
        },
    );
    r.registries
        .entry("particle_systems".into())
        .or_default()
        .push("SYSPUFF".into());
    r.sim.particle_systems.insert(
        "SYSPUFF".into(),
        ParticleSystemType {
            behaves_like: Some("smoke".into()),
            holds_what: Some("PUFF".into()),
            spawn_frames: Some(1_000_000),
            particle_cap: Some(1000),
            ..Default::default()
        },
    );
    r
}

// #537: a smoke system's turn with `k` particles, microseconds.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_smoke_turn() {
    for k in [8usize, 64] {
        let mut w = testkit::game_with(&smoke_rules(), SIZE, 7);
        let p = Pos::centre(testkit::mid(SIZE, 0, 0), 0);
        gas::warhead_system(&mut w, "SYSPUFF", p, None);
        let s = *w.gas.systems.keys().last().expect("a system");
        let one = w.gas.systems[&s].particles[0].clone();
        let template = vec![one; k];
        let mut xs = Vec::new();
        for i in 0..2000 {
            w.tick = 1 + i;
            if let Some(x) = w.gas.systems.get_mut(&s) {
                x.particles.clone_from(&template);
            }
            let t = Instant::now();
            gas::system_turn(&mut w, s);
            xs.push(t.elapsed().as_secs_f64() * 1e6);
        }
        println!("smoke turn, {k} particles: median {:.2} us", median(xs));
    }
}

// #533 to #536: a synthetic battle's ticks, microseconds a tick.
#[test]
#[ignore = "a measurement: run in a release build with --ignored --nocapture"]
fn ps1_battle_ticks() {
    let mut xs = Vec::new();
    let mut hash = String::new();
    for _ in 0..3 {
        let (mut w, _) = battle(60, 0);
        let t = Instant::now();
        testkit::run(&mut w, 600);
        xs.push(t.elapsed().as_secs_f64() * 1e6 / 600.0);
        hash = save::state_hash(&w);
    }
    println!(
        "battle: 600 ticks, median {:.1} us a tick; hash {hash}",
        median(xs)
    );
}
