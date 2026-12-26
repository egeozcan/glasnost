//! C7 part 7. Check actual positions during a move as well as arrival.
//! All scenarios and units are synthetic.

mod pathing_common;

use glasnost_rules::sim::{LocomotionClass, Locomotor, MovementZone};
use glasnost_sim::{regions::STEPS, rules::Kind, save, testkit, tick, tracks};
use pathing_common::{
    Goal, Ground, Rules, Scene, at, corridor, harvesters, infantry_gap, layer_without, mixed,
    ready, ruleset, send, world,
};

// spec: S-0207 tables T1, T2, S-0204 claim 3.
// design: C7-P7. Check the two bounds used by the local search and
// sampling, including the first and last intervals of every rotation.
#[test]
fn ordinary_tracks_fit_the_clearance_bounds() {
    for (d, (dx, dy)) in STEPS.into_iter().enumerate() {
        for e in (0..8).map(Some).chain([None]) {
            let (points, two) = tracks::track(d as u8, e);
            let (ex, ey) = if two {
                STEPS[e.unwrap() as usize]
            } else {
                (0, 0)
            };
            let mut last = (-256 * dx, -256 * dy);
            for (x, y, _) in points.into_iter().chain([(0, 0, 0)]) {
                let p = (x + 256 * ex, y + 256 * ey);
                assert!(p.0.abs().max(p.1.abs()) <= 256, "{d} {e:?}");
                assert!(
                    (p.0 - last.0).pow(2) + (p.1 - last.1).pow(2) < 14 * 14,
                    "{d} {e:?}"
                );
                last = p;
            }
        }
    }
}

/// Squared ground distance minus the required squared separation. A
/// negative value means two units came too close during the run.
fn minimum_margin(s: &mut Scene, ticks: i32) -> i64 {
    let mut least = i64::MAX;
    for _ in 0..ticks {
        tick::step(&mut s.w);
        let mut previous = Vec::new();
        for goal in &s.goals {
            let a = s.w.obj(goal.id).expect("a unit was lost");
            assert!(a.on_map);
            // design: C7-P7. Half a cell for a vehicle pair, half the
            // spacing of the side positions for a pair of infantry.
            let radius = if a.kind == Kind::Infantry { 32_i64 } else { 64 };
            for &(layer, x, y, other) in &previous {
                if layer == a.layer {
                    let dx = i64::from(a.pos.x - x);
                    let dy = i64::from(a.pos.y - y);
                    let required: i64 = radius + other;
                    least = least.min(dx * dx + dy * dy - required * required);
                }
            }
            previous.push((a.layer, a.pos.x, a.pos.y, radius));
        }
    }
    assert_ne!(least, i64::MAX);
    least
}

// spec: S-0204 claim 3, S-0207 claim 7, S-0209 claim 1.
// design: C7-P7. Both sets of claims are disjoint. The turns cross at their midpoint.
#[test]
fn opposing_turns_wait_for_clearance_and_both_arrive() {
    let mut original = corridor(layer_without(&["crossing_tracks_unchecked"]), 2, 1, 7);
    assert!(minimum_margin(&mut original, 400) < 0);
    let mut fixed = corridor(Rules::Layer, 2, 1, 7);
    assert!(minimum_margin(&mut fixed, 600) >= 0);
    settled(&fixed, 0);
}

fn settled(fixed: &Scene, extra_radius: i32) -> usize {
    let mut outside = 0;
    for goal in &fixed.goals {
        let unit = fixed.w.obj(goal.id).unwrap();
        assert!(
            unit.dest.is_none() && unit.path.yielding.is_none(),
            "{goal:?} still heading to {:?}",
            unit.dest
        );
        let c = unit.pos.cell();
        let distance = (c.x - goal.cell.x).abs().max((c.y - goal.cell.y).abs());
        assert!(
            distance <= goal.radius + extra_radius,
            "{goal:?} stopped at {c:?}"
        );
        outside += usize::from(distance > goal.radius);
    }
    outside
}

// spec: S-0208 claims 3 and 4, S-0209 claim 10, S-0212 claim 22.
// design: C7-P7. Soldiers can share cells but cannot walk through
// occupied positions. A mixed pair swapping cells needs room to turn.
#[test]
fn walkers_pass_each_other_and_vehicles_then_finish_their_orders() {
    for mut s in [
        infantry_gap(Rules::Layer, 16, 7),
        mixed(Rules::Layer, 8, 8),
        mixed(Rules::Layer, 8, 10),
        // A free first step with a blocked turn must survive a re-path.
        mixed(Rules::Layer, 8, 23),
        // One idle soldier blocks the only remaining approach.
        mixed(Rules::Layer, 8, 31),
        mixed(Rules::Layer, 12, 1),
    ] {
        let bound = s.bound;
        assert!(minimum_margin(&mut s, bound) >= 0, "{}", s.name);
        settled(&s, 0);
    }
}

// spec: S-0207 claims 15, 30 and 31, S-0212 claims 22 and 23.
// design: C7-P7. Two adjacent vehicles want each other's cells. In the
// open they should swap. In a two-cell pocket neither can move safely.
#[test]
fn adjacent_drivers_exchange_cells_if_there_is_room() {
    for boxed in [false, true] {
        let r = ruleset(Rules::Layer);
        let mut w = world(&r, 1, |x, y| {
            if boxed && !(y == 0 && (0..=1).contains(&x)) {
                Ground::Rock
            } else {
                Ground::Clear
            }
        });
        let a = testkit::spawn(&mut w, Kind::Vehicle, "TANK", 0, at(0, 0), 2);
        let b = testkit::spawn(&mut w, Kind::Vehicle, "TANK", 0, at(1, 0), 6);
        ready(&mut w);
        send(&mut w, &[a], at(1, 0));
        send(&mut w, &[b], at(0, 0));
        let mut s = Scene {
            name: "exchange",
            w,
            goals: [(a, 1), (b, 0)]
                .map(|(id, x)| Goal {
                    id,
                    cell: at(if boxed { 1 - x } else { x }, 0),
                    radius: 0,
                })
                .into(),
            bound: 600,
            open: !boxed,
            each: None,
        };
        assert!(minimum_margin(&mut s, 600) >= 0);
        settled(&s, 0);
        for id in [a, b] {
            assert!(!glasnost_sim::occupancy::moving_on_tick(&s.w, id));
            assert!(glasnost_sim::drive::goal(&s.w, id).is_none());
        }
    }
}

// spec: S-0204 claim 3, S-0208 table P, S-0212 claims 17, 18 and 22.
// design: C7-P7. Both direct diagonals round a two-cell line of infantry
// skim a soldier. A vehicle used to alternate between these approaches.
#[test]
fn a_detour_keeps_clear_of_both_corners() {
    use glasnost_sim::{
        objects,
        rules::Behaviour,
        world::{HouseId, Pos},
    };

    let r = ruleset(Rules::Layer);
    let mut w = world(&r, 1, |_, _| Ground::Clear);
    let tank = testkit::spawn(&mut w, Kind::Vehicle, "TANK", 0, at(0, 0), 6);
    let mut goals = vec![Goal {
        id: tank,
        cell: at(-2, 0),
        radius: 0,
    }];
    let walker = w.rules().index_of(Kind::Infantry, "WALKER").unwrap();
    for (dy, offset) in [(0, 64), (-1, -64)] {
        let id = objects::create(&mut w, Kind::Infantry, walker, Some(HouseId(0)));
        let cell = at(-1, dy);
        let mut p = Pos::centre(cell, 0);
        p.x += 64;
        p.y += offset;
        objects::place(&mut w, id, p, 0);
        let t = w.tick;
        let stale = w.rules().quirks.stale_suspended_revert;
        w.obj_mut(id).unwrap().beh.force(Behaviour::Guard, t, stale);
        goals.push(Goal {
            id,
            cell,
            radius: 0,
        });
    }
    ready(&mut w);
    send(&mut w, &[tank], at(-2, 0));
    let mut s = Scene {
        name: "corners",
        w,
        goals,
        bound: 600,
        open: true,
        each: None,
    };
    assert!(minimum_margin(&mut s, 600) >= 0);
    settled(&s, 0);
}

// spec: S-0207 claims 30 and 31, S-0215 claim 17.
// design: C7-P7. One guard scatters into an occupied cell in the first
// group. In the second group two vehicles want to trade places.
#[test]
fn adjacent_orders_in_crowded_formations_end() {
    for seed in [5, 26] {
        let mut s = mixed(Rules::Layer, 16, seed);
        let bound = s.bound;
        assert!(minimum_margin(&mut s, bound) >= 0);
        // A soldier in the second group scatters one cell out.
        assert!(settled(&s, 1) <= usize::from(seed == 26));
    }
}

// design: C7-P7, S-0207 claim 15 and S-0215 claim 17. Check separation
// and completion separately. A vehicle can reach its goal and then be
// sent a cell farther by scatter. Count those outside the group radius.
#[test]
#[ignore = "plays 384 formations through narrow gaps"]
#[allow(clippy::disallowed_macros)] // Local measurement output.
fn formation_clearance_sweep() {
    for (size, seeds) in [(16, 112), (24, 48), (32, 32)] {
        let mut outside = 0;
        for seed in 1..=seeds {
            for mut s in [
                mixed(Rules::Layer, size / 2, seed),
                infantry_gap(Rules::Layer, size, seed),
            ] {
                let bound = if size == 32 { 2 * s.bound } else { s.bound };
                assert!(
                    minimum_margin(&mut s, bound) >= 0,
                    "{}, seed {seed}",
                    s.name
                );
                outside += settled(&s, 1);
            }
        }
        eprintln!(
            "{} groups of {size}, {outside} units outside the radius",
            seeds * 2
        );
    }
}

// spec: S-0009 claim 46, S-0208 table P, S-0209 claim 1.
// design: C7-P7. A pre-existing stack can come from an older start or
// a scripted placement. Its first walker must be able to leave the stack.
#[test]
fn walkers_already_at_the_same_position_can_separate() {
    let r = ruleset(Rules::Layer);
    let mut w = world(&r, 7, |_, _| Ground::Clear);
    let a = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, at(0, 0), 0);
    let b = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, at(0, 0), 0);
    ready(&mut w);
    assert_eq!(w.obj(a).unwrap().pos, w.obj(b).unwrap().pos);
    send(&mut w, &[a], at(-3, 0));
    send(&mut w, &[b], at(3, 0));
    testkit::run(&mut w, 400);
    assert_eq!(w.obj(a).unwrap().pos.cell(), at(-3, 0));
    assert_eq!(w.obj(b).unwrap().pos.cell(), at(3, 0));
}

// spec: S-0402 claims 4 and 10 (ring search, unloading).
// design: C7-P7. Harvesters must be able to pass on their way to and from one field.
#[test]
fn harvesters_keep_clear_as_they_collect_and_return() {
    let mut fixed = harvesters(Rules::Layer, 4, 7);
    let before = fixed.w.houses[0].credits;
    assert!(minimum_margin(&mut fixed, 1800) >= 0);
    let first = fixed.w.houses[0].credits;
    assert!(first > before);
    assert!(minimum_margin(&mut fixed, 1200) >= 0);
    assert!(fixed.w.houses[0].credits > first, "return trips stalled");
}

// spec: S-0207 claim 7, S-0503 claims 5, 7 and 12.
// design: C7-P7. Both directions of the test matter. The second vehicle
// to choose its step may have a drive track or a hover heading.
fn hover_crossing(first: &str, speeds: [i32; 2], both_hover: bool, delay: i32) {
    let second = if first == "TANK" { "SLOW" } else { "TANK" };
    let mut r = ruleset(Rules::Layer);
    for (name, speed) in ["TANK", "SLOW"].into_iter().zip(speeds) {
        let u = r.sim.vehicles.get_mut(name).unwrap();
        u.speed = Some(speed);
        if name == "SLOW" || both_hover {
            u.locomotor = Some(Locomotor::Hover);
            u.locomotion_class = Some(LocomotionClass::Hover);
            u.movement_zone = Some(MovementZone::Amphibious);
        }
    }
    let mut w = world(&r, 7, |_, _| Ground::Clear);
    let a = testkit::spawn(&mut w, Kind::Vehicle, first, 0, at(-2, -2), 3);
    let b = testkit::spawn(&mut w, Kind::Vehicle, second, 0, at(-2, 3), 1);
    ready(&mut w);
    for t in 0..440 {
        if t == delay.max(0) {
            send(&mut w, &[a], at(3, 3));
        }
        if t == (-delay).max(0) {
            send(&mut w, &[b], at(3, -2));
        }
        tick::step(&mut w);
        let p = w.obj(a).unwrap().pos;
        let q = w.obj(b).unwrap().pos;
        let d2 = (p.x - q.x).pow(2) + (p.y - q.y).pow(2);
        assert!(
            d2 >= 128 * 128,
            "{first} vs {second}, {speeds:?}, both hover {both_hover}, delay {delay}, tick {t}"
        );
    }
    assert_eq!(w.obj(a).unwrap().pos.cell(), at(3, 3));
    assert_eq!(w.obj(b).unwrap().pos.cell(), at(3, -2));
}

#[test]
fn hovercraft_share_crossings_with_each_other_and_with_drivers() {
    hover_crossing("TANK", [4, 4], false, 15);
    hover_crossing("SLOW", [4, 4], false, -35);
    hover_crossing("SLOW", [4, 4], true, -5);
}

// design: C7-P7. Vary spawn order, approach speeds and starting delay.
#[test]
#[ignore = "plays 684 hover crossings"]
fn hover_clearance_sweep() {
    for first in ["TANK", "SLOW"] {
        for both_hover in [false, true] {
            for a in [4, 7, 10] {
                for b in [4, 7, 10] {
                    for delay in (-45..=45).step_by(5) {
                        hover_crossing(first, [a, b], both_hover, delay);
                    }
                }
            }
        }
    }
}

// spec: S-0207 claims 7 and 15, S-0209 claim 1.
// design: C7-P7. No hidden lock, timer or extra reservation may be
// needed to resume a crossing in the middle of a turn.
#[test]
fn a_save_during_a_crossing_resumes_the_same_moves() {
    let mut scene = corridor(Rules::Layer, 2, 1, 7);
    let w = &mut scene.w;
    for _ in 0..250 {
        tick::step(w);
        let mut waiting = false;
        let mut driving = false;
        for goal in &scene.goals {
            let v = w.obj(goal.id).unwrap();
            waiting |= v.path.blocked_since.is_some();
            driving |= v.drive.as_ref().unwrap().track.is_some();
        }
        if waiting && driving {
            let mut resumed = save::load(&save::save(w), w.rules_arc(), w.catalogue_arc()).unwrap();
            for _ in 0..180 {
                tick::step(w);
                tick::step(&mut resumed);
            }
            assert_eq!(save::state_hash(w), save::state_hash(&resumed));
            return;
        }
    }
    panic!("neither vehicle waited for the other");
}

/// Count a pair once per tick, including units released by a factory
/// during the test. Keep the scene's existing hook and arrival tracking.
fn vehicle_contacts(mut scene: Scene) -> (u32, u32, usize) {
    use std::{cell::Cell, rc::Rc};
    let counts = Rc::new(Cell::new((0, 0)));
    let measured = Rc::clone(&counts);
    let mut each = scene.each.take();
    let mut positions = Vec::new();
    scene.each = Some(Box::new(move |w| {
        if let Some(hook) = &mut each {
            hook(w);
        }
        let (mut close, mut shared) = measured.get();
        positions.clear();
        for o in w
            .objects
            .values()
            .filter(|o| o.on_map && o.kind == Kind::Vehicle)
        {
            for &(layer, x, y) in &positions {
                if layer == o.layer {
                    // design: C7-P7, S-0204 claim 3 (half a cell between centres).
                    let dx = i64::from(o.pos.x - x);
                    let dy = i64::from(o.pos.y - y);
                    close += u32::from(dx * dx + dy * dy < 128 * 128);
                    shared +=
                        u32::from(o.pos.cell() == glasnost_sim::world::Pos::new(x, y, 0).cell());
                }
            }
            positions.push((o.layer, o.pos.x, o.pos.y));
        }
        measured.set((close, shared));
    }));
    let result = pathing_common::play(scene);
    let (close, shared) = counts.get();
    (close, shared, result.missing)
}

// design: C7-P7. Reproduce the vehicle comparison in the pathing notes.
// The scenes contain no intentional crushing or transport entry.
#[test]
#[ignore = "plays the complete pathing set twice over fourteen seeds"]
#[allow(clippy::disallowed_macros)] // Local measurement output.
fn vehicle_clearance_sweep() {
    let mut runs = 0;
    let mut contacts = 0;
    let mut shared = 0;
    for seed in 7..=20 {
        let before = pathing_common::all(layer_without(&["crossing_tracks_unchecked"]), seed);
        let after = pathing_common::all(Rules::Layer, seed);
        assert_eq!(before.len(), after.len());
        for (original, fixed) in before.into_iter().zip(after) {
            let name = fixed.name;
            assert_eq!(name, original.name);
            let (close, same, missing) = vehicle_contacts(original);
            let (now_close, now_same, now_missing) = vehicle_contacts(fixed);
            assert_eq!((now_close, now_same), (0, 0), "{name}, seed {seed}");
            assert!(now_missing <= missing, "{name}, seed {seed}");
            runs += 1;
            contacts += u32::from(close != 0);
            shared += same;
        }
    }
    assert!(contacts > 0 && shared > 0);
    println!("{runs} runs, close contacts in {contacts} -> 0, shared pair-ticks {shared} -> 0");
}
