//! Deterministic hooks and budgeted actions for gameplay mods. No interpreter
//! runs inside the simulation. The game installs an event buffer for one tick
//! and applies validated changes between ticks. Presentation effects are
//! independent.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_map::objects::facing_from_value;
use glasnost_map::{CellXY, NO_OVERLAY};
use glasnost_num::{F64, Rounding};
use serde::{Deserialize, Serialize};

use crate::combat::area::{Detonation, detonate};
use crate::combat::data::WeaponId;
use crate::econ::TypeRef;
use crate::econ::placement::{Test, WallRule};
use crate::mod_actions::ModTarget;
use crate::orders::Order;
use crate::rules::{Behaviour, Kind, Locomotor};
use crate::superweapons::SwKind;
use crate::world::{HouseId, HouseRole, Layer, Object, ObjectId, Pos, Target, World};

/// How many matching events of a single kind may be recorded in a tick, and how
/// many total matching events a single script may receive in a tick.
pub const EVENT_LIMIT: usize = 128; // nocite: design: bounded gameplay batches

/// Global cap on live objects when gameplay scripts spawn entities or terrain.
pub const MAX_WORLD_OBJECTS: usize = 4096; // nocite: design: bounded gameplay world object cap

/// Maximum credits assignable to a house by gameplay scripts.
pub const MAX_CREDITS: i32 = 1_000_000_000; // nocite: design: bounded gameplay credit cap

/// Absolute limit on per-house gameplay power output/drain offsets.
pub const POWER_OFFSET_LIMIT: i32 = 100_000; // nocite: design: bounded gameplay power offset cap

/// Maximum distinct objects that may carry gameplay tags simultaneously.
pub const MAX_TAGGED_OBJECTS: usize = 512; // nocite: design: bounded gameplay tag store

/// Maximum tags attached to a single object.
pub const MAX_TAGS_PER_OBJECT: usize = 8; // nocite: design: bounded per-object tag cap

/// Maximum UTF-8 byte length of a tag key.
pub const MAX_TAG_KEY_BYTES: usize = 32; // nocite: design: bounded tag key length

/// Maximum UTF-8 byte length of a string tag value.
pub const MAX_TAG_VALUE_BYTES: usize = 64; // nocite: design: bounded tag value length

// spec: S-0009 Constants (high-bridge overlay indices 24, 25, 237, 238)
const HIGH_BRIDGE_OVERLAYS: [u8; 4] = [24, 25, 237, 238];

/// The kinds of simulation facts collected during a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EventKind {
    /// A mobile unit entered the map, including a return from a transport.
    Entered = 0,
    /// A mobile unit changed owner on the map.
    Captured = 1,
    /// A mobile unit survived a regular combat hit with less health.
    Damaged = 2, // nocite: design: gameplay v1 event bit
    /// A mobile unit suffered a lethal combat hit.
    Destroyed = 3, // nocite: design: gameplay v1 event bit
    /// A building entered play on the map.
    BuildingConstructed = 4, // nocite: design: gameplay v2 event bit
    /// A building began selling (or was sold immediately).
    BuildingSold = 5, // nocite: design: gameplay v2 event bit
    /// A building changed owner on the map.
    BuildingCaptured = 6, // nocite: design: gameplay v2 event bit
    /// A building survived a regular combat hit with less health.
    BuildingDamaged = 7, // nocite: design: gameplay v2 event bit
    /// A building suffered a lethal combat hit.
    BuildingDestroyed = 8, // nocite: design: gameplay v2 event bit
    /// A production item started or was queued on a production line.
    ProductionQueued = 9, // nocite: design: gameplay v2 event bit
    /// A production item finished building.
    ProductionCompleted = 10, // nocite: design: gameplay v2 event bit
    /// A production item or queued copy was cancelled.
    ProductionCancelled = 11, // nocite: design: gameplay v2 event bit
    /// A unit or building fired a non-void weapon shot.
    WeaponFired = 12, // nocite: design: gameplay v2 event bit
    /// A superweapon launched its effect.
    SuperweaponLaunched = 13, // nocite: design: gameplay v2 event bit
    /// A house was defeated.
    HouseDefeated = 14, // nocite: design: gameplay v2 event bit
    /// The match outcome was determined by the simulation.
    Victory = 15, // nocite: design: gameplay v2 event bit
    /// A house committed a mod-defined action in the order phase.
    ModAction = 16, // nocite: design: #632 gameplay v2 event bit
}

impl EventKind {
    /// Names in the gameplay script API.
    pub fn name(self) -> &'static str {
        match self {
            Self::Entered => "entered",
            Self::Captured => "captured",
            Self::Damaged => "damaged",
            Self::Destroyed => "destroyed",
            Self::BuildingConstructed => "building_constructed",
            Self::BuildingSold => "building_sold",
            Self::BuildingCaptured => "building_captured",
            Self::BuildingDamaged => "building_damaged",
            Self::BuildingDestroyed => "building_destroyed",
            Self::ProductionQueued => "production_queued",
            Self::ProductionCompleted => "production_completed",
            Self::ProductionCancelled => "production_cancelled",
            Self::WeaponFired => "weapon_fired",
            Self::SuperweaponLaunched => "superweapon_launched",
            Self::HouseDefeated => "house_defeated",
            Self::Victory => "victory",
            Self::ModAction => "mod_action",
        }
    }

    /// Original v1 subscriptions, in stable bit order (preserved in v1 digests).
    // nocite: design: gameplay v1 event API
    pub const V1: [Self; 4] = [
        Self::Entered,
        Self::Captured,
        Self::Damaged,
        Self::Destroyed,
    ];

    /// Original v2 subscriptions in digest order. Later opt-ins have separate tags.
    // nocite: design: gameplay v2 event API
    pub const V2: [Self; 12] = [
        Self::BuildingConstructed,
        Self::BuildingSold,
        Self::BuildingCaptured,
        Self::BuildingDamaged,
        Self::BuildingDestroyed,
        Self::ProductionQueued,
        Self::ProductionCompleted,
        Self::ProductionCancelled,
        Self::WeaponFired,
        Self::SuperweaponLaunched,
        Self::HouseDefeated,
        Self::Victory,
    ];

    /// All subscriptions, in stable bit order.
    // nocite: design: gameplay event API
    pub const ALL: [Self; 17] = [
        Self::Entered,
        Self::Captured,
        Self::Damaged,
        Self::Destroyed,
        Self::BuildingConstructed,
        Self::BuildingSold,
        Self::BuildingCaptured,
        Self::BuildingDamaged,
        Self::BuildingDestroyed,
        Self::ProductionQueued,
        Self::ProductionCompleted,
        Self::ProductionCancelled,
        Self::WeaponFired,
        Self::SuperweaponLaunched,
        Self::HouseDefeated,
        Self::Victory,
        Self::ModAction,
    ];
}

/// A script's subscriptions, or the union needed by a game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Interests(u32);

impl Interests {
    /// Subscribe once. Returns false for a duplicate.
    pub fn add(&mut self, kind: EventKind) -> bool {
        let fresh = !self.contains(kind);
        self.0 |= 1u32 << (kind as u8);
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

    /// Whether any v2 event kind is subscribed.
    pub fn has_v2(self) -> bool {
        // nocite: design: bitmask above the 4 v1 event bits
        (self.0 >> 4) != 0
    }

    /// Whether to collect a particular kind.
    pub fn contains(self, kind: EventKind) -> bool {
        self.0 & (1u32 << (kind as u8)) != 0
    }
}

/// Fixed-size, zero-allocation snapshot of a consumed choice card's identity
/// carried by [`EventExtra::ModAction`] (#634).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChoiceEvent {
    /// Zero-based engine dispatch index of the publishing script.
    pub publisher: u8,
    /// ASCII key bytes (valid in `..usize::from(key_len)`).
    pub key: [u8; crate::mod_hud::MAX_KEY_BYTES],
    /// Number of valid bytes in `key`.
    pub key_len: u8,
}

impl ChoiceEvent {
    /// Build a snapshot from a publisher index and a valid HUD record key.
    pub fn new(publisher: u8, id: &str) -> Self {
        let bytes = id.as_bytes();
        let len = bytes.len().min(crate::mod_hud::MAX_KEY_BYTES);
        let mut key = [0u8; crate::mod_hud::MAX_KEY_BYTES];
        key[..len].copy_from_slice(&bytes[..len]);
        Self {
            publisher,
            key,
            key_len: len as u8,
        }
    }

    /// Borrow the stored choice key as a string slice.
    pub fn key_str(&self) -> &str {
        let len = usize::from(self.key_len).min(self.key.len());
        std::str::from_utf8(&self.key[..len]).unwrap_or("")
    }
}

/// Compact, zero-allocation payload specific to an event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventExtra {
    /// No extra payload.
    None,
    /// Boolean flag (e.g. `by_order`, `packs`, `queued`).
    Flag(bool),
    /// Previous owner on a capture.
    PreviousOwner(Option<HouseId>),
    /// Combat hit details.
    Hit {
        /// Health before the hit.
        before: i32,
        /// Source object of the hit, if known.
        attacker: Option<ObjectId>,
    },
    /// Production cancellation refund.
    Refund(i32),
    /// Weapon firing details.
    Weapon {
        /// Weapon identifier in `CombatRules`.
        weapon: WeaponId,
        /// Target cell coordinate.
        target_cell: CellXY,
        /// Target object, if targeting an object.
        target_obj: Option<ObjectId>,
    },
    /// Superweapon launch details.
    Superweapon {
        /// Superweapon type index in `SuperweaponRules::types`.
        sw: u32,
    },
    /// Match outcome bitsets (up to 256 houses, zero allocation).
    Victory {
        /// Bitset of winning player houses.
        // nocite: design: 256-bit house mask (4 x u64)
        winners: [u64; 4],
        /// Bitset of losing player houses.
        // nocite: design: 256-bit house mask (4 x u64)
        losers: [u64; 4],
        /// True when no player house won.
        draw: bool,
    },
    /// Snapshot at commitment, before the effect can move or kill an object.
    ModAction {
        /// Canonical index in the match's immutable action definitions.
        action_id: u8,
        /// Actor for a unit or building ability.
        source: Option<ObjectId>,
        /// Validated target, preserving the distinction between self and unit.
        target: ModTarget,
        /// Resolved target cell, absent for untargeted and choice actions.
        target_cell: Option<CellXY>,
        /// Consumed HUD choice card snapshot, present only for choice actions (#634).
        choice: Option<ChoiceEvent>,
    },
}

/// Facts copied at the hook. An ID need not still have a live object at
/// dispatch time, particularly after a death weapon or a transport move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Which subscription matched.
    pub kind: EventKind,
    /// Subject object ID (0 when the event is house- or production-scoped).
    pub id: ObjectId,
    /// Subject or produced type.
    pub of: TypeRef,
    /// Owner/house at the event.
    pub owner: Option<HouseId>,
    /// Position at the event.
    pub pos: Pos,
    /// Health after the change, zero for lethal hits or non-object events.
    pub health: i32,
    /// Event-kind-specific payload.
    pub extra: EventExtra,
}

impl Event {
    /// Construct a combat hit event (unit or building, damaged or destroyed).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hit(
        kind: EventKind,
        id: ObjectId,
        of: TypeRef,
        owner: Option<HouseId>,
        pos: Pos,
        health: i32,
        before: i32,
        attacker: Option<ObjectId>,
    ) -> Self {
        Self {
            kind,
            id,
            of,
            owner,
            pos,
            health,
            extra: EventExtra::Hit { before, attacker },
        }
    }
}

/// One bounded journal in simulation order. Keep the first `EVENT_LIMIT`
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

    pub(crate) fn wants_building_hits(&self) -> bool {
        self.interests.contains(EventKind::BuildingDamaged)
            || self.interests.contains(EventKind::BuildingDestroyed)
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

    /// Keep all subscribed action commits and the earliest remaining matches
    /// in tick order. Reservation is per listener and uses actual commits.
    // nocite: design: #632 at most 16 action commits fit within EVENT_LIMIT
    pub fn matching(&self, interests: Interests) -> impl Iterator<Item = &Event> {
        let reserved = if interests.contains(EventKind::ModAction) {
            self.counts[EventKind::ModAction as usize] as usize
        } else {
            0
        };
        let mut ordinary = EVENT_LIMIT.saturating_sub(reserved);
        self.facts
            .iter()
            .filter(move |e| {
                if !interests.contains(e.kind) {
                    return false;
                }
                if e.kind == EventKind::ModAction {
                    return true;
                }
                if ordinary == 0 {
                    return false;
                }
                ordinary -= 1;
                true
            })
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

/// Only listeners still active after the start batch arm this tick's journal.
pub(crate) fn wants_mod_action(w: &World) -> bool {
    w.gameplay_events
        .as_ref()
        .is_some_and(|events| events.interests.contains(EventKind::ModAction))
}

// spec: S-0213, S-0203 order phase. The broadcast itself is design #632, #634.
pub(crate) fn mod_action(
    w: &mut World,
    h: HouseId,
    action_id: u8,
    source: Option<ObjectId>,
    target: ModTarget,
    choice: Option<ChoiceEvent>,
) {
    if !wants_mod_action(w) {
        return;
    }
    let target_cell = match target {
        ModTarget::None | ModTarget::Choice { .. } => None,
        ModTarget::Cell(cell) => Some(cell),
        ModTarget::SelfActor => source.and_then(|id| w.obj(id)).map(|o| o.pos.cell()),
        ModTarget::Unit(id) => w.obj(id).map(|o| o.pos.cell()),
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(Event {
            kind: EventKind::ModAction,
            id: ObjectId(0),
            of: TypeRef {
                kind: Kind::Building,
                index: 0,
            },
            owner: Some(h),
            pos: Pos::default(),
            health: 0,
            extra: EventExtra::ModAction {
                action_id,
                source,
                target,
                target_cell,
                choice,
            },
        });
    }
}

pub(crate) fn entered(w: &mut World, id: ObjectId, by_order: bool) {
    let Some(o) = w.obj(id) else { return };
    if o.kind == Kind::Building {
        if !w
            .gameplay_events
            .as_ref()
            .is_some_and(|e| e.interests.contains(EventKind::BuildingConstructed))
        {
            return;
        }
        let Some(b) = live_building(w, id) else {
            return;
        };
        let ev = Event {
            kind: EventKind::BuildingConstructed,
            id,
            of: TypeRef {
                kind: b.kind,
                index: b.type_index,
            },
            owner: b.owner,
            pos: b.pos,
            health: b.health,
            extra: EventExtra::Flag(by_order),
        };
        if let Some(events) = &mut w.gameplay_events {
            events.record(ev);
        }
    } else if o.kind.is_mobile() {
        if !w
            .gameplay_events
            .as_ref()
            .is_some_and(|e| e.interests.contains(EventKind::Entered))
        {
            return;
        }
        let Some(u) = live_unit(w, id) else { return };
        let ev = Event {
            kind: EventKind::Entered,
            id,
            of: TypeRef {
                kind: u.kind,
                index: u.type_index,
            },
            owner: u.owner,
            pos: u.pos,
            health: u.health,
            extra: EventExtra::None,
        };
        if let Some(events) = &mut w.gameplay_events {
            events.record(ev);
        }
    }
}

pub(crate) fn captured(w: &mut World, id: ObjectId, old: Option<HouseId>) {
    let Some(o) = w.obj(id) else { return };
    if o.kind == Kind::Building {
        if !w
            .gameplay_events
            .as_ref()
            .is_some_and(|e| e.interests.contains(EventKind::BuildingCaptured))
        {
            return;
        }
        let Some(b) = live_building(w, id) else {
            return;
        };
        let ev = Event {
            kind: EventKind::BuildingCaptured,
            id,
            of: TypeRef {
                kind: b.kind,
                index: b.type_index,
            },
            owner: b.owner,
            pos: b.pos,
            health: b.health,
            extra: EventExtra::PreviousOwner(old),
        };
        if let Some(events) = &mut w.gameplay_events {
            events.record(ev);
        }
    } else if o.kind.is_mobile() {
        if !w
            .gameplay_events
            .as_ref()
            .is_some_and(|e| e.interests.contains(EventKind::Captured))
        {
            return;
        }
        let Some(u) = live_unit(w, id) else { return };
        let ev = Event {
            kind: EventKind::Captured,
            id,
            of: TypeRef {
                kind: u.kind,
                index: u.type_index,
            },
            owner: u.owner,
            pos: u.pos,
            health: u.health,
            extra: EventExtra::PreviousOwner(old),
        };
        if let Some(events) = &mut w.gameplay_events {
            events.record(ev);
        }
    }
}

pub(crate) fn building_sold(w: &mut World, id: ObjectId, packs: bool) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::BuildingSold))
    {
        return;
    }
    let Some(b) = live_building(w, id) else {
        return;
    };
    let ev = Event {
        kind: EventKind::BuildingSold,
        id,
        of: TypeRef {
            kind: b.kind,
            index: b.type_index,
        },
        owner: b.owner,
        pos: b.pos,
        health: b.health,
        extra: EventExtra::Flag(packs),
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn production_queued(w: &mut World, house: HouseId, of: TypeRef, queued: bool) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::ProductionQueued))
    {
        return;
    }
    let ev = Event {
        kind: EventKind::ProductionQueued,
        id: ObjectId(0),
        of,
        owner: Some(house),
        pos: Pos::default(),
        health: 0,
        extra: EventExtra::Flag(queued),
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn production_completed(w: &mut World, house: HouseId, of: TypeRef) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::ProductionCompleted))
    {
        return;
    }
    let ev = Event {
        kind: EventKind::ProductionCompleted,
        id: ObjectId(0),
        of,
        owner: Some(house),
        pos: Pos::default(),
        health: 0,
        extra: EventExtra::None,
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn production_cancelled(w: &mut World, house: HouseId, of: TypeRef, refund: i32) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::ProductionCancelled))
    {
        return;
    }
    let ev = Event {
        kind: EventKind::ProductionCancelled,
        id: ObjectId(0),
        of,
        owner: Some(house),
        pos: Pos::default(),
        health: 0,
        extra: EventExtra::Refund(refund),
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn weapon_fired(
    w: &mut World,
    firer: ObjectId,
    of: TypeRef,
    owner: Option<HouseId>,
    pos: Pos,
    weapon: WeaponId,
    (target, target_cell): (Target, CellXY),
) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::WeaponFired))
    {
        return;
    }
    let target_obj = match target {
        Target::Cell(_) => None,
        Target::Object(tid) => Some(tid),
    };
    let ev = Event {
        kind: EventKind::WeaponFired,
        id: firer,
        of,
        owner,
        pos,
        health: w.obj(firer).map_or(0, |o| o.health),
        extra: EventExtra::Weapon {
            weapon,
            target_cell,
            target_obj,
        },
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn superweapon_launched(w: &mut World, house: HouseId, sw: u32, cell: CellXY) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::SuperweaponLaunched))
    {
        return;
    }
    let ev = Event {
        kind: EventKind::SuperweaponLaunched,
        id: ObjectId(0),
        of: TypeRef {
            kind: Kind::Building,
            index: 0,
        },
        owner: Some(house),
        pos: Pos::centre(cell, 0),
        health: 0,
        extra: EventExtra::Superweapon { sw },
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn house_defeated(w: &mut World, house: HouseId) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::HouseDefeated))
    {
        return;
    }
    let ev = Event {
        kind: EventKind::HouseDefeated,
        id: ObjectId(0),
        of: TypeRef {
            kind: Kind::Building,
            index: 0,
        },
        owner: Some(house),
        pos: Pos::default(),
        health: 0,
        extra: EventExtra::None,
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

pub(crate) fn victory_ended(w: &mut World) {
    if !w
        .gameplay_events
        .as_ref()
        .is_some_and(|e| e.interests.contains(EventKind::Victory))
    {
        return;
    }
    // nocite: design: 256-bit house bitsets (4 x u64)
    let mut winners = [0u64; 4];
    // nocite: design: 256-bit house bitsets (4 x u64)
    let mut losers = [0u64; 4];
    let mut any_winner = false;
    for (i, h) in w.houses.iter().enumerate() {
        let Some(v) = h.econ.result.verdict else {
            continue;
        };
        // nocite: design: bit index within 64-bit word
        let word = i / 64;
        let bit = i % 64; // nocite: design: bit offset within 64-bit word
        if word >= winners.len() {
            continue;
        }
        match v {
            crate::econ::victory::Verdict::Win => {
                winners[word] |= 1u64 << bit;
                any_winner = true;
            }
            crate::econ::victory::Verdict::Loss => {
                losers[word] |= 1u64 << bit;
            }
        }
    }
    let ev = Event {
        kind: EventKind::Victory,
        id: ObjectId(0),
        of: TypeRef {
            kind: Kind::Building,
            index: 0,
        },
        owner: None,
        pos: Pos::default(),
        health: 0,
        extra: EventExtra::Victory {
            winners,
            losers,
            draw: !any_winner,
        },
    };
    if let Some(events) = &mut w.gameplay_events {
        events.record(ev);
    }
}

/// Maximum serialized byte size accepted for a `World::gameplay_ext` save tail.
// nocite: design: bounded gameplay extension save cap (512 KiB > worst-case 512x8 tags + 256 power offsets)
pub const MAX_GAMEPLAY_EXT_SAVE_BYTES: usize = 512 * 1024;
// nocite: design: HouseId(u8) allows at most 256 houses
const MAX_EXT_HOUSES: usize = 256;

/// Scalar metadata value attached to an object by gameplay scripts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum TagValue {
    /// 64-bit signed integer.
    Int(i64),
    /// Boolean flag.
    Bool(bool),
    /// Short UTF-8 text (at most `MAX_TAG_VALUE_BYTES` bytes).
    Text(String),
}

struct BoundedTagStr<const MAX: usize, const NON_EMPTY: bool>(String);

impl<'de, const MAX: usize, const NON_EMPTY: bool> Deserialize<'de>
    for BoundedTagStr<MAX, NON_EMPTY>
{
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<const MAX: usize, const NON_EMPTY: bool>;
        impl<const MAX: usize, const NON_EMPTY: bool> serde::de::Visitor<'_> for V<MAX, NON_EMPTY> {
            type Value = BoundedTagStr<MAX, NON_EMPTY>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "a UTF-8 string of at most {MAX} bytes")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if (NON_EMPTY && v.is_empty()) || v.len() > MAX {
                    return Err(E::custom("gameplay tag string length out of bounds"));
                }
                Ok(BoundedTagStr(v.to_owned()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Self::Value, E> {
                if (NON_EMPTY && v.is_empty()) || v.len() > MAX {
                    return Err(E::custom("gameplay tag string length out of bounds"));
                }
                Ok(BoundedTagStr(v))
            }
        }
        deserializer.deserialize_str(V::<MAX, NON_EMPTY>)
    }
}

impl<'de> Deserialize<'de> for TagValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        enum TagField {
            Int,
            Bool,
            Text,
        }
        impl<'de> Deserialize<'de> for TagField {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct FV;
                impl serde::de::Visitor<'_> for FV {
                    type Value = TagField;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("TagValue variant")
                    }
                    fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                        match v {
                            0 => Ok(TagField::Int),
                            1 => Ok(TagField::Bool),
                            // nocite: design: TagValue enum discriminant 2 (Text)
                            2 => Ok(TagField::Text),
                            _ => Err(E::custom("unknown TagValue variant")),
                        }
                    }
                    fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                        match v {
                            "Int" => Ok(TagField::Int),
                            "Bool" => Ok(TagField::Bool),
                            "Text" => Ok(TagField::Text),
                            _ => Err(E::custom("unknown TagValue variant")),
                        }
                    }
                }
                deserializer.deserialize_identifier(FV)
            }
        }
        struct TV;
        impl<'de> serde::de::Visitor<'de> for TV {
            type Value = TagValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("TagValue")
            }
            fn visit_enum<A: serde::de::EnumAccess<'de>>(
                self,
                data: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::VariantAccess;
                let (tag, variant) = data.variant::<TagField>()?;
                match tag {
                    TagField::Int => Ok(TagValue::Int(variant.newtype_variant()?)),
                    TagField::Bool => Ok(TagValue::Bool(variant.newtype_variant()?)),
                    TagField::Text => {
                        let s: BoundedTagStr<MAX_TAG_VALUE_BYTES, false> =
                            variant.newtype_variant()?;
                        Ok(TagValue::Text(s.0))
                    }
                }
            }
        }
        deserializer.deserialize_enum("TagValue", &["Int", "Bool", "Text"], TV)
    }
}

/// Optional gameplay-mod state stored on `World` and persisted in the
/// `GAMEPLAY_EXT_BIT` save extension.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct GameplayExt {
    /// Suppresses default elimination checks in `econ::victory`.
    pub override_victory: bool,
    /// Enforces `MAX_WORLD_OBJECTS` across synchronous and deferred object
    /// creation for the remainder of a v2 gameplay-scripted match.
    pub object_cap: bool,
    /// Non-zero `(output_offset, drain_offset)` adjustments per house.
    pub power_offsets: BTreeMap<HouseId, (i32, i32)>,
    /// Bounded per-object lifetime metadata tags, pruned on object removal.
    pub tags: BTreeMap<ObjectId, BTreeMap<String, TagValue>>,
    /// Houses defeated via gameplay script `defeat_house` whose external unit/building
    /// commands are blocked (preserving surviving armies under `defeat_house(h, false)`).
    pub defeated_locked: BTreeSet<HouseId>,
}

struct BoundedPowerOffsets(BTreeMap<HouseId, (i32, i32)>);

impl<'de> Deserialize<'de> for BoundedPowerOffsets {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = BoundedPowerOffsets;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bounded power offsets map")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let mut out = BTreeMap::new();
                while let Some((h, (o, d))) = map.next_entry::<HouseId, (i32, i32)>()? {
                    if out.len() >= MAX_EXT_HOUSES {
                        return Err(A::Error::custom("too many gameplay power offsets"));
                    }
                    if (o, d) == (0, 0)
                        || !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&o)
                        || !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&d)
                    {
                        return Err(A::Error::custom("invalid gameplay power offset"));
                    }
                    if out.insert(h, (o, d)).is_some() {
                        return Err(A::Error::custom("duplicate gameplay power offset house"));
                    }
                }
                Ok(BoundedPowerOffsets(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct BoundedObjectTags(BTreeMap<String, TagValue>);

impl<'de> Deserialize<'de> for BoundedObjectTags {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = BoundedObjectTags;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bounded per-object tag map")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let mut out = BTreeMap::new();
                while let Some((k, v)) =
                    map.next_entry::<BoundedTagStr<MAX_TAG_KEY_BYTES, true>, TagValue>()?
                {
                    if out.len() >= MAX_TAGS_PER_OBJECT {
                        return Err(A::Error::custom("too many tags on object"));
                    }
                    if out.insert(k.0, v).is_some() {
                        return Err(A::Error::custom("duplicate tag key on object"));
                    }
                }
                if out.is_empty() {
                    return Err(A::Error::custom("empty tag map for object"));
                }
                Ok(BoundedObjectTags(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct BoundedTagsMap(BTreeMap<ObjectId, BTreeMap<String, TagValue>>);

impl<'de> Deserialize<'de> for BoundedTagsMap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = BoundedTagsMap;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bounded gameplay tags map")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let mut out = BTreeMap::new();
                while let Some((id, tags)) = map.next_entry::<ObjectId, BoundedObjectTags>()? {
                    if out.len() >= MAX_TAGGED_OBJECTS {
                        return Err(A::Error::custom("too many gameplay-tagged objects"));
                    }
                    if out.insert(id, tags.0).is_some() {
                        return Err(A::Error::custom("duplicate gameplay-tagged object"));
                    }
                }
                Ok(BoundedTagsMap(out))
            }
        }
        deserializer.deserialize_map(V)
    }
}

struct BoundedDefeatedLocked(BTreeSet<HouseId>);

impl<'de> Deserialize<'de> for BoundedDefeatedLocked {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = BoundedDefeatedLocked;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bounded defeated-locked house set")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let mut out = BTreeSet::new();
                while let Some(h) = seq.next_element::<HouseId>()? {
                    if out.len() >= MAX_EXT_HOUSES {
                        return Err(A::Error::custom("too many defeated-locked houses"));
                    }
                    if !out.insert(h) {
                        return Err(A::Error::custom("duplicate defeated-locked house"));
                    }
                }
                Ok(BoundedDefeatedLocked(out))
            }
        }
        deserializer.deserialize_seq(V)
    }
}

impl<'de> Deserialize<'de> for GameplayExt {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = GameplayExt;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("GameplayExt")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                use serde::de::Error;
                let override_victory: bool = seq
                    .next_element()?
                    .ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let object_cap: bool = seq
                    .next_element()?
                    .ok_or_else(|| A::Error::invalid_length(1, &self))?;
                let power_offsets: BoundedPowerOffsets = seq.next_element()?.ok_or_else(|| {
                    // nocite: design: 3rd field index (2) of GameplayExt struct
                    A::Error::invalid_length(2, &self)
                })?;
                let tags: BoundedTagsMap = seq.next_element()?.ok_or_else(|| {
                    // nocite: design: 4th field index (3) of GameplayExt struct
                    A::Error::invalid_length(3, &self)
                })?;
                let defeated_locked: BoundedDefeatedLocked =
                    seq.next_element()?.ok_or_else(|| {
                        // nocite: design: 5th field index (4) of GameplayExt struct
                        A::Error::invalid_length(4, &self)
                    })?;
                Ok(GameplayExt {
                    override_victory,
                    object_cap,
                    power_offsets: power_offsets.0,
                    tags: tags.0,
                    defeated_locked: defeated_locked.0,
                })
            }
        }
        deserializer.deserialize_struct(
            "GameplayExt",
            &[
                "override_victory",
                "object_cap",
                "power_offsets",
                "tags",
                "defeated_locked",
            ],
            V,
        )
    }
}

impl GameplayExt {
    /// Whether no extension state is active.
    pub fn is_empty(&self) -> bool {
        !self.override_victory
            && !self.object_cap
            && self.power_offsets.is_empty()
            && self.tags.is_empty()
            && self.defeated_locked.is_empty()
    }
}

/// Validates decoded `World::gameplay_ext` invariants on save/snapshot load.
pub(crate) fn validate_ext(w: &World) -> Result<(), String> {
    let Some(ext) = w.gameplay_ext.as_deref() else {
        return Ok(());
    };
    if ext.is_empty() {
        return Err("empty gameplay extension state".into());
    }
    if !ext.object_cap
        && (!ext.power_offsets.is_empty()
            || !ext.tags.is_empty()
            || !ext.defeated_locked.is_empty())
    {
        return Err("gameplay extension state requires object_cap to be enabled".into());
    }
    for (&h, &(off_o, off_d)) in &ext.power_offsets {
        let Some(house) = w.houses.get(usize::from(h.0)) else {
            return Err("gameplay power offset references missing house".into());
        };
        if house.removed {
            return Err("gameplay power offset references removed house".into());
        }
        if (off_o, off_d) == (0, 0)
            || !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&off_o)
            || !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&off_d)
        {
            return Err("invalid gameplay power offset".into());
        }
    }
    if ext.tags.len() > MAX_TAGGED_OBJECTS {
        return Err("too many gameplay-tagged objects".into());
    }
    for (&id, map) in &ext.tags {
        if map.is_empty() || map.len() > MAX_TAGS_PER_OBJECT {
            return Err("invalid gameplay tag count on object".into());
        }
        let Some(o) = w.obj(id) else {
            return Err("gameplay tag references missing object".into());
        };
        if !(o.kind.is_mobile() || o.kind == Kind::Building) {
            return Err("gameplay tag references non-entity object".into());
        }
        for (k, v) in map {
            if k.is_empty() || k.len() > MAX_TAG_KEY_BYTES {
                return Err("invalid gameplay tag key length".into());
            }
            if let TagValue::Text(s) = v
                && s.len() > MAX_TAG_VALUE_BYTES
            {
                return Err("invalid gameplay tag value length".into());
            }
        }
    }
    for &h in &ext.defeated_locked {
        let Some(house) = w.houses.get(usize::from(h.0)) else {
            return Err("defeated-locked house index out of bounds".into());
        };
        if house.removed || !crate::econ::victory::defeated(w, h) {
            return Err("defeated-locked entry references non-defeated or removed house".into());
        }
    }
    Ok(())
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

/// A script can inspect and edit live buildings currently on the map.
pub fn live_building(w: &World, id: ObjectId) -> Option<&Object> {
    let o = w.obj(id)?;
    (o.kind == Kind::Building && o.on_map && o.health > 0 && !o.combat.killed).then_some(o)
}

/// Whether the unit's locomotor consumes the per-object speed multiplier.
// spec: S-0207 F2, S-0208, S-0503 claim 4 and S-0504 claim 1.
pub fn speed_supported(o: &Object) -> bool {
    o.drive.is_some() || o.hover.is_some() || o.walk.is_some()
}

/// Whether a mobile unit type's locomotor supports the per-object speed multiplier.
pub fn type_speed_supported(w: &World, kind: Kind, type_index: u32) -> bool {
    w.rules().unit(kind, type_index).is_some_and(|u| {
        matches!(
            u.locomotor,
            Locomotor::Drive | Locomotor::Ship | Locomotor::Hover | Locomotor::Walk
        )
    })
}

/// Whether `(kind, type_index)` is a valid spawnable/transformable mobile unit
/// type (rejecting `Locomotor::Rocket`, non-`Fly` aircraft, and spawner-only
/// aircraft).
pub fn is_spawnable_mobile(w: &World, kind: Kind, type_index: u32) -> bool {
    w.rules().is_spawnable_mobile(kind, type_index)
}

/// Whether `type_index` is a valid spawnable/transformable building type
/// (rejecting walls, upgrades, and `to_tile` types).
pub fn is_spawnable_building(w: &World, type_index: u32) -> bool {
    let Some(b) = w.rules().buildings.get(type_index as usize) else {
        return false;
    };
    if b.strength <= 0 {
        return false;
    }
    let p = crate::econ::placement::place_type(w, type_index);
    !p.wall && p.upgrade_of.is_none() && !p.to_tile
}

/// Resolve a mobile unit type ID across vehicles, infantry, and aircraft.
pub fn resolve_mobile_type(w: &World, name: &str) -> Option<(Kind, u32)> {
    let r = w.rules();
    for kind in [Kind::Vehicle, Kind::Infantry, Kind::Aircraft] {
        if let Some(idx) = crate::objects::type_index(r, kind, name.as_bytes())
            && is_spawnable_mobile(w, kind, idx)
        {
            return Some((kind, idx));
        }
    }
    None
}

/// Resolve a building type ID.
pub fn resolve_building_type(w: &World, name: &str) -> Option<u32> {
    let idx = crate::objects::type_index(w.rules(), Kind::Building, name.as_bytes())?;
    is_spawnable_building(w, idx).then_some(idx)
}

/// Resolve a superweapon type index by rules name (exact or ASCII
/// case-insensitive) or canonical kind keyword.
pub fn resolve_superweapon(w: &World, name_or_kind: &str) -> Option<u32> {
    let types = &w.rules().superweapons.types;
    if let Some(i) = types
        .iter()
        .position(|t| t.kind.is_some() && t.name == name_or_kind)
    {
        return Some(i as u32);
    }
    if let Some(i) = types
        .iter()
        .position(|t| t.kind.is_some() && t.name.eq_ignore_ascii_case(name_or_kind))
    {
        return Some(i as u32);
    }
    let want = match name_or_kind.to_ascii_lowercase().as_str() {
        "nuke" | "missile" => SwKind::Missile,
        "iron_curtain" => SwKind::IronCurtain,
        "lightning_storm" | "storm" => SwKind::Storm,
        "chrono" | "chrono_warp" => SwKind::ChronoWarp,
        "paradrop" => SwKind::Paradrop,
        "amer_paradrop" => SwKind::AmerParadrop,
        "spy_plane" => SwKind::SpyPlane,
        "force_shield" => SwKind::ForceShield,
        "psychic_reveal" => SwKind::PsychicReveal,
        "genetic_mutator" | "genetic" => SwKind::Genetic,
        "psychic_dominator" | "dominator" => SwKind::Dominator,
        _ => return None,
    };
    types
        .iter()
        .position(|t| t.kind == Some(want))
        .map(|i| i as u32)
}

/// Canonical lowercase kind string for a superweapon kind.
pub fn superweapon_kind_name(kind: Option<SwKind>) -> &'static str {
    match kind {
        Some(SwKind::Missile) => "nuke",
        Some(SwKind::IronCurtain) => "iron_curtain",
        Some(SwKind::Storm) => "lightning_storm",
        Some(SwKind::Chrono) => "chrono",
        Some(SwKind::ChronoWarp) => "chrono_warp",
        Some(SwKind::Paradrop) => "paradrop",
        Some(SwKind::AmerParadrop) => "amer_paradrop",
        Some(SwKind::SpyPlane) => "spy_plane",
        Some(SwKind::ForceShield) => "force_shield",
        Some(SwKind::PsychicReveal) => "psychic_reveal",
        Some(SwKind::Genetic) => "genetic_mutator",
        Some(SwKind::Dominator) => "psychic_dominator",
        None => "other",
    }
}

/// Whether `h` is a valid non-removed house.
pub fn valid_house(w: &World, h: HouseId) -> bool {
    w.houses
        .get(usize::from(h.0))
        .is_some_and(|house| !house.removed)
}

/// Whether `h` is a valid non-removed, non-observer player house.
pub fn valid_player_house(w: &World, h: HouseId) -> bool {
    w.houses.get(usize::from(h.0)).is_some_and(|house| {
        house.role == HouseRole::Player && !house.removed && !house.econ.setup.observer
    })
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

/// Nonlethal, per-instance mobile-unit operations (v1 API).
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

/// Reference to either an already-live object or an entity created earlier in
/// the same gameplay batch (via `spawn_*` or `transform`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetRef {
    /// Existing live object ID.
    Live(ObjectId),
    /// Sequence ID of a pending spawn/transform token in the current batch.
    Pending(u16),
}

/// Unit order issued by a gameplay script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptOrder {
    /// Move to cell.
    Move(CellXY),
    /// Attack-move to cell.
    AttackMove(CellXY),
    /// Attack a live unit or building.
    AttackObject(TargetRef),
    /// Force-fire on a cell.
    AttackCell(CellXY),
    /// Stop current activity.
    Stop,
    /// Deploy unit.
    Deploy,
    /// Guard current position.
    Guard,
    /// Scatter to an adjacent cell.
    Scatter,
}

/// Batch-local mapping from pending spawn/transform token sequence IDs to
/// concrete `ObjectId`s created during apply.
#[derive(Default)]
pub struct ApplyCtx {
    created: BTreeMap<u16, ObjectId>,
}

impl ApplyCtx {
    /// Resolve a `TargetRef` to an `ObjectId` if it exists.
    pub fn resolve(&self, target: TargetRef) -> Option<ObjectId> {
        match target {
            TargetRef::Live(id) => Some(id),
            TargetRef::Pending(seq) => self.created.get(&seq).copied(),
        }
    }
}

/// Validated gameplay action applied deterministically between ticks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// V1 mobile-unit property change.
    UnitChange {
        /// Target unit.
        target: TargetRef,
        /// Operation.
        change: Change,
    },
    /// Set a building's hit points (`1..=max_health`).
    BuildingHealth {
        /// Target building.
        target: TargetRef,
        /// New hit points.
        hp: i32,
    },
    /// Repair a building (`amount > 0`).
    BuildingRepair {
        /// Target building.
        target: TargetRef,
        /// Hit points to add.
        amount: i32,
    },
    /// Spawn a mobile unit on `cell`, binding `seq` on success.
    SpawnUnit {
        /// Pending token sequence ID.
        seq: u16,
        /// Mobile unit kind.
        kind: Kind,
        /// Type index.
        type_index: u32,
        /// Owning house.
        owner: HouseId,
        /// Target cell.
        cell: CellXY,
        /// Facing byte (`0..=255`).
        facing: u8,
    },
    /// Spawn a building at top-left `cell`, binding `seq` on success.
    SpawnBuilding {
        /// Pending token sequence ID.
        seq: u16,
        /// Building type index.
        type_index: u32,
        /// Owning house.
        owner: HouseId,
        /// Top-left cell.
        cell: CellXY,
        /// Whether to skip construction buildup.
        instant: bool,
    },
    /// Remove a live unit or building cleanly from the world.
    Despawn {
        /// Target entity.
        target: TargetRef,
        /// True when targeting a building; false for a mobile unit.
        building: bool,
    },
    /// Transform a live unit into another mobile unit type, binding `seq`.
    TransformUnit {
        /// Pending token sequence ID for the replacement unit.
        seq: u16,
        /// Source unit.
        target: TargetRef,
        /// Replacement kind.
        new_kind: Kind,
        /// Replacement type index.
        new_type: u32,
    },
    /// Transform a live building into another building type, binding `seq`.
    TransformBuilding {
        /// Pending token sequence ID for the replacement building.
        seq: u16,
        /// Source building.
        target: TargetRef,
        /// Replacement building type index.
        new_type: u32,
    },
    /// Transfer unit ownership.
    SetUnitOwner {
        /// Target unit.
        target: TargetRef,
        /// New owning house.
        owner: HouseId,
    },
    /// Transfer building ownership.
    SetBuildingOwner {
        /// Target building.
        target: TargetRef,
        /// New owning house.
        owner: HouseId,
    },
    /// Issue a direct scripted order to a live unit.
    UnitOrder {
        /// Target unit.
        target: TargetRef,
        /// Order to execute.
        order: ScriptOrder,
    },
    /// Add or set house credits.
    Credits {
        /// Target house.
        house: HouseId,
        /// Amount or signed delta.
        amount: i32,
        /// True for `set_credits`, false for `add_credits`.
        set: bool,
    },
    /// Set or add per-house power output/drain offsets.
    PowerOffset {
        /// Target house.
        house: HouseId,
        /// Output offset or delta.
        output: i32,
        /// Drain offset or delta.
        drain: i32,
        /// True for `set_power_offset`, false for `add_power_offset`.
        set: bool,
    },
    /// Form or break alliance between two houses.
    SetAlly {
        /// First house.
        a: HouseId,
        /// Second house.
        b: HouseId,
        /// True to ally, false to break alliance.
        allied: bool,
        /// True to apply in both directions.
        mutual: bool,
    },
    /// Trigger a weapon detonation at a cell.
    TriggerWeaponCell {
        /// Weapon ID.
        weapon: WeaponId,
        /// Target cell.
        cell: CellXY,
        /// Optional owning house for damage/anger credit.
        owner: Option<HouseId>,
    },
    /// Trigger a weapon detonation on a live unit or building.
    TriggerWeaponTarget {
        /// Weapon ID.
        weapon: WeaponId,
        /// Target object.
        target: TargetRef,
        /// Optional owning house.
        owner: Option<HouseId>,
    },
    /// Trigger a superweapon effect.
    TriggerSuperweapon {
        /// Superweapon type index.
        sw: u32,
        /// Launching house.
        house: HouseId,
        /// Target cell.
        cell: CellXY,
        /// Source cell (required for Chrono/ChronoWarp).
        source: Option<CellXY>,
    },
    /// Trigger a paradrop reinforcement flight.
    TriggerParadrop {
        /// Owning house.
        house: HouseId,
        /// Target cell.
        cell: CellXY,
        /// True for American paradrop payload.
        american: bool,
    },
    /// Reveal an area for a house.
    RevealArea {
        /// Target house.
        house: HouseId,
        /// Center cell.
        cell: CellXY,
        /// Radius (`1..=10`).
        radius: i32,
    },
    /// Reveal the entire map for a house.
    RevealMap {
        /// Target house.
        house: HouseId,
    },
    /// Re-shroud an area for a single house.
    ShroudArea {
        /// Target house.
        house: HouseId,
        /// Center cell.
        cell: CellXY,
        /// Radius (`1..=10`).
        radius: i32,
    },
    /// Re-shroud the entire map for a house.
    ShroudMap {
        /// Target house.
        house: HouseId,
    },
    /// Set or clear ore/gems at a cell.
    SetOre {
        /// Target cell.
        cell: CellXY,
        /// `0` clears; `1..=12` sets bales/stage.
        stage: u8,
        /// Tiberium index (ignored when `stage == 0`).
        tiberium: usize,
    },
    /// Clear a non-bridge overlay at a cell.
    ClearOverlay {
        /// Target cell.
        cell: CellXY,
    },
    /// Place a terrain object at a cell.
    SetTerrain {
        /// Target cell.
        cell: CellXY,
        /// Terrain type index.
        type_index: u32,
    },
    /// Remove terrain objects at a cell.
    ClearTerrain {
        /// Target cell.
        cell: CellXY,
    },
    /// Defeat a player house.
    DefeatHouse {
        /// Target player house.
        house: HouseId,
        /// Whether to destroy the house's units and buildings.
        destroy_units: bool,
    },
    /// Declare custom winner(s) or a draw (`winners.is_empty()`).
    DeclareOutcome {
        /// Winning player houses (empty means draw).
        winners: Vec<HouseId>,
    },
    /// Set or delete (`value: None`) a single tag on a live unit or building.
    SetTag {
        /// Target entity.
        target: TargetRef,
        /// True when targeting a building; false for a unit.
        building: bool,
        /// Tag key.
        key: String,
        /// Scalar value, or `None` to delete `key`.
        value: Option<TagValue>,
    },
    /// Clear all tags on a live unit or building.
    ClearTags {
        /// Target entity.
        target: TargetRef,
        /// True when targeting a building; false for a unit.
        building: bool,
    },
}

impl Action {
    /// Apply a validated gameplay action deterministically to `w`.
    pub fn apply(self, w: &mut World, ctx: &mut ApplyCtx) {
        let prev_cap = w.gameplay_object_cap;
        w.gameplay_object_cap = Some(0);
        self.apply_inner(w, ctx);
        w.gameplay_object_cap = prev_cap;
    }

    fn apply_inner(self, w: &mut World, ctx: &mut ApplyCtx) {
        match self {
            Self::UnitChange { target, change } => {
                if let Some(id) = ctx.resolve(target) {
                    change.apply(w, id);
                }
            }
            Self::BuildingHealth { target, hp } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if live_building(w, id).is_none() {
                    return;
                }
                let strength = crate::combat::damage::strength(w, id);
                if !(1..=strength).contains(&hp) {
                    return;
                }
                let (before, owner) = w.obj(id).map_or((0, None), |o| (o.health, o.owner));
                if let Some(o) = w.obj_mut(id) {
                    o.health = hp;
                    o.econ.building.noticed_health = hp;
                }
                if hp > before {
                    crate::combat::heal::smoke_heal_mark(w, id, hp, strength);
                }
                if hp != before
                    && let Some(h) = owner
                {
                    crate::econ::power::recalc(w, h);
                }
            }
            Self::BuildingRepair { target, amount } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if live_building(w, id).is_none() || amount <= 0 {
                    return;
                }
                let strength = crate::combat::damage::strength(w, id);
                let (before, owner) = w.obj(id).map_or((0, None), |o| (o.health, o.owner));
                if strength < before {
                    return;
                }
                let after = before.saturating_add(amount).min(strength);
                if let Some(o) = w.obj_mut(id) {
                    o.health = after;
                    o.econ.building.noticed_health = after;
                }
                if after > before {
                    crate::combat::heal::smoke_heal_mark(w, id, after, strength);
                    if let Some(h) = owner {
                        crate::econ::power::recalc(w, h);
                    }
                }
            }
            Self::SpawnUnit {
                seq,
                kind,
                type_index,
                owner,
                cell,
                facing,
            } => {
                if let Some(id) = spawn_unit_in_world(w, kind, type_index, owner, cell, facing) {
                    ctx.created.insert(seq, id);
                }
            }
            Self::SpawnBuilding {
                seq,
                type_index,
                owner,
                cell,
                instant,
            } => {
                if let Some(id) = spawn_building_in_world(w, type_index, owner, cell, instant) {
                    ctx.created.insert(seq, id);
                }
            }
            Self::Despawn { target, building } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                let joiner = if building {
                    live_building(w, id).and_then(|o| {
                        crate::walls::joiner(w, o.type_index)
                            .map(|j| (j, o.pos.cell(), o.foundation))
                    })
                } else {
                    None
                };
                let ok = if building {
                    live_building(w, id).is_some()
                } else {
                    live_unit(w, id).is_some()
                };
                if ok {
                    remove_scripted_object(w, id);
                    if let Some((j, cell, foundation)) = joiner {
                        crate::walls::joiner_changed(w, j, cell, foundation);
                    }
                }
            }
            Self::TransformUnit {
                seq,
                target,
                new_kind,
                new_type,
            } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if let Some(new_id) = transform_unit_in_world(w, id, new_kind, new_type) {
                    ctx.created.insert(seq, new_id);
                }
            }
            Self::TransformBuilding {
                seq,
                target,
                new_type,
            } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if let Some(new_id) = transform_building_in_world(w, id, new_type) {
                    ctx.created.insert(seq, new_id);
                }
            }
            Self::SetUnitOwner { target, owner } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if live_unit(w, id).is_none() || !valid_house(w, owner) {
                    return;
                }
                set_unit_owner_in_world(w, id, owner);
            }
            Self::SetBuildingOwner { target, owner } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if live_building(w, id).is_none() || !valid_house(w, owner) {
                    return;
                }
                if w.obj(id).and_then(|o| o.owner) == Some(owner) {
                    crate::mind::detach_victim_silently(w, id);
                    return;
                }
                // End the old house's route before the order reset can issue a point.
                crate::routes::end(w, id);
                crate::mind::trigger_owner_change(w, id);
                crate::mind::detach_victim_silently(w, id);
                crate::structures::ownership::change(
                    w,
                    id,
                    Some(owner),
                    crate::structures::ownership::Cause::Trigger,
                );
            }
            Self::UnitOrder { target, order } => {
                let Some(actor) = ctx.resolve(target) else {
                    return;
                };
                let Some(owner) = live_unit(w, actor).and_then(|o| o.owner) else {
                    return;
                };
                let sim_order = match order {
                    ScriptOrder::Move(cell) => Order::Behaviour {
                        actor,
                        behaviour: Behaviour::Move,
                        attack_move: false,
                        target: None,
                        dest: Some(Target::Cell(cell)),
                    },
                    ScriptOrder::AttackMove(cell) => Order::Behaviour {
                        actor,
                        behaviour: Behaviour::Move,
                        attack_move: true,
                        target: None,
                        dest: Some(Target::Cell(cell)),
                    },
                    ScriptOrder::AttackObject(tg) => {
                        let Some(tid) = ctx.resolve(tg) else {
                            return;
                        };
                        if live_unit(w, tid).is_none() && live_building(w, tid).is_none() {
                            return;
                        }
                        Order::Behaviour {
                            actor,
                            behaviour: Behaviour::Attack,
                            attack_move: false,
                            target: Some(Target::Object(tid)),
                            dest: None,
                        }
                    }
                    ScriptOrder::AttackCell(cell) => Order::Behaviour {
                        actor,
                        behaviour: Behaviour::Attack,
                        attack_move: false,
                        target: Some(Target::Cell(cell)),
                        dest: None,
                    },
                    ScriptOrder::Stop => Order::Stop { actor },
                    ScriptOrder::Deploy => Order::Deploy { actor },
                    ScriptOrder::Guard => Order::Behaviour {
                        actor,
                        behaviour: Behaviour::Guard,
                        attack_move: false,
                        target: None,
                        dest: None,
                    },
                    ScriptOrder::Scatter => Order::Scatter { actor },
                };
                crate::orders::apply_scripted(w, owner, sim_order);
            }
            Self::Credits { house, amount, set } => {
                if !valid_house(w, house) {
                    return;
                }
                let h = &mut w.houses[usize::from(house.0)];
                h.credits = if set {
                    amount.clamp(0, MAX_CREDITS)
                } else {
                    h.credits.saturating_add(amount).clamp(0, MAX_CREDITS)
                };
            }
            Self::PowerOffset {
                house,
                output,
                drain,
                set,
            } => {
                if !valid_house(w, house) {
                    return;
                }
                let (cur_o, cur_d) = w
                    .gameplay_ext
                    .as_ref()
                    .and_then(|g| g.power_offsets.get(&house).copied())
                    .unwrap_or((0, 0));
                let next_o = if set {
                    output
                } else {
                    cur_o.saturating_add(output)
                }
                .clamp(-POWER_OFFSET_LIMIT, POWER_OFFSET_LIMIT);
                let next_d = if set {
                    drain
                } else {
                    cur_d.saturating_add(drain)
                }
                .clamp(-POWER_OFFSET_LIMIT, POWER_OFFSET_LIMIT);
                if (next_o, next_d) == (0, 0) {
                    if let Some(ext) = w.gameplay_ext.as_deref_mut() {
                        ext.power_offsets.remove(&house);
                    }
                    w.prune_gameplay_ext();
                } else {
                    w.gameplay_ext_mut()
                        .power_offsets
                        .insert(house, (next_o, next_d));
                }
                crate::econ::power::recalc(w, house);
            }
            Self::SetAlly {
                a,
                b,
                allied,
                mutual,
            } => {
                crate::econ::victory::set_ally_scripted(w, a, b, allied, mutual);
            }
            Self::TriggerWeaponCell {
                weapon,
                cell,
                owner,
            } => {
                if w.cells.cell(cell).is_none() {
                    return;
                }
                // spec: S-0204 claim 3 (cell centre)
                let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
                let point = Pos::new(cx, cy, w.surface_at(cx, cy));
                trigger_weapon_inner(w, weapon, point, None, owner);
            }
            Self::TriggerWeaponTarget {
                weapon,
                target,
                owner,
            } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if live_unit(w, id).is_none() && live_building(w, id).is_none() {
                    return;
                }
                let Some(point) = w.obj(id).map(|o| o.pos) else {
                    return;
                };
                trigger_weapon_inner(
                    w,
                    weapon,
                    point,
                    Some(crate::world::Target::Object(id)),
                    owner,
                );
            }
            Self::TriggerSuperweapon {
                sw,
                house,
                cell,
                source,
            } => {
                if !valid_house(w, house) {
                    return;
                }
                let kind = w
                    .rules()
                    .superweapons
                    .types
                    .get(sw as usize)
                    .and_then(|t| t.kind);
                // Refuse before publishing launch events. The shared plane
                // dispatch charges both normal and scripted launches once.
                use crate::superweapons::planes;
                let can_launch = match kind {
                    Some(SwKind::Paradrop | SwKind::AmerParadrop) => {
                        let american = kind == Some(SwKind::AmerParadrop);
                        planes::paradrop_altitude_safe(w)
                            && planes::paradrop_creation_cost(w, house, american).is_some()
                    }
                    Some(SwKind::SpyPlane) => {
                        planes::spy_plane_altitude_safe(w)
                            && planes::spy_plane_creation_cost(w).is_some()
                    }
                    // nocite: design: one-time nuclear launch allocates warning marker + falling missile (2 IDs)
                    Some(SwKind::Missile) => {
                        w.has_id_headroom(2, 0)
                            && crate::superweapons::nuke::one_time_altitude_safe(w, cell)
                            && w.projectiles.len()
                                < crate::combat::projectile::MAX_SCRIPTED_PROJECTILES
                    }
                    Some(
                        SwKind::Dominator | SwKind::Genetic | SwKind::Chrono | SwKind::ChronoWarp,
                    ) => w.has_id_headroom(1, 0),
                    _ => true,
                };
                if !can_launch {
                    return;
                }
                crate::superweapons::launch::trigger_scripted(w, house, sw, cell, source);
            }
            Self::TriggerParadrop {
                house,
                cell,
                american,
            } => {
                if !valid_house(w, house)
                    || !w.cells.usable(cell)
                    || !crate::superweapons::planes::paradrop_altitude_safe(w)
                {
                    return;
                }
                crate::superweapons::planes::paradrop(w, house, cell, american);
            }
            Self::RevealArea {
                house,
                cell,
                radius,
            } => {
                if !valid_house(w, house) || w.cells.cell(cell).is_none() {
                    return;
                }
                // spec: S-0204 claim 3 (cell centre)
                let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
                let p = Pos::new(cx, cy, w.surface_at(cx, cy));
                crate::econ::shroud::area_reveal(w, house, p, radius);
            }
            Self::RevealMap { house } => {
                if valid_house(w, house) {
                    crate::econ::shroud::crate_reveal(w, house);
                }
            }
            Self::ShroudArea {
                house,
                cell,
                radius,
            } => {
                if valid_house(w, house) && w.cells.cell(cell).is_some() {
                    crate::econ::shroud::area_shroud(w, house, cell, radius);
                }
            }
            Self::ShroudMap { house } => {
                if valid_house(w, house) {
                    crate::econ::shroud::crate_darkness(w, house);
                }
            }
            Self::SetOre {
                cell,
                stage,
                tiberium,
            } => {
                set_ore_in_world(w, cell, stage, tiberium);
            }
            Self::ClearOverlay { cell } => {
                clear_overlay_in_world(w, cell);
            }
            Self::SetTerrain { cell, type_index } => {
                set_terrain_in_world(w, cell, type_index);
            }
            Self::ClearTerrain { cell } => {
                clear_terrain_in_world(w, cell);
            }
            Self::DefeatHouse {
                house,
                destroy_units,
            } => {
                crate::econ::victory::defeat_scripted(w, house, destroy_units);
            }
            Self::DeclareOutcome { winners } => {
                crate::econ::victory::declare_outcome(w, &winners);
            }
            Self::SetTag {
                target,
                building,
                key,
                value,
            } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                if key.is_empty() || key.len() > MAX_TAG_KEY_BYTES {
                    return;
                }
                match value {
                    Some(v) => {
                        let alive = if building {
                            live_building(w, id).is_some()
                        } else {
                            live_unit(w, id).is_some()
                        };
                        if !alive {
                            return;
                        }
                        if let TagValue::Text(ref s) = v
                            && s.len() > MAX_TAG_VALUE_BYTES
                        {
                            return;
                        }
                        let ext = w.gameplay_ext_mut();
                        let already_tagged = ext.tags.contains_key(&id);
                        if !already_tagged && ext.tags.len() >= MAX_TAGGED_OBJECTS {
                            w.prune_gameplay_ext();
                            return;
                        }
                        let obj_tags = ext.tags.entry(id).or_default();
                        if !obj_tags.contains_key(&key) && obj_tags.len() >= MAX_TAGS_PER_OBJECT {
                            if obj_tags.is_empty() {
                                ext.tags.remove(&id);
                            }
                            w.prune_gameplay_ext();
                            return;
                        }
                        obj_tags.insert(key, v);
                    }
                    None => {
                        // Unconditionally remove `key` for `id` even if an earlier
                        // action in this batch put `id` into delayed-kill/sinking/crashing,
                        // keeping capacity aligned with decode-time `TagSim`.
                        if let Some(ext) = w.gameplay_ext.as_deref_mut()
                            && let Some(obj_tags) = ext.tags.get_mut(&id)
                        {
                            obj_tags.remove(&key);
                            if obj_tags.is_empty() {
                                ext.tags.remove(&id);
                            }
                            w.prune_gameplay_ext();
                        }
                    }
                }
            }
            Self::ClearTags { target, .. } => {
                let Some(id) = ctx.resolve(target) else {
                    return;
                };
                // Unconditionally free `id`'s tags even if an earlier action in this
                // batch made `id` non-live (delayed-kill, sinking, crashing).
                w.prune_gameplay_tags(id);
            }
        }
    }
}

/// Whether `weapon` is supported by scripted `game.trigger_weapon` (`has_target = false`)
/// or `game.trigger_weapon_on` (`has_target = true`).
///
/// Ordinary damaging warheads are supported on both calls. Firer-dependent
/// special warheads (mind control, Ivan bomb, electric assault, parasite,
/// temporal, locomotor seize, airstrike, direct rocker, disguise, missile
/// maker) are rejected because scripted triggers have no firer object.
/// `bomb_disarm` is supported on `trigger_weapon_on` (`has_target = true`) and
/// disarms the target's planted bomb without dealing ordinary area damage.
pub fn trigger_weapon_supported(w: &World, weapon: WeaponId, has_target: bool) -> bool {
    w.rules().trigger_weapon_supported(weapon, has_target)
}

fn trigger_weapon_inner(
    w: &mut World,
    weapon: WeaponId,
    point: Pos,
    target: Option<crate::world::Target>,
    owner: Option<HouseId>,
) {
    if let Some(sp) = crate::combat::projectile::special_of(w, weapon, target) {
        if sp == crate::combat::projectile::Special::Disarm {
            crate::bomb::disarm(w, target);
        }
        return;
    }
    let wr = w.rules().combat.weapon(weapon);
    let damage = wr.damage;
    let warhead = wr.warhead;
    detonate(
        w,
        Detonation {
            point,
            damage,
            warhead,
            source: None,
            house: owner.filter(|&h| valid_house(w, h)),
            resources: true,
        },
    );
}

/// Set a house's credits to an exact validated amount in `0..=MAX_CREDITS`
/// during deterministic mission opening (`#631`).
// nocite: design #631 exact per-player mission opening credits
pub(crate) fn set_house_credits(w: &mut World, h: HouseId, credits: i32) -> Result<(), String> {
    if !(0..=MAX_CREDITS).contains(&credits) {
        return Err(format!("credits {credits} out of range 0..={MAX_CREDITS}"));
    }
    let Some(house) = w.houses.get_mut(usize::from(h.0)) else {
        return Err(format!("house {} does not exist", h.0));
    };
    house.credits = credits;
    Ok(())
}

pub(crate) fn spawn_unit_in_world(
    w: &mut World,
    kind: Kind,
    type_index: u32,
    owner: HouseId,
    cell: CellXY,
    facing: u8,
) -> Option<ObjectId> {
    if !is_spawnable_mobile(w, kind, type_index) || !valid_house(w, owner) || !w.cells.usable(cell)
    {
        return None;
    }
    if kind == Kind::Aircraft {
        // spec: S-0204 claim 3 (cell centre)
        let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
        crate::air::checked_airborne_altitude(w, type_index, cx, cy, None)?;
    }
    if !w.gameplay_can_create(kind, type_index) {
        return None;
    }
    create_reserved_unit(w, kind, type_index, owner, cell, facing, None)
}

/// Both spawn and transform have already checked altitude and reserved the
/// full set. A blocked ground placement still consumes it (S-0611 claim 14).
fn create_reserved_unit(
    w: &mut World,
    kind: Kind,
    type_index: u32,
    owner: HouseId,
    cell: CellXY,
    facing: u8,
    airborne_z: Option<i32>,
) -> Option<ObjectId> {
    let id = crate::objects::create(w, kind, type_index, Some(owner));
    if kind == Kind::Aircraft {
        // spec: S-0204 claim 3 (cell centre)
        let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
        let z = w.surface_at(cx, cy);
        let f = facing_from_value(i32::from(facing));
        crate::objects::place(w, id, Pos::new(cx, cy, z), f);
        crate::air::make_airborne(w, id, airborne_z);
        return Some(id);
    }
    if crate::objects::place_in_play(w, id, cell, facing) {
        Some(id)
    } else {
        crate::objects::discard_unplaced(w, id);
        None
    }
}

pub(crate) fn spawn_building_in_world(
    w: &mut World,
    type_index: u32,
    owner: HouseId,
    cell: CellXY,
    instant: bool,
) -> Option<ObjectId> {
    if !is_spawnable_building(w, type_index)
        || !valid_house(w, owner)
        || !crate::econ::placement::foundation_fits_usable(w, type_index, cell)
    {
        return None;
    }
    let test = Test {
        house: owner,
        walls: WallRule::Owner(owner),
        anywhere: false,
        ignore: None,
    };
    if !crate::econ::placement::cell_test(w, type_index, cell, &test) {
        return None;
    }
    // spec: S-0402 claim 18 (FreeUnit at construction handover; put_instant skips it)
    if instant {
        let cost = crate::objects::creation_set_size(w, Kind::Building, type_index);
        if !w.has_id_headroom(cost, 0)
            || w.objects.len().saturating_add(cost) > MAX_WORLD_OBJECTS
            || !w.reserve_scripted_creation(cost)
        {
            return None;
        }
    } else if !w.gameplay_can_create(Kind::Building, type_index) {
        return None;
    }
    let id = crate::objects::create(w, Kind::Building, type_index, Some(owner));
    if instant {
        crate::econ::placement::put_instant(w, id, cell);
    } else {
        crate::econ::placement::put_on_map(w, id, cell, false);
    }
    Some(id)
}

fn unit_in_special_transform_state(w: &World, id: ObjectId, o: &Object) -> bool {
    o.layer != Layer::Ground
        || crate::transport::count(w, id) > 0
        || crate::parasite::carries_parasite(w, id)
        || crate::parasite::host_of(w, id).is_some()
        || o.contact.is_some()
        || o.fall.falling
        || o.lift.seized
        || o.lift.gripped.is_some()
        || o.structure.inside.is_some()
        || o.structure.absorbed_in.is_some()
        || o.structure.bunkered_in.is_some()
        || crate::superweapons::warp::is_member(w, id)
}

fn own_ground_claims(w: &World, id: ObjectId, o: &Object, cell: CellXY) -> (u8, u8, u8) {
    let mut marks = 0u8;
    let mut vehicles = 0u8;
    let mut others = 0u8;
    if o.kind == Kind::Infantry
        && let Some(rec) = w.cells.occ(cell, Layer::Ground)
    {
        for m in rec.marks {
            if matches!(
                m,
                Some(crate::cells::Mark {
                    by: crate::cells::Marker::Infantry(oid, _),
                    ..
                }) if oid == id
            ) {
                marks = marks.saturating_add(1);
            }
        }
    }
    if o.kind == Kind::Vehicle {
        // spec: S-0209 claim 1 and S-0502 claim 4 (removal releases the
        // vehicle's claims, including its stationary mark without a drive)
        vehicles = crate::drive::held_claims(w, id)
            .into_iter()
            .filter(|&(c, l)| c == cell && l == Layer::Ground)
            .count() as u8;
        if let Some(m) = o.jump.as_ref().and_then(|j| j.reservation)
            && m.cell == cell
            && m.layer == Layer::Ground
            && m.position.is_none()
        {
            vehicles = vehicles.saturating_add(1);
        }
    }
    if o.kind == Kind::Aircraft && o.air.as_ref().is_some_and(|a| a.mark == Some(cell)) {
        others = others.saturating_add(1);
    }
    (marks, vehicles, others)
}

fn ground_transform_cell_clear(
    w: &World,
    old_id: ObjectId,
    old: &Object,
    cell: CellXY,
    new_kind: Kind,
    new_type: u32,
) -> bool {
    let Some(c) = w.cells.cell(cell) else {
        return false;
    };
    if !w.cells.usable(cell)
        || w.cells.is_bridge(cell)
        || w.cells.body(cell)
        || crate::walls::is_wall(w, c.overlay)
    {
        return false;
    }
    // Crate overlays block non-player (Neutral/Special) walkers (S-0209 WO1).
    if new_kind == Kind::Infantry
        && c.overlay != NO_OVERLAY
        && w.rules()
            .overlays
            .get(usize::from(c.overlay))
            .is_some_and(|ov| ov.crate_)
        && !old.owner.is_some_and(|h| {
            w.houses
                .get(usize::from(h.0))
                .is_some_and(|hh| hh.role == HouseRole::Player)
        })
    {
        return false;
    }
    // No other object listed in the ground layer (building, terrain, unit).
    if w.cells
        .list(cell, Layer::Ground)
        .iter()
        .any(|&x| x != old_id)
    {
        return false;
    }
    // Check terrain passability for the replacement unit's movement class & zone.
    let Some(u) = w.rules().unit(new_kind, new_type) else {
        return false;
    };
    if !crate::passability::suitable_surface(w, u, cell, Layer::Ground) {
        return false;
    }
    // Check ground occupancy record accounting for `old_id`'s own claims/marks
    // (catches incoming units claiming `cell` from adjacent cells and stale hostile house!).
    let Some(rec) = w.cells.occ(cell, Layer::Ground) else {
        return false;
    };
    if rec.buildings > 0 {
        return false;
    }
    if new_kind == Kind::Infantry
        && let Some(h) = rec.house
        && !w.allied(old.owner, Some(h))
    {
        return false;
    }
    let (own_marks, own_vehicles, own_others) = own_ground_claims(w, old_id, old, cell);
    let total_marks = rec.marks.iter().filter(|m| m.is_some()).count() as u8;
    let rem_marks = total_marks.saturating_sub(own_marks);
    let rem_vehicles = rec.vehicles.saturating_sub(own_vehicles);
    let rem_others = rec.others.saturating_sub(own_others);
    rem_marks == 0 && rem_vehicles == 0 && rem_others == 0
}

/// Scripted removal ends even a healthy aircraft's sortie. Save its launcher
/// before removal prunes the link, then start the normal regeneration timer.
fn remove_scripted_object(w: &mut World, id: ObjectId) {
    let launcher = crate::spawn::launcher_of(w, id);
    crate::objects::remove(w, id);
    if let Some(spawner) = launcher
        && w.obj(id).is_none()
    {
        crate::spawn::regenerate_slot(w, spawner, id);
    }
}

fn transform_unit_in_world(
    w: &mut World,
    old_id: ObjectId,
    new_kind: Kind,
    new_type: u32,
) -> Option<ObjectId> {
    if !is_spawnable_mobile(w, new_kind, new_type) {
        return None;
    }
    let cost = crate::objects::creation_set_size(w, new_kind, new_type);
    if !w.has_id_headroom(cost, 0)
        || w.objects.len().saturating_sub(1).saturating_add(cost) > MAX_WORLD_OBJECTS
    {
        return None;
    }
    let old = live_unit(w, old_id)?.clone();
    let owner = old.owner.filter(|&h| valid_house(w, h))?;
    let cell = old.pos.cell();
    if !w.cells.usable(cell) || unit_in_special_transform_state(w, old_id, &old) {
        return None;
    }
    if new_kind != Kind::Aircraft
        && !ground_transform_cell_clear(w, old_id, &old, cell, new_kind, new_type)
    {
        return None;
    }
    let old_max = crate::combat::damage::strength(w, old_id).max(1);
    let new_max = w.rules().unit(new_kind, new_type)?.strength.max(1);
    let scaled_hp = ((i64::from(old.health) * i64::from(new_max)) / i64::from(old_max))
        .clamp(1, i64::from(new_max)) as i32;
    // spec: S-0009 claim 39 (facing byte is high 8 bits of 16-bit facing)
    let facing_u8 = (old.body.value(w.tick) >> 8) as u8;
    let airborne_z = if new_kind == Kind::Aircraft && old.air.as_ref().is_some_and(|a| !a.ground) {
        Some(old.pos.z)
    } else {
        None
    };
    if new_kind == Kind::Aircraft {
        // spec: S-0204 claim 3 (cell centre)
        let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
        crate::air::checked_airborne_altitude(w, new_type, cx, cy, airborne_z)?;
    }
    if !w.reserve_scripted_creation(cost) {
        return None;
    }
    let saved_tags = w
        .gameplay_ext
        .as_ref()
        .and_then(|g| g.tags.get(&old_id).cloned());
    let prev_cap = w.gameplay_object_cap;
    w.gameplay_object_cap = Some(cost);
    remove_scripted_object(w, old_id);
    w.gameplay_object_cap = prev_cap;
    let new_id = create_reserved_unit(w, new_kind, new_type, owner, cell, facing_u8, airborne_z)?;
    let max_hp = crate::combat::damage::strength(w, new_id).max(1);
    if let Some(o) = w.obj_mut(new_id) {
        o.health = scaled_hp.min(max_hp);
    }
    if let Some(tags) = saved_tags
        && !tags.is_empty()
    {
        let ext = w.gameplay_ext_mut();
        if ext.tags.len() < MAX_TAGGED_OBJECTS {
            ext.tags.insert(new_id, tags);
        }
    }
    Some(new_id)
}

fn building_has_occupants(w: &World, id: ObjectId) -> bool {
    crate::structures::garrison::count(w, id) > 0
        || crate::structures::absorb::count(w, id) > 0
        || w.obj(id)
            .is_some_and(|o| o.structure.bunker_occupant.is_some())
        || crate::transport::count(w, id) > 0
}

fn transform_building_in_world(w: &mut World, old_id: ObjectId, new_type: u32) -> Option<ObjectId> {
    if !is_spawnable_building(w, new_type) {
        return None;
    }
    // spec: S-0402 claim 18 (instant replacement has no construction handover)
    let cost = crate::objects::creation_set_size(w, Kind::Building, new_type);
    if !w.has_id_headroom(cost, 0)
        || w.objects.len().saturating_sub(1).saturating_add(cost) > MAX_WORLD_OBJECTS
    {
        return None;
    }
    let old = live_building(w, old_id)?.clone();
    if old.econ.sale.is_some()
        || old.beh.seen() == Some(Behaviour::Selling)
        || building_has_occupants(w, old_id)
    {
        return None;
    }
    let owner = old.owner.filter(|&h| valid_house(w, h))?;
    let top_left = old.pos.cell();
    if !crate::econ::placement::foundation_fits_usable(w, new_type, top_left) {
        return None;
    }
    let test = Test {
        house: owner,
        walls: WallRule::Owner(owner),
        anywhere: false,
        ignore: Some(old_id),
    };
    if !crate::econ::placement::cell_test(w, new_type, top_left, &test) {
        return None;
    }
    let old_max = crate::combat::damage::strength(w, old_id).max(1);
    let new_max = w.rules().buildings.get(new_type as usize)?.strength.max(1);
    if !w.reserve_scripted_creation(cost) {
        return None;
    }
    let scaled_hp = ((i64::from(old.health) * i64::from(new_max)) / i64::from(old_max))
        .clamp(1, i64::from(new_max)) as i32;
    let saved_tags = w
        .gameplay_ext
        .as_ref()
        .and_then(|g| g.tags.get(&old_id).cloned());
    let old_joiner = crate::walls::joiner(w, old.type_index);
    let prev_cap = w.gameplay_object_cap;
    w.gameplay_object_cap = Some(cost);
    crate::objects::remove(w, old_id);
    w.gameplay_object_cap = prev_cap;
    if let Some(j) = old_joiner {
        crate::walls::joiner_changed(w, j, top_left, old.foundation);
    }
    let new_id = crate::objects::create(w, Kind::Building, new_type, Some(owner));
    crate::econ::placement::put_instant(w, new_id, top_left);
    let max_hp = crate::combat::damage::strength(w, new_id).max(1);
    let final_hp = scaled_hp.min(max_hp);
    if let Some(o) = w.obj_mut(new_id) {
        o.health = final_hp;
        o.econ.building.noticed_health = final_hp;
    }
    crate::econ::power::recalc(w, owner);
    if let Some(tags) = saved_tags
        && !tags.is_empty()
    {
        let ext = w.gameplay_ext_mut();
        if ext.tags.len() < MAX_TAGGED_OBJECTS {
            ext.tags.insert(new_id, tags);
        }
    }
    Some(new_id)
}

fn set_unit_owner_in_world(w: &mut World, id: ObjectId, new: HouseId) {
    let Some(o) = w.obj(id) else { return };
    let old = o.owner;
    if old == Some(new) {
        crate::mind::detach_victim_silently(w, id);
        return;
    }
    let spawner = o.spawn.is_some();
    if let Some(&launcher) = w.spawned.launcher.get(&id) {
        // A launched missile keeps its fixed aim or shared reorders
        // (S-0506 claims 12, 14 and 26). It cannot become an independent unit.
        if o.rocket.is_some() || crate::spawn::missile_type(w, id) {
            return;
        }
        // A transferred aircraft must no longer receive orders from, or
        // return to, the old carrier (S-0506 claims 8–9 and Slot table).
        w.spawned.launcher.remove(&id);
        crate::spawn::regenerate_slot(w, launcher, id);
    }
    // End the old house's route before the order reset can issue a point.
    crate::routes::end(w, id);
    crate::mind::trigger_owner_change(w, id);
    crate::mind::detach_victim_silently(w, id);
    if let Some(ob) = w.obj_mut(id) {
        ob.owner = Some(new);
    }
    crate::econ::events::owner_changed(w, id, old);
    crate::structures::ownership::reset_orders(w, id);
    if spawner {
        crate::spawn::owner_changed(w, id);
    }
    crate::temporal::control_changed(w, id);
    crate::transport::clear_passenger_targets(w, id);
}

fn is_bridge_cell_or_overlay(w: &World, cell: CellXY) -> bool {
    let Some(i) = w.cells.idx(cell) else {
        return true;
    };
    if w.cells.is_bridge(cell) || w.cells.body(cell) || w.cells.section_self[i] {
        return true;
    }
    w.cells
        .cell(cell)
        .is_some_and(|c| HIGH_BRIDGE_OVERLAYS.contains(&c.overlay))
}

fn set_ore_in_world(w: &mut World, cell: CellXY, stage: u8, tiberium: usize) {
    if !w.cells.usable(cell) {
        return;
    }
    if stage == 0 {
        crate::econ::resource::take_all(w, cell);
        return;
    }
    // nocite: design: ore stages 1..=12 map to 0..=11
    if stage > 12 {
        return;
    }
    let Some(tib) = w.rules().econ.resource.tiberiums.get(tiberium) else {
        return;
    };
    if tib.run.is_none() || is_bridge_cell_or_overlay(w, cell) {
        return;
    }
    let Some(c) = w.cells.cell(cell) else {
        return;
    };
    if c.slope != 0 {
        return;
    }
    let existing_ore = c.overlay != NO_OVERLAY
        && crate::econ::resource::tiberium_of_overlay(w, c.overlay).is_some();
    if c.overlay != NO_OVERLAY && !existing_ore {
        return;
    }
    if !existing_ore
        && !w
            .rules()
            .land
            .get(usize::from(c.land))
            .is_some_and(|l| l.buildable)
    {
        return;
    }
    let list = w.cells.list(cell, Layer::Ground);
    if list
        .iter()
        .filter_map(|&x| w.obj(x))
        .any(|o| matches!(o.kind, Kind::Building | Kind::Terrain))
    {
        return;
    }
    let cat = w.catalogue_arc();
    let allow_tib = match usize::try_from(c.tile) {
        Ok(n) if n < cat.tiles.len() => cat.allow_tiberium.get(n).copied().unwrap_or(false),
        _ => true,
    };
    if !allow_tib {
        return;
    }
    if existing_ore {
        crate::econ::resource::take_all(w, cell);
    }
    crate::econ::resource::add_resource_cell(w, cell, tiberium, stage - 1);
}

fn clear_overlay_in_world(w: &mut World, cell: CellXY) {
    if !w.cells.usable(cell) || is_bridge_cell_or_overlay(w, cell) {
        return;
    }
    let Some(ov) = w.cells.cell(cell).map(|c| c.overlay) else {
        return;
    };
    if ov == NO_OVERLAY {
        return;
    }
    if crate::econ::resource::tiberium_of_overlay(w, ov).is_some() {
        crate::econ::resource::take_all(w, cell);
        return;
    }
    let was_wall = crate::walls::is_wall(w, ov);
    crate::crates::overlay_changed(w, cell);
    if let Some(c) = w.cells.grid.get_mut(cell) {
        c.overlay = NO_OVERLAY;
        c.overlay_data = 0;
    }
    if was_wall {
        if let Some(i) = w.cells.idx(cell) {
            w.cells.wall_owner[i] = None;
        }
        let cells = crate::walls::with_neighbours(cell);
        crate::walls::recompute(w, &cells);
    }
    crate::load::recalc_cells(w, &[cell]);
    crate::regions::cell_changed(w, cell);
}

fn set_terrain_in_world(w: &mut World, cell: CellXY, type_index: u32) {
    if !w.cells.usable(cell)
        || is_bridge_cell_or_overlay(w, cell)
        || w.rules().terrain.get(type_index as usize).is_none()
    {
        return;
    }
    let Some(c) = w.cells.cell(cell) else {
        return;
    };
    if c.overlay != NO_OVERLAY
        || !w
            .rules()
            .land
            .get(usize::from(c.land))
            .is_some_and(|l| l.buildable)
    {
        return;
    }
    if !w.cells.list(cell, Layer::Ground).is_empty() {
        return;
    }
    if w.cells.occ(cell, Layer::Ground).is_some_and(|r| {
        r.buildings > 0 || r.vehicles > 0 || r.others > 0 || r.marks.iter().any(Option::is_some)
    }) {
        return;
    }
    if !w.gameplay_can_create(Kind::Terrain, type_index) {
        return;
    }
    let id = crate::objects::create(w, Kind::Terrain, type_index, None);
    // spec: S-0204 claim 3 (cell centre)
    let (cx, cy) = (256 * cell.x + 128, 256 * cell.y + 128);
    let z = w.surface_at(cx, cy);
    crate::objects::place(w, id, Pos::new(cx, cy, z), 0);
}

fn clear_terrain_in_world(w: &mut World, cell: CellXY) {
    if !w.cells.usable(cell) {
        return;
    }
    let ids: Vec<ObjectId> = w
        .cells
        .list(cell, Layer::Ground)
        .iter()
        .copied()
        .filter(|&id| w.obj(id).is_some_and(|o| o.kind == Kind::Terrain))
        .collect();
    for id in ids {
        crate::objects::remove(w, id);
    }
}

// nocite: design #632 synthetic journal stress, including all 16 action slots.
#[test]
fn full_action_batch_preserves_interleaving_and_the_earliest_other_matches() {
    let mut w = crate::testkit::combat_game(632);
    let mut interests = Interests::default();
    interests.add(EventKind::ProductionCancelled);
    interests.add(EventKind::ModAction);
    let mut journal = Box::<Events>::default();
    journal.begin(interests);
    w.gameplay_events = Some(journal);
    let of = TypeRef {
        kind: Kind::Vehicle,
        index: 0,
    };
    for i in 0..160 {
        production_cancelled(&mut w, HouseId(0), of, i);
        if i % 10 == 9 {
            mod_action(
                &mut w,
                HouseId(0),
                (i / 10) as u8,
                None,
                ModTarget::None,
                None,
            );
        }
    }
    let events = w.gameplay_events.as_ref().unwrap();
    assert_eq!(events.count(interests), 176);
    let mut delivered = events.matching(interests);
    for i in 0..160 {
        if i < 112 {
            assert_eq!(delivered.next().unwrap().extra, EventExtra::Refund(i));
        }
        if i % 10 == 9 {
            assert_eq!(
                delivered.next().unwrap().extra,
                EventExtra::ModAction {
                    action_id: (i / 10) as u8,
                    source: None,
                    target: ModTarget::None,
                    target_cell: None,
                    choice: None,
                }
            );
        }
    }
    assert_eq!(delivered.next(), None);
}
