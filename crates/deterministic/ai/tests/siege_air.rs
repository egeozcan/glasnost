//! #468 (design: own AI): the siege's strikes keep to the base brain's
//! reservations. A unit the base keeps back from an air attacker (#434) is
//! not sent out on a strike while it is kept back, and does not join the
//! strike's units. Beta (the AI house under test) plays the siege on the
//! synthetic M7b skirmish of `air_common`: its GUNR near home is hit by
//! Alpha's hovering DISC, gets away, and stands at its goal while the disc
//! hangs about; then enough tanks for a strike stand idle at home.
//! Synthetic data only.

mod air_common;

use air_common::*;
use glasnost_ai::fixture_m7b as kit;
use glasnost_ai::scripts::{AiScript, Schedule, View};
use glasnost_ai::siege::{Siege, tuning};
use glasnost_map::CellXY;
use glasnost_sim::orders::{self, Order};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::testkit;
use glasnost_sim::world::{AiDifficulty, ObjectId, World};

/// Where the unit stands near home, from Beta's home (as in
/// `tests/air_attack.rs`).
const NEAR_HOME: (i32, i32) = (4, -16); // nocite: a synthetic scene

/// The disc hovers two cells east of the unit it shoots.
const OVER: i32 = 2; // nocite: a synthetic scene

/// The ticks within which the base keeps the unit back while the disc
/// hangs about (`air_attack`'s hold, design: own AI #434).
const HOLD: i32 = 450; // nocite: design: own AI (#434)

/// Runs one tick with Beta played by `s` at `level`; returns its orders.
fn step(w: &mut World, s: &mut Siege, level: AiDifficulty) -> Vec<Order> {
    let schedule = Schedule::of(BETA, w.tick);
    let view = View::new(w, BETA);
    let out = AiScript::think(s, &view, schedule, level, None, &mut ());
    for o in out.clone() {
        orders::issue(w, BETA, o);
    }
    testkit::run(w, 1);
    out
}

/// Whether unit `id` stands idle (no behaviour, or guarding).
fn idle(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| {
        matches!(
            o.beh.current,
            None | Some(Behaviour::Guard | Behaviour::AreaGuard)
        )
    })
}

/// Whether `o` is an attack-move.
fn attack_move(o: &Order) -> bool {
    matches!(
        o,
        Order::Behaviour {
            attack_move: true,
            ..
        }
    )
}

/// `n` gun vehicles of Beta on free cells by its home.
fn tanks(w: &mut World, n: usize) -> Vec<ObjectId> {
    let h = home(w);
    let mut out = Vec::new();
    // nocite: test data of our own (free cells a few cells from home)
    for dy in 3..9 {
        for dx in -6..=6 {
            let c = CellXY::new(h.x + dx, h.y + dy);
            if out.len() < n && w.cells.usable(c) && w.objects.values().all(|o| o.pos.cell() != c)
            {
                out.push(testkit::spawn(w, Kind::Vehicle, "GUNR", 1, c, 0));
            }
        }
    }
    assert_eq!(out.len(), n, "room for the tanks");
    out
}

// design: own AI (#468, #434, #449): a unit the base keeps back from an air attacker that hangs about is not sent out on the siege's strike, and does not join the strike's units, though it stands idle at its goal
#[test]
fn a_unit_kept_back_from_the_air_does_not_go_on_the_strike() {
    let level = AiDifficulty::Normal;
    let mut w = world();
    let x = spawn(&mut w, "GUNR", Kind::Vehicle, 1, NEAR_HOME.0, NEAR_HOME.1);
    let d = disc(&mut w, NEAR_HOME.0 + OVER, NEAR_HOME.1);
    let mut s = Siege::start(&w, &kit::map(), BETA, level);
    shoot(&mut w, d, x);
    let shot = w.tick;
    // The unit gets away and stands at its goal.
    let (mut away, mut moved) = (None, false);
    // nocite: test data of our own (within the hold)
    for _ in 0..300 {
        for o in orders_to(&step(&mut w, &mut s, level), x) {
            assert!(!attack_move(&o), "before the strike: {o:?}");
            away = away.or(move_cell(&o));
        }
        moved |= away.is_some() && !idle(&w, x);
        if moved && idle(&w, x) {
            break;
        }
    }
    let goal = away.expect("the unit is sent away from the disc");
    assert!(idle(&w, x), "it stands at its goal {goal:?}");
    // Enough tanks for a strike stand idle at home.
    // nocite: test data of our own (the level's strike count with room for the base's own parts)
    let more = tanks(&mut w, tuning(level).strike + 4);
    let mut sent = Vec::new();
    // While the disc hangs about the unit (`air_attack`'s cover) within
    // the hold.
    let covered = |w: &World| {
        let (at, a) = (w.obj(x).unwrap().pos.cell(), w.obj(d).unwrap().pos.cell());
        dist2(at, a) <= 20 * 20 // nocite: design: own AI (#434) cover cells
    };
    while w.tick - shot < HOLD - 60 && covered(&w) {
        for o in orders_to(&step(&mut w, &mut s, level), x) {
            if attack_move(&o) {
                sent.push((w.tick, o));
            }
        }
    }
    assert!(sent.is_empty(), "the kept-back unit is sent: {sent:?}");
    assert!(!s.out().contains(&x), "the kept-back unit joins the strike");
    assert!(s.strikes() >= 1, "the strike goes");
    assert!(
        more.iter().any(|id| s.out().contains(id)),
        "the tanks go on it"
    );
}
