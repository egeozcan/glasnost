//! Our Deathmatch opponent (docs/game/deathmatch.md). Each plan here reads
//! only public information (the clock, the last-call snapshot, the map once
//! it is revealed) and the house's own base, queues and units, and acts
//! through orders a person could give.
//!
//! - [`plan`]: the tunable plan every computer seat plays, with its tuned
//!   knobs.
//! - `baseline`: the first plan, kept as it shipped so the tournament tool
//!   (`glasnost-headless dm-tournament`) can measure later plans against
//!   it.

mod baseline;
pub mod plan;

use std::sync::Arc;

use glasnost_sim::orders::Order;
use glasnost_sim::world::{HouseId, World};

use crate::scripted::{ThinkInput, TickRoster};

pub use plan::{Knobs, Patience, Tactic};

/// A Deathmatch plan the tournament tool can seat (design: own AI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// The first plan.
    Baseline,
    /// The tunable plan with these knobs.
    Tuned(Knobs),
}

/// The plan every computer seat plays.
// nocite: design: own AI (the tournament-tuned knobs)
pub const DEFAULT: Strategy = Strategy::Tuned(Knobs::DEFAULT);

impl Strategy {
    /// The plan's name in the tool's options and reports: `baseline`,
    /// `plan` for the default, else
    /// `plan:RESERVE:VEHICLES_FIRST:GATHER:TACTIC`, the tactic `hunt`,
    /// `together` or `patient:RATIO:HOLD:RADIUS`, the flags `0` or `1`.
    pub fn name(self) -> String {
        let k = match self {
            Self::Baseline => return "baseline".into(),
            Self::Tuned(k) if k == Knobs::DEFAULT => return "plan".into(),
            Self::Tuned(k) => k,
        };
        let tactic = match k.tactic {
            Tactic::Hunt => "hunt".into(),
            Tactic::Together => "together".into(),
            Tactic::Patient(p) => format!("patient:{}:{}:{}", p.ratio, p.hold, p.radius),
        };
        format!(
            "plan:{}:{}:{}:{tactic}",
            k.reserve,
            u8::from(k.vehicles_first),
            u8::from(k.gather)
        )
    }

    /// The plan of a name ([`Strategy::name`]'s form).
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "baseline" => return Some(Self::Baseline),
            "plan" => return Some(DEFAULT),
            _ => {}
        }
        let p: Vec<&str> = s.strip_prefix("plan:")?.split(':').collect();
        let flag = |x: &str| match x {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        };
        // nocite: the name's fields, in order
        let tactic = match p.get(3..)? {
            ["hunt"] => Tactic::Hunt,
            ["together"] => Tactic::Together,
            ["patient", ratio, hold, radius] => Tactic::Patient(Patience {
                ratio: ratio.parse().ok()?,
                hold: hold.parse().ok()?,
                radius: radius.parse().ok()?,
            }),
            _ => return None,
        };
        // nocite: the name's fields, in order
        Some(Self::Tuned(Knobs {
            reserve: p[0].parse().ok()?,
            vehicles_first: flag(p[1])?,
            gather: flag(p[2])?,
            tactic,
        }))
    }
}

/// The orders of house `h` this tick under the default plan, using a shared
/// per-tick [`TickRoster`].
pub(crate) fn think_with_roster(
    w: &World,
    h: HouseId,
    seed: u32,
    roster: Arc<TickRoster>,
) -> Vec<Order> {
    think_as_input(w, h, seed, DEFAULT, ThinkInput::Roster(roster))
}

/// The orders of house `h` this tick under plan `s`.
pub fn think_as(w: &World, h: HouseId, seed: u32, s: Strategy) -> Vec<Order> {
    think_as_input(w, h, seed, s, ThinkInput::None)
}

fn think_as_input(w: &World, h: HouseId, seed: u32, s: Strategy, input: ThinkInput) -> Vec<Order> {
    match s {
        Strategy::Baseline => baseline::think_input(w, h, seed, input),
        Strategy::Tuned(k) => plan::think_input(w, h, seed, &k, input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse_back() {
        for name in [
            "baseline",
            "plan",
            "plan:100:0:1:hunt",
            "plan:200:1:0:together",
            "plan:0:1:1:patient:15:0:12",
        ] {
            assert_eq!(
                Strategy::parse(name).map(Strategy::name).as_deref(),
                Some(name)
            );
        }
        assert_eq!(Strategy::parse("plan:1:2:3"), None);
    }
}
