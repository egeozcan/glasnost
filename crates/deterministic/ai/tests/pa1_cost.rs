//! The AI's think cost for perf batch PA1 (#543, #542, #540, #541, #544,
//! #545, #546): a release probe, ignored by default. Run with
//! `cargo test --release -p glasnost-ai --test pa1_cost -- --ignored --nocapture`.
//! It plays the synthetic skirmish of `fixture` with each script against
//! another and prints, per house, the time spent thinking, with the state
//! hash at the end (which must not move with a perf change). Synthetic data
//! only.

// A local timing probe: reads the host clock and prints, outside the simulation.
#![allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    clippy::disallowed_macros
)]

use std::time::{Duration, Instant};

use glasnost_ai::game::Game;
use glasnost_ai::{fixture, siege, vanguard};
use glasnost_sim::probe::{Phase, Probe};
use glasnost_sim::world::{AiDifficulty, AiSeat};

/// Adds the time from a house's `Think` mark (through the parts inside it)
/// to the next other mark to that house.
struct AiClock {
    last: Instant,
    cur: Option<u8>,
    ai: [Duration; 2],
}

impl Probe for AiClock {
    fn mark(&mut self, phase: Phase) {
        let now = Instant::now();
        if let Some(h) = self.cur {
            self.ai[usize::from(h)] += now - self.last;
        }
        self.cur = match phase {
            Phase::Think(h) => Some(h),
            Phase::Part(_) => self.cur,
            _ => None,
        };
        self.last = now;
    }
}

fn run(name: &str, seats: [AiSeat; 2]) {
    let mut s = fixture::setup(5);
    s.ai = seats.to_vec();
    let mut g = Game::new(
        fixture::rules(),
        &fixture::map(),
        "synthetic-skirmish",
        fixture::catalogue(),
        s,
    )
    .expect("the synthetic skirmish loads");
    let mut p = AiClock {
        last: Instant::now(),
        cur: None,
        ai: [Duration::ZERO; 2],
    };
    const TICKS: usize = 6000; // nocite: our own probe's length
    let t = Instant::now();
    for _ in 0..TICKS {
        g.step_with(&mut p);
    }
    let all = t.elapsed();
    println!(
        "pa1_cost {name}: tick {} total {:?} ai h0 {:?} h1 {:?} hash {}",
        g.world.tick,
        all,
        p.ai[0],
        p.ai[1],
        g.state_hash()
    );
}

fn seat(script: u8) -> AiSeat {
    AiSeat {
        script,
        difficulty: AiDifficulty::Hard,
    }
}

#[test]
#[ignore = "a timing probe for PA1; run it in release by hand"]
fn ai_think_cost() {
    run("default-default", [AiSeat::DEFAULT, AiSeat::DEFAULT]);
    run("vanguard-siege", [seat(vanguard::ID), seat(siege::ID)]);
    run("siege-vanguard", [seat(siege::ID), seat(vanguard::ID)]);
}
