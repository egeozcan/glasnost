//! S-0107 on synthetic data. Idle actions, movement, substitutions and
//! the clock shared by the sequence kinds.

mod common;

use common::{Scene, cell, unit_type};
use glasnost_rules::layers::Layers;
use glasnost_sim::infantry::{self, Seq};
use glasnost_sim::rules::Kind;

fn fraidycat(human: bool) -> glasnost_sim::world::World {
    let mut s = Scene::new();
    let mut t = unit_type(common::FOOT, 4, 5);
    t.fraidycat = Some(true);
    s.infantry("AFRAID", t);
    s.place_infantry(0, "AFRAID", cell(0, 0), 0);
    s.setup.houses[0].human = human;
    let mut w = s.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    let st = w.obj_mut(id).unwrap().infantry.as_mut().unwrap();
    st.seq = Some(Seq::Stand);
    st.fear = 60;
    st.idle_until = 0;
    infantry::idle_attempt(&mut w, id, false);
    w
}

/// spec: S-0107 claim 14 (a fraidycat above fear 50 whose owner is not human-controlled scatters at an idle attempt; one of a human-controlled owner, or of an AI house, does not)
#[test]
fn claim_14_fraidycat_idle_scatter() {
    let scattered = |w: &glasnost_sim::world::World| {
        let id = common::objects_of(w, Kind::Infantry)[0];
        let o = w.obj(id).unwrap();
        o.dest.is_some() || o.walk.as_ref().is_some_and(|s| s.target.is_some())
    };
    assert!(scattered(&fraidycat(false)));
    assert!(!scattered(&fraidycat(true)));
}

/// The scenario draws one idle attempt of a resting unit of a type
/// registered as `name` takes, with seed `seed`.
fn idle_draws(name: &str, seed: u32) -> u64 {
    let mut s = Scene::new();
    s.setup.seed = seed;
    s.infantry(name, unit_type(common::FOOT, 4, 5));
    s.place_infantry(0, name, cell(0, 0), 0);
    let mut w = s.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    let st = w.obj_mut(id).unwrap().infantry.as_mut().unwrap();
    st.seq = Some(Seq::Stand);
    st.idle_until = 0;
    let before = w.rng.taken();
    infantry::idle_attempt(&mut w, id, false);
    w.rng.taken() - before
}

/// spec: S-0107 claim 14 and Import mapping (the hard-coded cow is the infantry type whose
/// registry name is the cow identifier, compared case-insensitively; it takes the extra draw e)
#[test]
fn claim_14_cow_by_registry_name_in_any_case() {
    for seed in 1..8 {
        let cow = idle_draws("COW", seed);
        assert_eq!(idle_draws("cow", seed), cow);
        assert_eq!(idle_draws("Cow", seed), cow);
    }
    // Another name takes no draw e, so over many seeds it takes fewer draws.
    let cow: u64 = (1..16).map(|s| idle_draws("cow", s)).sum();
    let other: u64 = (1..16).map(|s| idle_draws("COWS", s)).sum();
    assert!(cow > other);
}

/// A frightened, walking soldier of a type that can crawl, after one
/// sequence update while it moves; `human`: its owner's control.
fn frightened_walker(human: bool) -> Option<Seq> {
    let mut s = Scene::new();
    let mut t = unit_type(common::FOOT, 4, 5);
    for k in ["stand", "walk", "go_prone", "prone", "crawl"] {
        t.sequences.insert(
            k.into(),
            glasnost_rules::sim::SequenceEntry {
                start: 0,
                count: 4,
                multiplier: 0,
                direction: None,
            },
        );
    }
    s.infantry("SCARED", t);
    s.place_infantry(0, "SCARED", cell(0, 0), 0);
    s.setup.houses[0].human = human;
    let mut w = s.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    let st = w.obj_mut(id).unwrap().infantry.as_mut().unwrap();
    st.seq = Some(Seq::Walk);
    st.fear = 60;
    infantry::update(&mut w, id, true, true, true);
    w.obj(id).unwrap().infantry.as_ref().unwrap().seq
}

/// spec: S-0107 claim 15 (the lie-down rule: a unit whose owner is not human-controlled, in our engine one of the neutral or special house, lies down whether or not it is moving; one of a human-controlled owner or an AI house waits until it is at rest)
#[test]
fn claim_15_non_player_houses_lie_down_while_moving() {
    assert_eq!(frightened_walker(false), Some(Seq::GoProne));
    assert_eq!(frightened_walker(true), Some(Seq::Walk));
}

fn moving_scene() -> Scene {
    let mut scene = Scene::new();
    let mut unit = unit_type(common::FOOT, 10, 5);
    unit.storage = Some(3);
    for kind in [
        Seq::Stand,
        Seq::Walk,
        Seq::Crawl,
        Seq::Prone,
        Seq::Carry,
        Seq::Panic,
        Seq::Swim,
        Seq::Tread,
    ] {
        unit.sequences.insert(
            kind.key().into(),
            glasnost_rules::sim::SequenceEntry {
                start: 0,
                count: 7,
                multiplier: 7,
                direction: None,
            },
        );
    }
    scene
        .infantry("MARCH", unit)
        .place_infantry(0, "MARCH", cell(-10, 0), 0);
    scene
}

// spec: S-0107 claims 4 to 7, T1 and T3. Check all 42 kinds through
// requests, including whether another sequence can interrupt them.
#[test]
fn each_sequence_uses_its_own_clock_and_interruption_rule() {
    use Seq::*;
    let rows: &[(&[Seq], bool, [i32; 3])] = &[
        (&[Stand, Guard], true, [0; 3]),
        (&[Prone, Shovel], true, [6; 3]),
        (&[Walk, Tread, Carry], true, [3; 3]),
        (
            &[
                FireStanding,
                Crawl,
                FireProne,
                Swim,
                WetFire,
                Fly,
                Tumble,
                FireAirborne,
                Deployed,
                DeployedFire,
                DeployedIdle,
                Parachute,
                SecondaryFire,
                SecondaryFireProne,
            ],
            true,
            [1; 3],
        ),
        (
            &[
                GoProne,
                GetUp,
                Die1,
                Die2,
                Die3,
                Die4,
                Die5,
                WetDie1,
                WetDie2,
                Deploy,
                Undeploy,
                AirDeathFall,
            ],
            false,
            [1; 3],
        ),
        (&[IdleA, IdleB, WetIdleA, WetIdleB], true, [4, 3, 2]),
        (&[Hover], true, [3, 2, 1]),
        (&[Cheer], false, [4, 3, 2]),
        (&[AirDeathStart, AirDeathEnd], false, [3; 3]),
        (&[Panic], true, [4; 3]),
    ];
    let mut scene = moving_scene();
    let u = scene.ruleset.sim.infantry.get_mut("MARCH").unwrap();
    u.crawls = Some(true);
    for &q in rows.iter().flat_map(|row| row.0) {
        u.sequences.insert(
            q.key().into(),
            glasnost_rules::sim::SequenceEntry {
                start: 5,
                count: 8,
                multiplier: 8,
                direction: None,
            },
        );
    }
    assert_eq!(u.sequences.len(), 42);
    let mut w = scene.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    for (column, speed) in [1, 3, 6].into_iter().enumerate() {
        w.game_speed = speed;
        for &(kinds, interruptible, delays) in rows {
            for &q in kinds {
                *w.obj_mut(id).unwrap().infantry.as_mut().unwrap() = Default::default();
                assert!(infantry::request(&mut w, id, q, true), "{q:?}");
                let state = w.obj(id).unwrap().infantry.as_ref().unwrap();
                let delay = delays[column];
                assert_eq!(state.seq, Some(q));
                assert_eq!(state.seq_delay, delay, "{q:?} at {speed}");
                assert_eq!(state.stage(w.tick), 0);
                assert_eq!(
                    state.stage(w.tick + 9 * delay),
                    if delay == 0 { 0 } else { 9 }
                );
                assert!(!infantry::request(&mut w, id, q, true));
                let next = if q == Walk { Stand } else { Walk };
                assert_eq!(
                    infantry::request(&mut w, id, next, false),
                    interruptible,
                    "{q:?}"
                );
            }
        }
    }
}

// spec: S-0107 claims 6 and 7 and Edge cases. Explicit zero and an
// absent substitute both keep the original walking frames in play.
#[test]
fn an_empty_panic_or_swim_cycle_keeps_the_stride() {
    use glasnost_map::terrain::land;
    use glasnost_rules::sim::MovementZone;
    for wet in [false, true] {
        let mut scene = moving_scene();
        let r = &mut scene.ruleset;
        r.globals.quirks = Layers::PLAY_FIXES.apply_quirks(r.globals.quirks).unwrap();
        let u = r.sim.infantry.get_mut("MARCH").unwrap();
        u.movement_zone = Some(MovementZone::AmphibiousDestroyer);
        u.sequences.remove("panic");
        u.sequences.get_mut("swim").unwrap().count = 0;
        let mut w = scene.build();
        let id = common::objects_of(&w, Kind::Infantry)[0];
        if wet {
            w.cells.grid.get_mut(cell(-10, 0)).unwrap().land = land::WATER;
        }
        w.obj_mut(id).unwrap().infantry.as_mut().unwrap().fear = 220;
        assert!(infantry::request(&mut w, id, Seq::Walk, true));
        w.tick += 9;
        assert!(!infantry::request(&mut w, id, Seq::Walk, false));
        let state = w.obj(id).unwrap().infantry.as_ref().unwrap();
        assert_eq!(state.seq, Some(Seq::Walk));
        assert_eq!(state.stage(w.tick), 3);
    }
}

// spec: S-0107 claims 8, 9 and Edge cases. A declared direction on a
// completed loop may turn the unit once. A later turn has to stick.
#[test]
fn a_loop_can_turn_after_its_first_completion() {
    let mut scene = moving_scene();
    let r = &mut scene.ruleset;
    r.globals.quirks = Layers::PLAY_FIXES.apply_quirks(r.globals.quirks).unwrap();
    r.sim
        .infantry
        .get_mut("MARCH")
        .unwrap()
        .sequences
        .get_mut("walk")
        .unwrap()
        .direction = Some(2);
    let mut w = scene.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    w.obj_mut(id).unwrap().walk.as_mut().unwrap().fraction = true;
    assert!(infantry::request(&mut w, id, Seq::Walk, true));
    w.tick += 21;
    infantry::sequence_turn(&mut w, id, true, true);
    assert_eq!(w.obj(id).unwrap().body.value(w.tick), 16384);
    w.tick += 1;
    let tick = w.tick;
    w.obj_mut(id).unwrap().body.set(32768, tick, false);
    infantry::sequence_turn(&mut w, id, true, true);
    assert_eq!(w.obj(id).unwrap().body.value(tick), 32768);
}

// spec: S-0107 claims 4, 5, 6, 8 and 10 (M3), S-0208 claim 6 (the tick choosing each next target).
#[test]
fn walk_loops_across_cell_boundaries_until_the_unit_stops() {
    march(Layers::REFERENCE, 20);
}

// spec: S-0208 claims 6 and 18, S-0212 claim 20, S-0107 claims 8 and 10.
// design: C7-P7. The 25th step needs a new path. This must not restart
// the sequence even though the locomotor drops its speed fraction to zero.
#[test]
fn march_across_a_path_refill() {
    march(Layers::PLAY_FIXES, 30);
}

fn march(layer: Layers, cells: i32) {
    use glasnost_sim::{save, tick};
    for speed in [1, 3, 6] {
        let mut scene = moving_scene();
        scene.ruleset.globals.quirks = layer.apply_quirks(scene.ruleset.globals.quirks).unwrap();
        scene.setup.game_speed = speed;
        let mut w = scene.build();
        let id = common::objects_of(&w, Kind::Infantry)[0];
        common::open_orders(&mut w);
        let destination = cell(-10 + cells, 0);
        common::order_move(&mut w, id, destination);
        let mut start = None;
        let mut asks = 0;
        for _ in 0..500 {
            let t = w.tick;
            let before = w.obj(id).unwrap().pos;
            tick::step(&mut w);
            let unit = w.obj(id).unwrap();
            let anim = unit.infantry.as_ref().unwrap();
            if unit.pos.cell() == destination && unit.dest.is_none() {
                break;
            }
            if unit.walk.as_ref().unwrap().target.is_some() && unit.pos == before {
                asks += 1;
            }
            if unit.pos != before || start.is_some() {
                let t0 = *start.get_or_insert(t);
                assert_eq!(anim.seq, Some(Seq::Walk), "speed {speed}, tick {t}");
                assert_eq!(anim.stage(t), (t - t0) / 3, "speed {speed}, tick {t}");
                if matches!(asks, 4 | 25) && unit.pos == before {
                    w = save::load(&save::save(&w), w.rules_arc(), w.catalogue_arc()).unwrap();
                }
            } else {
                assert_eq!(anim.seq, Some(Seq::Stand), "no step yet");
            }
        }
        assert_eq!(asks, cells);
        assert_eq!(w.obj(id).unwrap().pos.cell(), destination);
        tick::step(&mut w);
        assert_eq!(
            w.obj(id).unwrap().infantry.as_ref().unwrap().seq,
            Some(Seq::Stand)
        );
    }
}

// spec: S-0107 claim 7 and M17(a), S-0402 claims 14 and 26 (fill fraction exactly one).
#[test]
fn carry_requires_a_master_and_a_full_load_and_precedes_swimming_and_panic() {
    use glasnost_map::terrain::land;
    use glasnost_rules::sim::MovementZone;
    use glasnost_sim::econ::slaves::SlaveState;
    let mut scene = moving_scene();
    scene
        .ruleset
        .sim
        .infantry
        .get_mut("MARCH")
        .unwrap()
        .movement_zone = Some(MovementZone::AmphibiousDestroyer);
    scene
        .vehicle("MASTER", unit_type(common::TRACK, 4, 5))
        .place_unit(0, "MASTER", cell(0, 0), 0);
    let mut w = scene.build();
    let id = common::objects_of(&w, Kind::Infantry)[0];
    let master = common::objects_of(&w, Kind::Vehicle)[0];
    for (terrain, owner, load, want) in [
        (land::CLEAR, Some(master), vec![1, 1], Seq::Panic),
        (land::CLEAR, Some(master), vec![1, 2], Seq::Carry),
        (land::CLEAR, Some(master), vec![2, 2], Seq::Panic),
        (land::CLEAR, None, vec![1, 2], Seq::Panic),
        (land::WATER, Some(master), vec![1, 1], Seq::Swim),
        (land::WATER, Some(master), vec![1, 2], Seq::Carry),
    ] {
        w.cells.grid.get_mut(cell(-10, 0)).unwrap().land = terrain;
        let o = w.obj_mut(id).unwrap();
        o.econ.slave = Some(SlaveState {
            master: owner,
            load,
            ..Default::default()
        });
        o.infantry.as_mut().unwrap().fear = 220;
        infantry::request(&mut w, id, Seq::Walk, true);
        assert_eq!(
            w.obj(id).unwrap().infantry.as_ref().unwrap().seq,
            Some(want)
        );
    }
}
