//! Deterministic hooks for local gameplay mods. No interpreter runs inside the
//! simulation. The game installs an event buffer for one tick and applies
//! validated changes between ticks. Presentation effects are independent.

use glasnost_num::{F64, Rounding};

use crate::econ::TypeRef;
use crate::world::{HouseId, Object, ObjectId, Pos, World};

/// The kinds of mobile-unit facts collected during a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// Entered the map, including a return from a transport.
    Entered,
    /// Changed owner on the map.
    Captured,
    /// Survived a regular combat hit with less health.
    Damaged,
    /// Suffered a lethal combat hit.
    Destroyed,
}

impl EventKind {
    /// Names in the gameplay script API.
    pub fn name(self) -> &'static str {
        match self {
            Self::Entered => "entered",
            Self::Captured => "captured",
            Self::Damaged => "damaged",
            Self::Destroyed => "destroyed",
        }
    }

    /// All subscriptions, in stable bit order.
    // nocite: design: gameplay event API
    pub const ALL: [Self; 4] = [
        Self::Entered,
        Self::Captured,
        Self::Damaged,
        Self::Destroyed,
    ];
}

/// A script's subscriptions, or the union needed by a game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Interests(u8);

impl Interests {
    /// Subscribe once. Returns false for a duplicate.
    pub fn add(&mut self, kind: EventKind) -> bool {
        let fresh = !self.contains(kind);
        self.0 |= 1 << kind as u8;
        fresh
    }

    /// Include another script's subscriptions.
    pub fn include(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Whether there is any work to collect.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether to collect a particular kind.
    pub fn contains(self, kind: EventKind) -> bool {
        self.0 & (1 << kind as u8) != 0
    }
}

/// Facts copied at the hook. An ID need not still have a live object at
/// dispatch time, particularly after a death weapon or a transport move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Which subscription matched.
    pub kind: EventKind,
    /// The subject's stable identity, type, owner and position at the event.
    pub id: ObjectId,
    /// Type at the event.
    pub of: TypeRef,
    /// Owner at the event.
    pub owner: Option<HouseId>,
    /// Cell source at the event.
    pub pos: Pos,
    /// Health after the change, zero for a lethal hit.
    pub health: i32,
    /// Health before a hit.
    pub before: Option<i32>,
    /// Source of a hit, if known.
    pub attacker: Option<ObjectId>,
    /// Previous owner on capture.
    pub previous_owner: Option<HouseId>,
}

/// How many matching unit events a single script may receive in a tick.
pub const EVENT_LIMIT: usize = 128; // nocite: design: bounded gameplay batches

/// One bounded journal in simulation order. Keep the first EVENT_LIMIT
/// of *each* kind, so a busy subscription cannot starve another script.
#[derive(Clone, Debug, Default)]
pub struct Events {
    interests: Interests,
    counts: [u32; EventKind::ALL.len()],
    facts: Vec<Event>,
}

impl Events {
    pub(crate) fn wants_hits(&self) -> bool {
        self.interests.contains(EventKind::Damaged) || self.interests.contains(EventKind::Destroyed)
    }

    /// Reuse storage for a new tick.
    pub fn begin(&mut self, interests: Interests) {
        self.interests = interests;
        self.counts.fill(0);
        self.facts.clear();
    }

    /// Number of matching facts before truncation.
    pub fn count(&self, interests: Interests) -> u32 {
        EventKind::ALL
            .into_iter()
            .filter(|&k| interests.contains(k))
            .map(|k| self.counts[k as usize])
            .fold(0, u32::saturating_add)
    }

    /// The first matching facts in tick order.
    pub fn matching(&self, interests: Interests) -> impl Iterator<Item = &Event> {
        self.facts
            .iter()
            .filter(move |e| interests.contains(e.kind))
            .take(EVENT_LIMIT)
    }

    pub(crate) fn record(&mut self, event: Event) {
        if self.interests.contains(event.kind) {
            let count = &mut self.counts[event.kind as usize];
            if *count < EVENT_LIMIT as u32 {
                self.facts.push(event);
            }
            *count = count.saturating_add(1);
        }
    }
}

pub(crate) fn placed_or_captured(
    w: &mut World,
    id: ObjectId,
    kind: EventKind,
    old: Option<HouseId>,
) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|events| events.interests.contains(kind))
    {
        return;
    }
    let Some(o) = live_unit(w, id) else { return };
    let event = Event {
        kind,
        id,
        of: TypeRef {
            kind: o.kind,
            index: o.type_index,
        },
        owner: o.owner,
        pos: o.pos,
        health: o.health,
        before: None,
        attacker: None,
        previous_owner: old,
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(event);
    }
}

/// A script can inspect and edit only live mobile units on the map.
/// A sinking vessel can retain positive health (S-0312 claim 10).
pub fn live_unit(w: &World, id: ObjectId) -> Option<&Object> {
    let o = w.obj(id)?;
    (o.kind.is_mobile()
        && o.on_map
        && o.health > 0
        && !o.combat.killed
        && !crate::naval::sinking(w, id)
        && !crate::air::crashing(w, id)
        && !crate::jump::crashing(w, id))
    .then_some(o)
}

/// Whether the unit's locomotor consumes the per-object speed multiplier.
// spec: S-0207 F2, S-0208, S-0503 claim 4 and S-0504 claim 1.
pub fn speed_supported(o: &Object) -> bool {
    o.drive.is_some() || o.hover.is_some() || o.walk.is_some()
}

// nocite: design: whole percentage points in the gameplay API
const PERCENT: i64 = 100;

/// Nearest whole percentage for a nonnegative gameplay bonus.
pub fn percent(value: F64, mode: Rounding) -> i32 {
    value
        .mul(F64::from_i64(PERCENT, mode), mode)
        .add(crate::consts::HALF, mode)
        .to_i32_common()
}

/// Nonlethal, per-instance operations. No secondary attacks or event recursion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Set remaining hit points within the type's strength.
    Health(i32),
    /// Restore hit points up to the type's strength.
    Repair(i32),
    /// Set the movement bonus as a whole percentage.
    Speed(i32),
    /// Set the outgoing firepower multiplier as a whole percentage.
    Firepower(i32),
    /// Set the armour multiplier as a whole percentage.
    Armour(i32),
}

impl Change {
    /// Check all operations before applying a script's batch. No change can
    /// alter another operation's eligibility or maximum health.
    pub fn valid(self, w: &World, id: ObjectId) -> bool {
        let Some(o) = live_unit(w, id) else {
            return false;
        };
        match self {
            Self::Health(n) => (1..=crate::combat::damage::strength(w, id)).contains(&n),
            Self::Repair(n) => n > 0 && crate::combat::damage::strength(w, id) >= o.health,
            // nocite: design: bounded gameplay bonuses, deliberately nonzero
            Self::Speed(n) | Self::Firepower(n) | Self::Armour(n) => {
                (25..=300).contains(&n) && (!matches!(self, Self::Speed(_)) || speed_supported(o))
            }
        }
    }

    /// Apply a validated operation. Ignore an invalid or departed target.
    pub fn apply(self, w: &mut World, id: ObjectId) {
        if !self.valid(w, id) {
            return;
        }
        let mode = w.rules().mode;
        let strength = crate::combat::damage::strength(w, id);
        let Some(o) = w.obj_mut(id) else { return };
        let factor = |n| F64::from_i64(i64::from(n), mode).div(F64::from_i64(PERCENT, mode), mode);
        let before = o.health;
        match self {
            Self::Health(n) => o.health = n,
            Self::Repair(n) => o.health = o.health.saturating_add(n).min(strength),
            // spec: S-0520 claims 19–20, S-0302 F1 and F2, S-0207 F2, S-0208
            // The gameplay API replaces these same instance bonuses.
            Self::Speed(n) => o.speed_bonus = factor(n),
            Self::Firepower(n) => o.combat.firepower_mult = factor(n),
            Self::Armour(n) => o.combat.armour_mult = factor(n),
        }
        if o.health > before {
            // spec: S-0314 claim 9 and S-0616 claim 1 (the healing smoke mark).
            let health = o.health;
            crate::combat::heal::smoke_heal_mark(w, id, health, strength);
        }
    }
}
