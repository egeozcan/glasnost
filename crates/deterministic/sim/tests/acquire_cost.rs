//! Synthetic search probes for #534. Run with
//! `cargo test --release -p glasnost-sim --test acquire_cost -- --ignored --nocapture`.

// Only the measurement harness reads the clock and prints the results.
#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types
)]

use std::time::Instant;

use glasnost_map::terrain::land;
use glasnost_rules::sim::Decimal;
use glasnost_sim::combat::acquire::{SearchContext, SearchKind, search};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{Target, World};
use glasnost_sim::{regions, save, testkit};

const SIZE: i32 = 60;

fn measure(label: &str, mut w: World, mut batch: impl FnMut(&mut World)) {
    let mut samples = [0; 7];
    for sample in &mut samples {
        let start = Instant::now();
        batch(&mut w);
        *sample = start.elapsed().as_micros();
    }
    samples.sort_unstable();
    println!(
        "{label} median {} us, hash {}",
        samples[3],
        save::state_hash(&w)
    );
}

// spec: S-0212 claim 5, S-0309 claims 4, 7 to 12, F3. The last rebuild
// is included, as at tick end. Each search starts fresh even after a pick.
#[test]
#[ignore = "release measurements on synthetic maps"]
fn acquire_cost() {
    let at = |x, y| testkit::mid(SIZE, x, y);
    let mut rules = testkit::combat_ruleset();
    let mut w = testkit::game_with(&rules, SIZE, 3);
    let guards =
        [-2, -1, 0, 1].map(|y| testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, at(0, y), 0));
    testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, at(4, 0), 0);
    measure("8 category changes, 32 range searches", w, |w| {
        for y in 0..8 {
            let cell = at(-10, y);
            let tile = w.cells.grid.get_mut(cell).unwrap();
            tile.land = if tile.land == land::WATER {
                land::CLEAR
            } else {
                land::WATER
            };
            regions::cell_changed(w, cell);
            assert!(w.regions.dirty);
            for a in guards {
                search(w, a, SearchKind::Range, SearchContext::AttackMoveFresh);
            }
        }
        regions::ensure(w);
    });

    // A guard away from its spot scans a crowd inside the rings but
    // outside its own radius. Also measure a close fight at weapon range.
    for (label, kind, guard, centre) in [
        ("distant area", SearchKind::Area, "6", 20),
        ("close range", SearchKind::Range, "0", 0),
        ("healer, full allies", SearchKind::MapWide, "0", 0),
    ] {
        rules.sim.vehicles.get_mut("CART").unwrap().guard_range = Some(Decimal(guard.into()));
        let house = if kind == SearchKind::MapWide {
            rules.sim.weapons.get_mut("Gun").unwrap().damage = Some(-5);
            0
        } else {
            1
        };
        let mut w = testkit::game_with(&rules, SIZE, 3);
        let a = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, at(0, 0), 0);
        w.obj_mut(a).unwrap().guard_spot = Some(Target::Cell(at(centre, 0)));
        for dx in -7..=7 {
            for dy in -7..=7 {
                if (dx, dy) != (0, 0) {
                    testkit::spawn(&mut w, Kind::Vehicle, "CART", house, at(centre + dx, dy), 0);
                }
            }
        }
        measure(label, w, |w| {
            for _ in 0..100 {
                let picked = search(w, a, kind, SearchContext::AttackMoveFresh);
                assert_eq!(picked.is_some(), kind == SearchKind::Range);
            }
        });
    }
}
