//! A scripted house: a simple build plan played through orders a human
//! could issue, for the headless skirmish and the determinism gate.
//!
//! Each think looks only at the house's own objects, its production lines,
//! what its sidebar offers and what stands on the cells its shroud shows
//! (every explored cell: fog of war is off in a skirmish, S-0409 claim 19),
//! and returns orders:
//!
//! 1. deploy the base unit (any vehicle that deploys into a building) while the
//!    house has no construction yard;
//! 2. build a power plant, a refinery, then a factory of infantry and one of
//!    vehicles (skipping, for now, a role the house cannot build a type for
//!    yet), and place each one when it is done, on the first cell of a
//!    square spiral around the construction yard that passes the place
//!    order's conditions and the cell test;
//! 3. build another power plant whenever the drain reaches the output;
//!    once the base stands and the harvesters are kept, climb the tech
//!    tree: for an army type the house cannot build yet, build the
//!    cheapest building that clears one of its blockers (an unmet
//!    prerequisite, read off the tech tree as a player reads the sidebar's
//!    tooltips, or a missing factory of its kind: an aircraft's pad, a
//!    ship's naval yard), climbing further when
//!    that building is itself blocked; a building is only ordered when the
//!    spiral has a cell for it (a naval yard needs water, looked for in a
//!    wider spiral). While a naval yard can be built but finds no water
//!    next to the base, the house builds power plants on the legal cells
//!    nearest the explored water, so that the base grows toward it;
//! 4. keep the plan's harvester count, and send idle or resting harvesters
//!    to harvest, and harvesters stalled in *unload* with no refinery
//!    contact ([`stalled_unload`]); a slave miner counts as a harvester (and, deployed, its
//!    building too), needs no refinery and stands for one (so a house
//!    whose slave miners have all packed up to move on orders no new
//!    refinery building), and is sent to harvest at the
//!    nearest explored resource cell, the order a person gives it;
//! 5. once the harvesters are kept, build army units (one type per kind:
//!    vehicles, infantry, aircraft; the type it has fewest of, in turn on
//!    a tie), and when
//!    a wave is ready attack-move it to the nearest seen enemy or the next enemy start position (lobby
//!    knowledge: the map's start waypoints), and once every start position
//!    has been visited, to the nearest cell of a coarse search grid that
//!    the house does not see now; idle units attack seen enemies near them.
//!    A smaller wave (at least half the size) goes too once units have
//!    waited long enough, so a house that cannot afford a full wave still
//!    attacks. No wave goes before the opening is over, a guard (a share of
//!    the army, the waiting units nearest home) stays home, each wave asks
//!    for more units than the last, a wave takes on the enemy whose
//!    building stands nearest home first, and while it sees no enemy it
//!    goes to the nearest start that may still hold an enemy base. The
//!    fastest waiting unit scouts the house's own side of the map (the
//!    unexplored cell nearest home, nearer home than any enemy start), one
//!    at a time. A unit whose goal lies
//!    outside its reach region (a ship, for a goal on land) goes to the
//!    nearest cell of its region instead. An idle aircraft with ammunition
//!    left attacks the nearest seen enemy and flies back to rearm by
//!    itself.
//!
//! Types are found by role from the rules (a building with power output, the
//! refinery flag, a factory kind; a harvester; a unit with a primary weapon)
//! among those the house can build now, the cheapest first; a plan can name
//! the types to use instead.
//!
//! The numbers here (think period, spiral size, engage distance, wave patience) are tuning
//! of our own opponent, not game behaviour.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glasnost_map::CellXY;
use glasnost_rules::sim::MovementZone;
use glasnost_sim::combat::{check, range, weapon};
use glasnost_sim::econ::TypeRef;
use glasnost_sim::econ::{
    deploy, harvest, placement, production, resource, sell, shroud, slaves, tech,
};
use glasnost_sim::orders::Order;
use glasnost_sim::probe::{Phase, Probe};
use glasnost_sim::regions::{self, Reach};
use glasnost_sim::rules::{Behaviour, FactoryKind, Kind, Locomotor};
use glasnost_sim::targeting;
use glasnost_sim::world::{HouseId, Object, ObjectId, Target, World};
use serde::{Deserialize, Serialize};

/// A build plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Type names to use instead of finding types by role; an empty list
    /// leaves that role to the rules.
    pub names: Names,
    /// Harvesters to keep.
    pub harvesters: u32,
    /// Idle army units that make a wave.
    pub wave: u32,
}

/// Type names of a plan, by role.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Names {
    /// Power plants.
    pub power: Vec<String>,
    /// Refineries.
    pub refinery: Vec<String>,
    /// Factories.
    pub factories: Vec<String>,
    /// Harvesters.
    pub harvester: Vec<String>,
    /// Army units.
    pub army: Vec<String>,
}

/// The kinds of army the round-robin builds from, one counter each.
const ARMY_KINDS: [Kind; 3] = [Kind::Vehicle, Kind::Infantry, Kind::Aircraft]; // nocite: the three kinds of army unit

/// The round offers the types a house sends alone ([`spent_alone`]) only
/// while its spend on them, times this, is under its spend on the rest of
/// its army: at most about a fifth of the army's credits go to units that
/// never join a wave.
const SPENT_SHARE: i64 = 4; // nocite: design: own AI (#449, B12): a person's army is mostly units that fight together

/// [`SPENT_SHARE`] at the hard level ([`Script::spend_less_alone`]): about
/// a ninth of the army's credits at most.
const HARD_SPENT_SHARE: i64 = 8; // nocite: design: own AI (#449, B12): a stronger player throws fewer units away

/// Ticks between two thinks.
pub const THINK_PERIOD: i32 = 15; // nocite: tuning of our own opponent

/// The tick within each [`THINK_PERIOD`] at which a house's brain thinks,
/// by house number (houses beyond the table share its phases in turn).
/// The brains of a game think in different ticks, so that no tick runs more
/// than one think in a game of up to eight AI houses (M8 step B7: with every
/// brain in the same tick, each think tick of an eight-house game took a
/// median 57 ms, against a 16.7 ms frame). House 0 thinks where every house
/// thought before. The phases leave out 4, 9 and 14, the ticks of the
/// period on which the vehicle movement's cost peaked in the same game (M8
/// C4 part 2), and spread a duel's two houses half a period apart. A phase
/// is a function of the house number alone, so it is the same on every
/// peer, needs no saving, and stays put when a house leaves the game.
const THINK_PHASES: [i32; 8] = [0, 7, 11, 3, 13, 5, 10, 2]; // nocite: our own AI's schedule (M8 step B7)

/// The phase of `house`'s thinks: it thinks in the ticks `t` with
/// `t ≡ phase (mod THINK_PERIOD)`.
pub fn think_phase(house: HouseId) -> i32 {
    THINK_PHASES[usize::from(house.0) % THINK_PHASES.len()]
}

/// Whether `house`'s brain thinks in tick `tick` ([`think_phase`]).
pub fn thinks_at(house: HouseId, tick: i32) -> bool {
    (tick - think_phase(house)).rem_euclid(THINK_PERIOD) == 0
}

/// Cells within which an idle army unit attacks a seen enemy.
const ENGAGE: i64 = 10; // nocite: tuning of our own opponent

/// Cells from home within which infantry waiting for a ferry stays (the
/// brain's ferry takes idle infantry from within twice its home radius).
const FERRY_GATHER: i64 = 15; // nocite: tuning of our own opponent

/// Cells beyond a barracks, toward the attack goal, that the rally point
/// click is made on.
const RALLY_AHEAD: i32 = 3; // nocite: tuning of our own opponent

/// Ticks after which idle army units go as a wave even when fewer than the
/// plan's wave size.
const WAVE_PATIENCE: i32 = 3000; // nocite: tuning of our own opponent

/// Ticks a done building waits on its line for a cell before the house
/// cancels it (design: own AI, #40).
const PLACE_PATIENCE: i32 = 900; // nocite: tuning of our own opponent

/// The tick before which no wave goes: the house builds up and defends
/// first (M8 step A4 round 8, the lead's note 52; in the quick lane the
/// first pushes came from about tick 6600 before, so this stops only a rush
/// in the first minutes).
pub const OPENING: i32 = 4500; // nocite: tuning of our own opponent

/// The share of the house's army (one in this many) that stays home as its
/// guard when a wave goes.
const GUARD_SHARE: usize = 3; // nocite: tuning of our own opponent
/// The fewest units of the guard.
pub const GUARD_MIN: usize = 2; // nocite: tuning of our own opponent
/// The most units of the guard: a large army does not keep a third of
/// itself at home (in the quick lane an uncapped guard left one game of 36
/// without a winner after 120000 ticks).
const GUARD_MAX: usize = 10; // nocite: tuning of our own opponent

/// How many more units each wave the house has sent asks for, and the
/// largest wave asked for.
const WAVE_GROWTH: usize = 2; // nocite: tuning of our own opponent
const WAVE_MAX: usize = 14; // nocite: tuning of our own opponent

/// How many times the worth of what the house sees of the enemy that fights
/// (its army units and armed buildings) the house's own army is worth at
/// least for the house to be clearly winning ([`Script::finishing`]).
/// design: an enemy whose seen fighting worth is a third of the house's
/// army cannot stop it; a person stops waiting for bigger waves, and sends
/// what they have once nothing of the enemy builds (M8 step A4 round 9b).
const FINISH_SHARE: i64 = 3; // nocite: tuning of our own opponent

/// Resource cells around a refinery, slave miner or home that keep one
/// harvester at work ([`Script::harvesters_wanted`]).
const CELLS_PER_HARVESTER: usize = 20; // nocite: tuning of our own opponent

/// How far around home, in cells, [`Script::harvester_reach`] looks for
/// where a harvester would leave the base when the house has none.
const HOME_RING: i32 = 6; // nocite: tuning of our own opponent

/// How near a start cell an ally's building stands for that start to be
/// the ally's base ([`Script::ally_base_at`]), in cells.
const ALLY_BASE: i32 = 10; // nocite: tuning of our own opponent

/// Cells around a refinery, slave miner or home within which resource
/// counts for [`Script::harvesters_wanted`].
pub(crate) const FIELD_REACH: i32 = 14; // nocite: tuning of our own opponent

/// Empty cells between two resource cells of one field
/// ([`Script::far_field`]).
const FIELD_GAP: i32 = 2; // nocite: tuning of our own opponent

/// What the far-field search of [`Script::far_field`] sees: the explored
/// resource cells, those of fields the house works, those of unworked
/// fields on its own half of the map, and the far field's cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Fields {
    pub explored: usize,
    pub worked: usize,
    pub own_half: usize,
    pub far: Option<CellXY>,
}

/// Spacing of the search grid that waves sweep once every enemy start
/// position has been visited.
const SEARCH_STEP: i32 = 8; // nocite: tuning of our own opponent

/// Ticks without income after which a house that cannot afford an army
/// unit counts as broke and sells a building.
const BROKE_PATIENCE: i32 = 1500; // nocite: tuning of our own opponent

/// Ticks after a sale within which a rise of credits is taken as its refund,
/// not as income.
const SALE_WINDOW: i32 = 300; // nocite: tuning of our own opponent

/// The ticks over which the economy watch sums the house's income
/// ([`Script::income`]): every so many ticks it reads the credits earned
/// since the last reading, as a person reads his income off the credits
/// counter over the last few minutes.
pub const INCOME_WINDOW: i32 = 3000; // nocite: tuning of our own opponent

/// Free cells kept between the house's buildings.
const GAP: i32 = 2; // nocite: tuning of our own opponent

/// The largest ring of the placement spiral around the construction yard.
pub(crate) const SPIRAL_RINGS: i32 = 12; // nocite: tuning of our own opponent

/// The largest ring of the wider search around the construction yard: for
/// a naval building, and for a building placed toward the water.
pub(crate) const WIDE_RINGS: i32 = 32; // nocite: tuning of our own opponent

/// How many buildings deep the tech climb looks for one it can build now.
pub(crate) const CLIMB_DEPTH: u32 = 4; // nocite: tuning of our own opponent

/// What a type is for in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// A construction yard (a factory of buildings).
    Yard,
    /// A power plant.
    Power,
    /// A refinery.
    Refinery,
    /// A factory of infantry or vehicles.
    Factory(FactoryKind),
    /// A harvester.
    Harvester,
    /// An armed ground unit.
    Army,
}

/// The factories the plan builds, in order.
const FACTORIES: [FactoryKind; 2] = [FactoryKind::Infantry, FactoryKind::Vehicle]; // nocite: the script's own build order, not game behaviour

/// Every building, vehicle, infantry and aircraft type.
pub fn all_types(w: &World) -> Vec<TypeRef> {
    let r = w.rules();
    let n = |k: Kind| match k {
        Kind::Building => r.buildings.len(),
        Kind::Vehicle => r.vehicles.len(),
        Kind::Aircraft => r.aircraft.len(),
        _ => r.infantry.len(),
    };
    [
        Kind::Building,
        Kind::Vehicle,
        Kind::Infantry,
        Kind::Aircraft,
    ]
    .into_iter()
    .flat_map(|kind| (0..n(kind) as u32).map(move |index| TypeRef { kind, index }))
    .collect()
}

/// A type's name.
pub(crate) fn name_of(w: &World, t: TypeRef) -> &str {
    let r = w.rules();
    match t.kind {
        Kind::Building => r.buildings.get(t.index as usize).map(|b| b.name.as_str()),
        Kind::Vehicle => r.vehicles.get(t.index as usize).map(|u| u.name.as_str()),
        Kind::Infantry => r.infantry.get(t.index as usize).map(|u| u.name.as_str()),
        Kind::Aircraft => r.aircraft.get(t.index as usize).map(|u| u.name.as_str()),
        _ => None,
    }
    .unwrap_or("")
}

/// The explicit `ai_role` hint declared on type `t`, if any.
pub(crate) fn ai_role_hint(w: &World, t: TypeRef) -> Option<glasnost_rules::sim::AiRole> {
    let r = w.rules();
    match t.kind {
        Kind::Building => r.buildings.get(t.index as usize)?.raw.ai_role,
        Kind::Vehicle => r.vehicles.get(t.index as usize)?.raw.ai_role,
        Kind::Infantry => r.infantry.get(t.index as usize)?.raw.ai_role,
        Kind::Aircraft => r.aircraft.get(t.index as usize)?.raw.ai_role,
        _ => None,
    }
}

fn role_from_hint(kind: Kind, hint: glasnost_rules::sim::AiRole) -> Option<Role> {
    use glasnost_rules::sim::AiRole;
    match (kind, hint) {
        (Kind::Building, AiRole::Yard) => Some(Role::Yard),
        (Kind::Building, AiRole::Power) => Some(Role::Power),
        (Kind::Building, AiRole::Refinery) => Some(Role::Refinery),
        (Kind::Building, AiRole::Barracks) => Some(Role::Factory(FactoryKind::Infantry)),
        (Kind::Building, AiRole::Factory) => Some(Role::Factory(FactoryKind::Vehicle)),
        (Kind::Vehicle | Kind::Infantry | Kind::Aircraft, AiRole::Harvester) => {
            Some(Role::Harvester)
        }
        (Kind::Vehicle | Kind::Infantry | Kind::Aircraft, AiRole::Army) => Some(Role::Army),
        _ => None,
    }
}

/// The role type `t` plays in the plan, if any (the first that fits).
pub fn role_of(w: &World, t: TypeRef) -> Option<Role> {
    if let Some(hint) = ai_role_hint(w, t) {
        return role_from_hint(t.kind, hint);
    }
    let r = w.rules();
    match t.kind {
        Kind::Building => {
            let b = r.buildings.get(t.index as usize)?;
            if b.factory == Some(FactoryKind::Building) {
                return Some(Role::Yard);
            }
            if b.factory.is_none() && b.raw.econ.power.unwrap_or(0) > 0 {
                return Some(Role::Power);
            }
            if b.raw.econ.refinery == Some(true)
                || r.econ.tech.groups[tech::Group::Proc as usize].contains(&t.index)
            {
                return Some(Role::Refinery);
            }
            if !b.naval
                && let Some(fk) = b.factory
                && FACTORIES.contains(&fk)
            {
                return Some(Role::Factory(fk));
            }
            None
        }
        Kind::Aircraft => plays(w, t, Role::Army).then_some(Role::Army),
        Kind::Vehicle | Kind::Infantry => {
            let list = if t.kind == Kind::Vehicle {
                &r.vehicles
            } else {
                &r.infantry
            };
            let u = list.get(t.index as usize)?;
            if u.locomotor == Locomotor::None {
                return None;
            }
            let slave_miner = t.kind == Kind::Vehicle && is_slave_miner(w, t);
            if u.harvester || slave_miner {
                return Some(Role::Harvester);
            }
            if !armed(u) {
                return None;
            }
            if t.kind == Kind::Infantry {
                let spy = u.raw.agent.unwrap_or(false) && !u.engineer;
                return (!spy).then_some(Role::Army);
            }
            deploy::deploys_into(w, t.kind, t.index)
                .is_none()
                .then_some(Role::Army)
        }
        _ => None,
    }
}

/// Whether type `t` plays `role`.
fn plays(w: &World, t: TypeRef, role: Role) -> bool {
    if let Some(hint) = ai_role_hint(w, t) {
        return role_from_hint(t.kind, hint) == Some(role);
    }
    let r = w.rules();
    match t.kind {
        Kind::Building => {
            let Some(b) = r.buildings.get(t.index as usize) else {
                return false;
            };
            match role {
                Role::Power => b.factory.is_none() && b.raw.econ.power.unwrap_or(0) > 0,
                // The refinery flag, or a member of the refinery group
                // (S-0407 Import mapping, PROC).
                Role::Refinery => {
                    b.raw.econ.refinery == Some(true)
                        || r.econ.tech.groups[tech::Group::Proc as usize].contains(&t.index)
                }
                Role::Factory(k) => b.factory == Some(k) && !b.naval,
                Role::Yard => b.factory == Some(FactoryKind::Building),
                _ => false,
            }
        }
        Kind::Aircraft => {
            if role != Role::Army {
                return false;
            }
            let Some(u) = r.aircraft.get(t.index as usize) else {
                return false;
            };
            if !armed(u) || u.locomotor != Locomotor::Fly {
                return false;
            }
            // An armed flying aircraft that is not a spawner's slot type
            // (those come with their spawner, S-0506 claim 1).
            let slot = u.raw.spawned == Some(true)
                || u.raw.missile_spawn == Some(true)
                || r.missiles.spawners.values().any(|s| s.spawned == t.index);
            !slot
        }
        Kind::Vehicle | Kind::Infantry => {
            if !matches!(role, Role::Harvester | Role::Army) {
                return false;
            }
            let list = if t.kind == Kind::Vehicle {
                &r.vehicles
            } else {
                &r.infantry
            };
            let Some(u) = list.get(t.index as usize) else {
                return false;
            };
            // Only types the simulation moves: driving, walking,
            // teleporting, ship and hovering vehicles and infantry.
            if u.locomotor == Locomotor::None {
                return false;
            }
            match role {
                Role::Harvester => u.harvester || is_slave_miner(w, t),
                Role::Army => {
                    if !armed(u) || u.harvester || is_slave_miner(w, t) {
                        return false;
                    }
                    if t.kind == Kind::Infantry {
                        // design: own AI (#454): a spy (S-0510 Import mapping, Agent) is the spies' part's, armed or not: an armed one (a disguise weapon, S-0516 claim 31) is no army unit to send in waves
                        !(u.raw.agent.unwrap_or(false) && !u.engineer)
                    } else {
                        deploy::deploys_into(w, t.kind, t.index).is_none()
                    }
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Whether unit type `u` is armed: it has a primary weapon, or it is a
/// gattling type with a weapon in its stage slots (S-0609 Terms: its
/// weapons are the slot list, often with no primary weapon set).
pub(crate) fn armed(u: &glasnost_sim::rules::UnitRules) -> bool {
    u.armed()
}

/// Whether the house sends units of type `t` alone and loses them on use:
/// an engineer (S-0509: spent on the building it enters), or a type whose
/// primary weapon plants a bomb (S-0519 claim 2) or is a suicide weapon
/// (S-0519 claim 11), whose infantry carry explosive charges (S-0519 claim
/// 12) or that designates air strikes (S-0519 Terms: a positive team size
/// and a strike aircraft type). The special attacks (`terror`) and the
/// engineers' step (`special`) give each such unit its own order, so none
/// joins a wave.
pub fn spent_alone(w: &World, t: TypeRef) -> bool {
    let r = w.rules();
    let Some(u) = r.unit(t.kind, t.index) else {
        return false;
    };
    if u.engineer || (t.kind == Kind::Infantry && u.raw.c4.unwrap_or(false)) {
        return true;
    }
    let Some(tc) = glasnost_sim::combat::veterancy::type_combat_in(r, t.kind, t.index) else {
        return false;
    };
    // spec: S-0519 Terms (a designator's type has a positive normal team size and a strike aircraft type)
    if tc.airstrike_team > 0 && tc.airstrike_team_type[0].is_some() {
        return true;
    }
    tc.slots[0].is_some_and(|wp| {
        r.combat.weapon(wp).suicide || r.combat.warhead_of(wp).is_some_and(|h| h.ivan_bomb)
    })
}

/// Whether type `t` is listed in a paradrop payload (S-0522 claim 2): the
/// paratroopers a paradrop lands join the army whatever the plan's names.
fn paratrooper(w: &World, t: TypeRef) -> bool {
    t.kind == Kind::Infantry
        && w.rules()
            .superweapons
            .payloads
            .iter()
            .flatten()
            .flatten()
            .any(|&(i, _)| i == t.index)
}

/// Whether type `t` is a slave miner: a vehicle that gathers with slaves and
/// takes their loads itself (S-0402 claim 14 and Terms).
pub(crate) fn is_slave_miner(w: &World, t: TypeRef) -> bool {
    t.kind == Kind::Vehicle
        && w.rules()
            .econ
            .harvest
            .vehicles
            .get(t.index as usize)
            .is_some_and(|u| u.slave_miner)
}

/// Whether `t` is a building type whose objects keep slaves (S-0402
/// claim 19: its type names a slave type), such as a slave miner's
/// deployed form.
pub(crate) fn keeps_slaves(w: &World, t: TypeRef) -> bool {
    t.kind == Kind::Building
        && w.rules()
            .econ
            .harvest
            .buildings
            .get(t.index as usize)
            .is_some_and(|b| b.group.is_some())
}

/// Whether type `kind`/`index` is a vehicle that deploys into a
/// construction yard (a slave miner deploys too, but into its own building).
pub fn deploys_into_yard(w: &World, kind: Kind, index: u32) -> bool {
    deploy::deploys_into(w, kind, index).is_some_and(|b| {
        w.rules()
            .buildings
            .get(b as usize)
            .is_some_and(|b| b.factory == Some(FactoryKind::Building))
    })
}

/// Whether an object is a construction yard (a factory of buildings).
pub fn is_yard(w: &World, o: &glasnost_sim::world::Object) -> bool {
    o.kind == Kind::Building
        && w.rules()
            .buildings
            .get(o.type_index as usize)
            .is_some_and(|b| b.factory == Some(FactoryKind::Building))
}

/// Whether an object counts among its owner's living objects on the map
/// ([`Script::own`]).
fn counts_as_own(o: &Object) -> bool {
    o.on_map && o.health > 0
}

/// One live on-map object belonging to a player house, stored contiguously in
/// `ObjectId` order inside [`TickRoster`] so per-tick threat scans avoid
/// walking the `BTreeMap` of all world objects.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LiveEntry {
    pub(crate) id: ObjectId,
    pub(crate) owner: HouseId,
    pub(crate) cell: CellXY,
    pub(crate) target: Option<ObjectId>,
    is_building: bool,
}

/// Axis-aligned cell bounding box `(min_x, max_x, min_y, max_y)`.
pub(crate) type CellBounds = (i64, i64, i64, i64);

#[derive(Clone, Copy, Debug, Default)]
struct HouseSlot {
    tracked: bool,
    has_yard: bool,
    own_start: usize,
    own_end: usize,
    bldg_start: usize,
    bldg_end: usize,
    bldg_bounds: Option<CellBounds>,
}

/// Zero-copy slice of a house's living on-map objects, backed either by the
/// tick's shared flat [`TickRoster`] (zero per-house allocation) or an owned
/// `Arc<[ObjectId]>`.
#[derive(Clone, Debug)]
pub(crate) enum OwnList {
    Roster {
        roster: Arc<TickRoster>,
        start: usize,
        end: usize,
    },
    Owned(Arc<[ObjectId]>),
}

impl std::ops::Deref for OwnList {
    type Target = [ObjectId];

    fn deref(&self) -> &[ObjectId] {
        match self {
            Self::Roster { roster, start, end } => &roster.own_ids[*start..*end],
            Self::Owned(ids) => ids,
        }
    }
}

impl PartialEq for OwnList {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for OwnList {}

/// Object owners have one slot per representable `HouseId`, even when a
/// loaded world has additional house records.
const HOUSE_SLOTS: usize = u8::MAX as usize + 1; // nocite: HouseId wraps a u8

/// Per-tick snapshot built in one pass over `w.objects` in [`crate::game::Game`]:
/// every player house's living on-map objects in a flat buffer, each player
/// house's building cells + bounding box + yard flag, and all live
/// player-house objects in `ObjectId` order.
#[derive(Clone, Debug)]
pub(crate) struct TickRoster {
    slots: Vec<HouseSlot>,
    own_ids: Vec<ObjectId>,
    bldg_cells: Vec<CellXY>,
    pub(crate) player_live: Vec<LiveEntry>,
}

impl TickRoster {
    /// Builds the tick's roster in one pass over `w.objects` using flat
    /// buffers (no per-house `Vec` or `Arc` allocations).
    pub(crate) fn new(w: &World) -> Arc<Self> {
        let mut slots: Vec<HouseSlot> = w
            .houses
            .iter()
            .take(HOUSE_SLOTS)
            .map(|h| HouseSlot {
                tracked: h.role == glasnost_sim::world::HouseRole::Player,
                ..HouseSlot::default()
            })
            .collect();
        // nocite: design: perf (initial capacity cap avoiding over-alloc on large maps)
        let mut player_live: Vec<LiveEntry> = Vec::with_capacity(w.objects.len().min(256));
        for o in w.objects.values().filter(|o| counts_as_own(o)) {
            let Some(owner) = o.owner else { continue };
            let hi = usize::from(owner.0);
            let Some(slot) = slots.get_mut(hi) else {
                continue;
            };
            if !slot.tracked {
                continue;
            }
            slot.own_end += 1;
            let cell = o.pos.cell();
            let is_building = o.kind == Kind::Building;
            if is_building {
                slot.bldg_end += 1;
                let (x, y) = (i64::from(cell.x), i64::from(cell.y));
                slot.bldg_bounds = Some(match slot.bldg_bounds {
                    None => (x, x, y, y),
                    Some((x0, x1, y0, y1)) => (x.min(x0), x.max(x1), y.min(y0), y.max(y1)),
                });
                if !slot.has_yard && is_yard(w, o) {
                    slot.has_yard = true;
                }
            }
            let target = match o.target {
                Some(Target::Object(t)) => Some(t),
                _ => None,
            };
            player_live.push(LiveEntry {
                id: o.id,
                owner,
                cell,
                target,
                is_building,
            });
        }
        let mut own_cursor: usize = 0;
        let mut bldg_cursor: usize = 0;
        for slot in &mut slots {
            let own_len = slot.own_end;
            slot.own_start = own_cursor;
            own_cursor += own_len;
            slot.own_end = own_cursor;
            let bldg_len = slot.bldg_end;
            slot.bldg_start = bldg_cursor;
            bldg_cursor += bldg_len;
            slot.bldg_end = bldg_cursor;
        }
        let mut own_ids = vec![ObjectId(0); own_cursor];
        let mut bldg_cells = vec![CellXY::new(0, 0); bldg_cursor];
        let mut own_pos: [usize; HOUSE_SLOTS] = [0; HOUSE_SLOTS];
        let mut bldg_pos: [usize; HOUSE_SLOTS] = [0; HOUSE_SLOTS];
        for (i, slot) in slots.iter().enumerate() {
            own_pos[i] = slot.own_start;
            bldg_pos[i] = slot.bldg_start;
        }
        for e in &player_live {
            let hi = usize::from(e.owner.0);
            own_ids[own_pos[hi]] = e.id;
            own_pos[hi] += 1;
            if e.is_building {
                bldg_cells[bldg_pos[hi]] = e.cell;
                bldg_pos[hi] += 1;
            }
        }
        Arc::new(Self {
            slots,
            own_ids,
            bldg_cells,
            player_live,
        })
    }

    /// Whether `h`'s objects are tracked in this roster.
    pub(crate) fn tracks(&self, h: HouseId) -> bool {
        self.slots.get(usize::from(h.0)).is_some_and(|s| s.tracked)
    }

    /// `h`'s living on-map objects as a slice, if `h` is tracked in this roster.
    pub(crate) fn own_slice(&self, h: HouseId) -> Option<&[ObjectId]> {
        let s = self.slots.get(usize::from(h.0))?;
        s.tracked.then(|| &self.own_ids[s.own_start..s.own_end])
    }

    /// `h`'s living on-map objects as an [`OwnList`], if `h` is tracked.
    pub(crate) fn own_list(self: &Arc<Self>, h: HouseId) -> Option<OwnList> {
        let s = self.slots.get(usize::from(h.0))?;
        s.tracked.then(|| OwnList::Roster {
            roster: Arc::clone(self),
            start: s.own_start,
            end: s.own_end,
        })
    }

    /// Whether `h` owns a living on-map construction yard, if `h` is tracked.
    pub(crate) fn has_yard(&self, h: HouseId) -> Option<bool> {
        let s = self.slots.get(usize::from(h.0))?;
        s.tracked.then_some(s.has_yard)
    }

    /// `h`'s living on-map building cells and precomputed bounding box.
    pub(crate) fn buildings(&self, h: HouseId) -> (&[CellXY], Option<CellBounds>) {
        match self.slots.get(usize::from(h.0)) {
            Some(s) => (&self.bldg_cells[s.bldg_start..s.bldg_end], s.bldg_bounds),
            None => (&[], None),
        }
    }
}

/// Optional per-tick precomputed input passed into a script think.
#[derive(Clone, Debug, Default)]
pub(crate) enum ThinkInput {
    #[default]
    None,
    Own(Arc<[ObjectId]>),
    Roster(Arc<TickRoster>),
}

/// Every house's [`Script::own`] list, indexed by house, from one pass over
/// the objects, each in object order (design: own AI, AP1's seam: one pass
/// a tick for every brain instead of one each). Issuing an order only adds
/// it to the house's pending list (`orders::issue`), so the objects do not
/// change while the brains of a tick think in turn, and each list is the
/// one the house's own scan would make.
#[cfg(test)]
pub(crate) fn own_by_house(w: &World) -> Vec<Vec<ObjectId>> {
    let mut by: Vec<Vec<ObjectId>> = vec![Vec::new(); w.houses.len()];
    for o in w.objects.values().filter(|o| counts_as_own(o)) {
        if let Some(list) = o.owner.and_then(|h| by.get_mut(usize::from(h.0))) {
            list.push(o.id);
        }
    }
    by
}

/// Cells within which a unit moving to a cell counts as arrived, so that a
/// crowd jammed around its goal is free for the next wave.
const ARRIVED: i64 = 2; // nocite: tuning of our own opponent

/// Whether a unit has nothing to do: no destination (or a cell destination
/// it has as good as reached), no target, and a resting behaviour (or a
/// move that has arrived).
pub fn idle(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| {
        let arrived = match o.dest {
            None => true,
            Some(Target::Cell(c)) => {
                o.beh.current == Some(Behaviour::Move)
                    && dist2(c, o.pos.cell()) <= ARRIVED * ARRIVED
            }
            // design: a move toward an object that is no longer in play
            // goes nowhere, and a person sees the unit standing and gives
            // it an order (M8 step A4 round 9: a drainer bound for a
            // building destroyed under it stood for the rest of the game)
            Some(Target::Object(k)) => o.beh.current == Some(Behaviour::Move) && w.obj(k).is_none(),
        };
        // A deployed vehicle or one changing form takes no destination (S-0517 claim 9), so it is not free for a wave.
        // A bunkered vehicle refuses a destination (S-0606; `bunker` lets it out first).
        // Deployed infantry drops a destination (S-0215 claim 22; `deployers` packs it up first).
        arrived
            && !glasnost_sim::structures::bunker::bunkered(w, id)
            && !crate::deployers::infantry_deployed(w, id)
            && !glasnost_sim::econ::inplace::blocks_destination(w, id)
            && (o.target.is_none() || stale_guard_target(w, o))
            && matches!(
                o.beh.current,
                None | Some(Behaviour::Guard)
                    | Some(Behaviour::AreaGuard)
                    | Some(Behaviour::Stop)
                    | Some(Behaviour::Move)
            )
    })
}

/// How many ticks a harvester's *unload* must have lasted before
/// [`stalled_unload`] counts it as stalled.
// design: (M8 AI stalled harvester) a stalled harvester stays in *unload*
// for good (S-0402 claim 11), so the wait only has to pass the few ticks
// between a lost contact and the next processing of *unload*, in which a
// harvester whose contact ended otherwise (or under the play-fixes layer)
// moves on by itself. The clock a person reads is the harvester standing
// still where no refinery is: ten think periods is about what a person
// takes to notice it and click it, and costs a house one short pause of
// one harvester's income, not the tens of thousands of ticks the quick
// lane's stalled harvester stood (intake 113 ledger). The behaviour's start tick is the
// only clock the harvester shows, so the wait counts from the start of
// *unload*, the docking, which is never later than the lost contact.
const UNLOAD_STALL: i32 = 150; // nocite: tuning of our own opponent

/// Whether harvester `id` stands stalled in *unload*: *unload* current for
/// more than [`UNLOAD_STALL`] ticks, out of the unloading state, with no
/// contact, no destination and nothing queued. That is S-0402 claim 11's
/// *Contact lost otherwise while unloading* (its refinery destroyed under
/// it, `quirks.unload_without_contact_stalls`): the harvester keeps its
/// load and stays put until an order gives it a behaviour. A person sees
/// a harvester standing still with no refinery beside it and sends it to
/// harvest; so does the script. A harvester that really unloads holds its
/// refinery's contact (every other row of claim 11 needs one), and an
/// ordered one has a destination or a queued behaviour, so neither counts.
pub fn stalled_unload(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| {
        // spec: S-0402 claim 11 (row 1, not in contact with anything, and *Contact lost otherwise while unloading*: nothing queued, it stays in unload, out of the unloading state, processed every tick; quirks.unload_without_contact_stalls)
        o.beh.current == Some(Behaviour::Unload)
            && o.contact.is_none()
            && o.dest.is_none()
            && o.beh.queued.is_none()
            && !harvest::in_unloading_state(w, id)
            && w.tick - o.beh.start_tick > UNLOAD_STALL
    })
}

/// Whether a unit resting in guard holds a target it cannot shoot at: guard
/// keeps an acquired target while it is out of the weapon's range, and the
/// unit stays where it is (guard never pursues, S-0215 claim 24). A person
/// sees such a unit standing still and gives it an order; so does the
/// script, which would otherwise leave a home guard idle while the enemy
/// destroys the base. Whether the target is stale is asked whatever the
/// moment (M8 AI seams): a unit that is rearming would otherwise answer
/// *rearming* ahead of the target tests and the range test, and keep a
/// target its weapon may not hurt, or one out of its range.
fn stale_guard_target(w: &World, o: &Object) -> bool {
    let resting = matches!(
        o.beh.current,
        Some(Behaviour::Guard) | Some(Behaviour::AreaGuard) | Some(Behaviour::Stop)
    );
    let Some(t) = o.target else { return false };
    if !resting {
        return false;
    }
    let t = Some(t);
    let (slot, wp) = weapon::would_use(w, o.id, t);
    // spec: S-0301 claim 9 (the own AI's lasting test, our design, PLAN §4.7: the firing check without the range test and without the reasons of the moment of ranks 5 to 8, so that rank 5's rearming hides neither rank 9's target tests, a seeker's out-of-range answer among them, nor the range answer, which is tested on its own below)
    wp.is_none()
        || matches!(
            check::check_lasting(w, o.id, t, slot),
            check::Answer::OutOfRange | check::Answer::Illegal | check::Answer::Impossible
        )
        // spec: S-0307 claims 1 to 11 (the range test of the weapon it would use)
        || !range::in_range(w, o.id, wp, t, None)
}

/// Whether unit `id` can attack enemy `e` at all: the weapon it would use
/// against it (S-0308 claim 3) passes the firing check without the range
/// test, short of an illegal target or an impossible shot (S-0301 claim
/// 9). An aircraft out of a ground weapon's reach is not worth a unit's
/// attention. Reloading does not count: a unit whose countdown runs is
/// asked as if it had none, so that the rearming answer does not hide an
/// illegal target. This lasting test is the own AI's (our design, PLAN
/// §4.7); the attack cursor of S-0214 claim 6 (e) (r78) counts the reasons
/// of the moment ranked above the target tests instead.
pub(crate) fn can_attack(w: &World, id: ObjectId, e: ObjectId) -> bool {
    let t = Some(Target::Object(e));
    let (slot, weapon) = weapon::would_use(w, id, t);
    // spec: S-0301 claim 9 (the check without the reasons of the moment of ranks 5 to 8: the own AI's lasting test, our design, PLAN §4.7)
    weapon.is_some()
        && !matches!(
            check::check_lasting(w, id, t, slot),
            check::Answer::Illegal | check::Answer::Impossible
        )
}

/// The squared distance between two cells.
/// Minimum usable water cells in a `MovementZone::Water` reach region for a
/// naval yard site, skipping tiny enclosed ponds where ships cannot maneuver.
// nocite: design: own AI (a 3x3 dock is 9 cells; 48 leaves navigable water while staying below `tests/water.rs`'s 150-cell band)
const MIN_NAVAL_WATER: usize = 48;

/// Whether `c` lies in a `MovementZone::Water` reach region with at least
/// [`MIN_NAVAL_WATER`] usable cells; returns that reach region id when so.
fn naval_water_ok(w: &World, c: CellXY, cache: &mut BTreeMap<u32, bool>) -> Option<u32> {
    let Reach::Region(reg) = regions::reach_in(w, c, MovementZone::Water) else {
        return None;
    };
    let ok = *cache.entry(reg).or_insert_with(|| {
        let mut seen = BTreeSet::new();
        let mut queue = Vec::new();
        if w.cells.usable(c) && seen.insert(c) {
            queue.push(c);
        }
        let mut head = 0;
        while head < queue.len() && seen.len() < MIN_NAVAL_WATER {
            let cur = queue[head];
            head += 1;
            for &(dx, dy) in &regions::STEPS {
                let n = CellXY::new(cur.x + dx, cur.y + dy);
                if w.cells.usable(n)
                    && regions::reach_in(w, n, MovementZone::Water) == Reach::Region(reg)
                    && seen.insert(n)
                {
                    queue.push(n);
                    if seen.len() >= MIN_NAVAL_WATER {
                        break;
                    }
                }
            }
        }
        seen.len() >= MIN_NAVAL_WATER
    });
    ok.then_some(reg)
}

/// Whether `t` is a naval building (S-0406 claim 3 d: it stands on water).
fn naval_building(w: &World, t: TypeRef) -> bool {
    t.kind == Kind::Building
        && w.rules()
            .buildings
            .get(t.index as usize)
            .is_some_and(|b| b.naval)
}

pub(crate) fn dist2(a: CellXY, b: CellXY) -> i64 {
    let dx = i64::from(a.x - b.x);
    let dy = i64::from(a.y - b.y);
    dx * dx + dy * dy
}

/// Invokes `f` on every cell of `search_grid(w, step)` in increasing `(y, x)`
/// without allocating an intermediate `Vec`.
pub(crate) fn for_each_search_grid(w: &World, step: i32, mut f: impl FnMut(CellXY)) {
    let grid = &w.cells.grid;
    let Ok(by) = usize::try_from(step) else {
        for (c, _) in grid.iter() {
            if c.x % step == 0 && c.y % step == 0 {
                f(c);
            }
        }
        return;
    };
    if by == 0 || !grid.is_consistent() {
        for (c, _) in grid.iter() {
            if c.x % step == 0 && c.y % step == 0 {
                f(c);
            }
        }
        return;
    }
    let side = i32::from(grid.footprint().coordinate_side());
    for y in (0..side).step_by(by) {
        for x in (0..side).step_by(by) {
            let c = CellXY::new(x, y);
            if grid.get(c).is_some() {
                f(c);
            }
        }
    }
}

/// The nearest usable cell in `zone`'s reach region `r` to `c`, breaking ties
/// by `(k.y, k.x)`, via expanding square rings around `c`. Stops strictly once
/// `ring^2 > best_d2`, so every equal-distance cell on later rings is still
/// visited and the result is bit-identical to a full-map scan. Falls back to
/// a full scan if `!grid.is_consistent()` or `c` is far out of bounds.
fn nearest_in_region(w: &World, c: CellXY, zone: MovementZone, r: u32) -> CellXY {
    let full_scan = || {
        w.cells
            .grid
            .iter()
            .map(|(k, _)| k)
            .filter(|&k| w.cells.usable(k) && regions::reach_in(w, k, zone) == Reach::Region(r))
            .min_by_key(|&k| (dist2(k, c), k.y, k.x))
            .unwrap_or(c)
    };
    let grid = &w.cells.grid;
    if !grid.is_consistent() {
        return full_scan();
    }
    let side = i32::from(grid.footprint().coordinate_side());
    if side <= 0 {
        return c;
    }
    // A start supplied by the lobby can lie anywhere in the i32 domain.
    // Widen before either subtraction, including the distance to the far edge.
    let last = i64::from(side - 1);
    let (x, y) = (i64::from(c.x), i64::from(c.y));
    let min_ring = (x - x.clamp(0, last))
        .abs()
        .max((y - y.clamp(0, last)).abs());
    let max_ring = x
        .abs()
        .max((last - x).abs())
        .max(y.abs())
        .max((last - y).abs());
    // nocite: design: perf (far out-of-bounds query cells use the map scan)
    if max_ring > i64::from(side) * 2 {
        return full_scan();
    }
    let mut best: Option<(i64, i32, i32, CellXY)> = None;
    let visit = |best: &mut Option<(i64, i32, i32, CellXY)>, k: CellXY| {
        if w.cells.usable(k) && regions::reach_in(w, k, zone) == Reach::Region(r) {
            let key = (dist2(k, c), k.y, k.x, k);
            if best.is_none_or(|b| key < b) {
                *best = Some(key);
            }
        }
    };
    for r64 in min_ring..=max_ring {
        let ring = r64 as i32;
        if let Some((best_d2, _, _, _)) = best
            && r64 * r64 > best_d2
        {
            break;
        }
        if ring == 0 {
            visit(&mut best, c);
            continue;
        }
        let x0 = (c.x - ring).max(0);
        let x1 = (c.x + ring).min(side - 1);
        for y in [c.y - ring, c.y + ring] {
            if (0..side).contains(&y) {
                for x in x0..=x1 {
                    visit(&mut best, CellXY::new(x, y));
                }
            }
        }
        let inner_y0 = (c.y - ring + 1).max(0);
        let inner_y1 = (c.y + ring - 1).min(side - 1);
        for x in [c.x - ring, c.x + ring] {
            if (0..side).contains(&x) && inner_y0 <= inner_y1 {
                for y in inner_y0..=inner_y1 {
                    visit(&mut best, CellXY::new(x, y));
                }
            }
        }
    }
    best.map_or(c, |(_, _, _, k)| k)
}

/// The map's cells of a search grid of `step` cells: every cell of the
/// map (`grid.iter()`) whose x and y are multiples of `step`, in the same
/// increasing (y, x). Design: perf (#540, #546): the rows and columns of the
/// grid are stepped through, not every cell of the map filtered; a grid
/// that does not hold together (`is_consistent`) is filtered as before.
pub(crate) fn search_grid(w: &World, step: i32) -> Vec<CellXY> {
    let mut cells = Vec::new();
    for_each_search_grid(w, step, |c| cells.push(c));
    cells
}

/// The cell of house `h`'s first building by object number, else of its
/// first object: where its start stands at game start (as
/// [`Script::set_starts`] finds the house's own; #439).
fn first_objects_cell(w: &World, h: HouseId) -> Option<CellXY> {
    let mine = || w.objects.values().filter(move |o| o.owner == Some(h));
    mine()
        .find(|o| o.kind == Kind::Building)
        .or_else(|| mine().next())
        .map(|o| o.pos.cell())
}

/// An object the free-gap test looks at ([`Script::known_objects`]).
#[derive(Clone, Debug)]
struct Known {
    /// The object.
    id: ObjectId,
    /// Its position's cell (a building's top-left cell).
    top_left: CellXY,
    /// A building's foundation; none for another object.
    foundation: Option<(i32, i32)>,
}

/// [`free_among_footprint`]'s answers over the map's coordinate square, for every gap
/// up to [`GAP`] and no object left out (design: own AI, #52 and #57: the
/// placement searches asked the free-gap test of every known object for
/// every cell they tried). A building blocks cell `k` at gap `g` exactly
/// when `k` lies within its foundation's rectangle widened by `g` cells on
/// each side, that is when the larger of `k`'s distances outside the
/// rectangle across and down is at most `g`; any other object blocks the
/// cell it stands on.
#[derive(Clone, Debug)]
struct Blocked {
    /// A widened bound wrapped, so a smaller gap may block more cells.
    wrapped_gap: bool,
    /// The coordinate square's side.
    side: i32,
    /// Per cell (row-major), the smallest such distance to a known
    /// building, capped at `GAP + 1`.
    near: Vec<u8>,
    /// Per cell, whether a known object other than a building stands on it.
    occupied: Vec<bool>,
}

impl Blocked {
    /// The map of `known` on a coordinate square of `len` cells.
    fn new(known: &[Known], len: usize) -> Self {
        let side = len.isqrt();
        let cap = u8::try_from(GAP + 1).unwrap_or(u8::MAX);
        let mut b = Self {
            wrapped_gap: false,
            side: i32::try_from(side).unwrap_or(0),
            near: vec![cap; side * side],
            occupied: vec![false; side * side],
        };
        for o in known {
            let tl = o.top_left;
            match o.foundation {
                Some((fw, fh)) => {
                    // nocite: design. Preserve release-mode rectangle bounds for
                    // extreme saved dimensions, visiting only cells in the square.
                    let mut bounds = |start: i32, size: i32| {
                        let end = start.wrapping_add(size).wrapping_sub(1);
                        let (lo, underflow) = start.overflowing_sub(GAP);
                        let (hi, overflow) = end.overflowing_add(GAP);
                        b.wrapped_gap |= underflow || overflow;
                        (end, lo.max(0)..=hi.min(b.side - 1))
                    };
                    let (x1, xs) = bounds(tl.x, fw);
                    let (y1, ys) = bounds(tl.y, fh);
                    let distance = |v: i32, start: i32, end: i32| {
                        (i64::from(start) - i64::from(v))
                            .max(i64::from(v) - i64::from(end))
                            .max(0)
                    };
                    for y in ys {
                        let dy = distance(y, tl.y, y1);
                        for x in xs.clone() {
                            let i = y as usize * side + x as usize;
                            let d = distance(x, tl.x, x1).max(dy);
                            let d = u8::try_from(d).unwrap_or(cap).min(cap);
                            b.near[i] = b.near[i].min(d);
                        }
                    }
                }
                None => {
                    if let Some(i) = b.index(tl) {
                        b.occupied[i] = true;
                    }
                }
            }
        }
        b
    }

    /// The index of `c` in the square, if it lies there.
    fn index(&self, c: CellXY) -> Option<usize> {
        let ok = (0..self.side).contains(&c.x) && (0..self.side).contains(&c.y);
        ok.then(|| (c.y * self.side + c.x) as usize)
    }

    /// `free_among` with no object left out, when every cell lies in the
    /// square; none when one does not (the caller asks `free_among`).
    #[cfg(test)]
    fn free(&self, cells: &[CellXY], gap: i32) -> Option<bool> {
        if !(0..=GAP).contains(&gap) {
            return None;
        }
        let mut free = true;
        for &k in cells {
            let i = self.index(k)?;
            free &= !self.occupied[i] && i32::from(self.near[i]) > gap;
        }
        Some(free)
    }

    /// Allocation-free `Blocked::free` directly over a building's foundation
    /// footprint (matching `placement::foundation_cells_of`, including the
    /// `(2, 1)` refinery skip).
    fn free_footprint(&self, p: &placement::PlaceType, top_left: CellXY, gap: i32) -> Option<bool> {
        if !(0..=GAP).contains(&gap) {
            return None;
        }
        for k in footprint_cells(p, top_left) {
            let i = self.index(k)?;
            if self.occupied[i] || i32::from(self.near[i]) <= gap {
                return Some(false);
            }
        }
        Some(true)
    }
}

/// The foundation cells of `p` at `top_left` without allocating a `Vec`
/// (matching `placement::foundation_cells_of`, including the `(2, 1)` skip for
/// 8-cell 3×3 refineries).
fn footprint_cells(p: &placement::PlaceType, top_left: CellXY) -> impl Iterator<Item = CellXY> {
    let (fw, fh) = p.size;
    let refinery = p.refinery;
    (0..fh.max(0)).flat_map(move |dy| {
        // spec: S-0406 claim 2 and Constants (the 8-cell 3 × 3 word lacks the cell (2, 1))
        (0..fw.max(0))
            .filter(move |&dx| !(refinery && (dx, dy) == (2, 1)))
            .map(move |dx| CellXY::new(top_left.x + dx, top_left.y + dy))
    })
}

/// Explored-ground check matching `placement::explored` with hoisted `PlaceType`.
fn explored_with(w: &World, house: HouseId, p: &placement::PlaceType, top_left: CellXY) -> bool {
    if p.to_tile {
        // spec: S-0406 claim 5 (a type with a to-tile field is exempt)
        return true;
    }
    // spec: S-0406 claim 5 (every cell of the foundation rectangle, 9 cells for the 8-cell word)
    (0..p.size.1).all(|dy| {
        (0..p.size.0)
            .all(|dx| shroud::explored(w, house, CellXY::new(top_left.x + dx, top_left.y + dy)))
    })
}

/// Allocation-free `free_among` over a building's foundation footprint.
fn free_among_footprint(
    known: &[Known],
    p: &placement::PlaceType,
    top_left: CellXY,
    gap: i32,
    but: Option<ObjectId>,
) -> bool {
    known.iter().filter(|o| Some(o.id) != but).all(|o| {
        let tl = o.top_left;
        match o.foundation {
            Some((fw, fh)) => {
                // nocite: design. Match the direct release-mode test for saved
                // dimensions whose widened bounds wrap at this particular gap.
                let outside = |v: i32, start: i32, size: i32| {
                    v < start.wrapping_sub(gap)
                        || v > start.wrapping_add(size).wrapping_sub(1).wrapping_add(gap)
                };
                footprint_cells(p, top_left)
                    .all(|k| outside(k.x, tl.x, fw) || outside(k.y, tl.y, fh))
            }
            None => !footprint_cells(p, top_left).any(|k| k == tl),
        }
    })
}

/// Whether foundation cells `cells` hold none of `known` but object `but`
/// and keep a gap of `gap` cells to each of its buildings
/// ([`Script::free_gap`]).
#[cfg(test)]
fn free_among(known: &[Known], cells: &[CellXY], gap: i32, but: Option<ObjectId>) -> bool {
    known.iter().filter(|o| Some(o.id) != but).all(|o| {
        let tl = o.top_left;
        match o.foundation {
            Some((fw, fh)) => cells.iter().all(|k| {
                k.x < tl.x - gap
                    || k.x > tl.x + fw - 1 + gap
                    || k.y < tl.y - gap
                    || k.y > tl.y + fh - 1 + gap
            }),
            None => !cells.contains(&tl),
        }
    })
}

/// Single-pass per-think summary of a house's owned objects (on-map and
/// off-map) in `w.objects`: counts by `TypeRef`, switched-on factories,
/// unblacked-out power plant output, selling buildings, absorbers, grinders,
/// tank bunkers, and garrisoned occupant count. Derived data only.
#[derive(Clone, Debug, Default)]
pub(crate) struct OwnSummary {
    /// All objects owned by the house (any `on_map`, any `health`), by type.
    pub(crate) owned_counts: BTreeMap<TypeRef, usize>,
    /// Owned objects with `health > 0` (any `on_map`), by type.
    pub(crate) live_counts: BTreeMap<TypeRef, usize>,
    /// Living on-map objects by type, using the supplied seat list when present.
    pub(crate) on_map_live_counts: BTreeMap<TypeRef, usize>,
    /// Owned on-map switched-on factory buildings not being sold or queued to
    /// be sold (matching `tech::could_make` / `crate::could_start`, with no
    /// `health > 0` filter).
    pub(crate) switched_on_factories: Vec<ObjectId>,
    /// Sum of `power::building_output(w, o.id)` over owned on-map buildings
    /// (matching `crate::power::plant_output`).
    pub(crate) plant_output: i32,
    /// Owned buildings currently selling (`!s.packs`), for `watch_income`.
    pub(crate) selling_buildings: Vec<ObjectId>,
    /// Living on-map infantry absorbers (`absorber::absorbers`).
    pub(crate) absorbers: Vec<ObjectId>,
    /// Living on-map recycling buildings (`grinder::grinders`).
    pub(crate) grinders: Vec<ObjectId>,
    /// Living on-map tank bunkers (`bunker::bunkers`).
    pub(crate) bunkers: Vec<ObjectId>,
    /// Count of owned objects currently inside a structure (`garrison`).
    pub(crate) inside_count: i32,
}

impl OwnSummary {
    /// Builds the summary for `house` in one pass over `w.objects`.
    fn build(w: &World, house: HouseId, supplied: Option<&[ObjectId]>) -> Self {
        let mut s = Self::default();
        let mut inside: usize = 0;
        let buildings = &w.rules().buildings;
        for o in w.objects.non_terrain_values() {
            if o.owner != Some(house) {
                continue;
            }
            let t = tech::type_of(o);
            *s.owned_counts.entry(t).or_default() += 1;
            if o.health > 0 {
                *s.live_counts.entry(t).or_default() += 1;
                if o.on_map && supplied.is_none() {
                    *s.on_map_live_counts.entry(t).or_default() += 1;
                }
            }
            if o.structure.inside.is_some() {
                inside += 1;
            }
            if o.kind == Kind::Building {
                if o.econ.sale.as_ref().is_some_and(|sale| !sale.packs) {
                    s.selling_buildings.push(o.id);
                }
                if o.on_map {
                    // spec: S-0405 claim 3 (all on-map buildings, regardless of state)
                    s.plant_output = s
                        .plant_output
                        .saturating_add(glasnost_sim::econ::power::building_output(w, o.id));
                    // spec: S-0404 Terms and claim 3 (eligible switched-on factories)
                    if !o.econ.building.switched_off
                        && !tech::being_sold(o)
                        && !tech::queued_to_be_sold(o)
                        && buildings
                            .get(o.type_index as usize)
                            .is_some_and(|br| br.factory.is_some())
                    {
                        s.switched_on_factories.push(o.id);
                    }
                    if o.health > 0 {
                        if glasnost_sim::structures::absorb::infantry_absorber(w, o.id) {
                            s.absorbers.push(o.id);
                        }
                        if glasnost_sim::structures::grinder::is_recycler(w, o.id) {
                            s.grinders.push(o.id);
                        }
                        if glasnost_sim::structures::bunker::is_bunker(w, o.id) {
                            s.bunkers.push(o.id);
                        }
                    }
                }
            }
        }
        // nocite: design. Only army ranking counted the supplied list, which
        // can be empty for a second seat or belong to a different script.
        if let Some(ids) = supplied {
            for o in ids.iter().filter_map(|&id| w.obj(id)) {
                *s.on_map_live_counts.entry(tech::type_of(o)).or_default() += 1;
            }
        }
        s.plant_output = crate::power::adjusted_output(w, house, s.plant_output);
        s.inside_count = i32::try_from(inside).unwrap_or(i32::MAX);
        s
    }
}

type ClimbLineEntry = (
    Arc<glasnost_sim::rules::SimRules>,
    Vec<Option<production::LineKind>>,
);

/// Rules-constant cache of the distinct `production::LineKind`s of every
/// building in [`Script::climbable`], keyed by `SimRules` identity.
#[derive(Clone, Default)]
struct ClimbLines(std::cell::RefCell<Option<ClimbLineEntry>>);

impl std::fmt::Debug for ClimbLines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClimbLines")
    }
}

/// A scripted house.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Script {
    /// The house.
    pub house: HouseId,
    plan: Plan,
    /// Enemy start cells, in visiting order.
    targets: Vec<CellXY>,
    /// Where the next tie among army types starts, one counter per kind of
    /// army (vehicle, infantry, aircraft): a counter shared by the kinds
    /// would step past the same types every round and leave some never
    /// built.
    next_army: [u32; ARMY_KINDS.len()],
    /// The tick since which idle army units have been waiting for a wave.
    waiting_since: Option<i32>,
    /// The waves the house has sent (each asks for [`WAVE_GROWTH`] more
    /// units than the last, M8 step A4 round 8).
    #[serde(default)]
    waves: u32,
    /// The army unit sent to explore the house's own side of the map
    /// ([`Script::scout_cell`], M8 step A4 round 8).
    #[serde(default)]
    scout: Option<ObjectId>,
    /// The economy watch: credits and the harvesters' summed loads at the
    /// last think, the tick since which neither showed income, the last
    /// sale's tick, and whether the house is selling out (it then builds no
    /// more buildings or harvesters, only army units).
    watch: Watch,
    /// The house's home as of its last think ([`Script::home`]): kept, so
    /// that it stays where the house's construction yard stood (design:
    /// own AI, #12).
    #[serde(default)]
    home_cell: Option<CellXY>,
    /// The placement cells and clearing buildings found during the current
    /// think (derived data: never saved, hashed or compared).
    #[serde(skip)]
    placed: PlaceMemo,
    /// Rules-constant line kinds of [`Script::climbable`] (derived data:
    /// never saved, hashed or compared).
    #[serde(skip)]
    climb_lines: ClimbLines,
}

/// [`Script::place_cell`]'s, [`Script::unblocker`]'s and
/// [`Script::buildable`]'s answers during one think, and the lists of
/// objects every part of the brain asks for ([`Script::own`],
/// [`Script::seen_enemies`], [`Script::known_objects`], [`Script::home`];
/// own AI issues batch 2). A think here is one call of the brain, on a
/// think tick or between thinks. The world does not change while a brain thinks (it reads
/// `&World`), and the answers depend only on the world and the house, so
/// an answer found once holds for the rest of that think. Outside a think
/// (between [`Script::begin_think`] and [`Script::end_think`]) nothing is
/// kept, and every call searches. Our own tooling for speed (M8 C4 part
/// 2): the same orders, found once instead of many times.
#[derive(Clone, Debug, Default)]
struct PlaceMemo(std::cell::RefCell<Option<Kept>>);

/// The answers a script kept for its think, handed on at its end
/// ([`Script::end_think_handing`], [`Script::begin_think_handed`]).
#[derive(Debug, Default)]
pub(crate) struct Handed(Option<Kept>);

/// The answers [`PlaceMemo`] keeps.
#[derive(Clone, Debug, Default)]
struct Kept {
    /// Standalone scripts and Deathmatch originally checked each gap directly.
    direct_gaps: bool,
    /// [`Script::place_cell`] by type.
    cells: BTreeMap<TypeRef, Option<CellXY>>,
    /// [`Script::unblocker`] by type and depth.
    unblockers: BTreeMap<(TypeRef, u32), Option<TypeRef>>,
    /// [`Script::buildable`] by type.
    buildable: BTreeMap<TypeRef, bool>,
    /// [`Script::at_limit`] by type.
    limited: BTreeMap<TypeRef, bool>,
    /// The tech-climb building the script ordered this think
    /// ([`Script::climbed`]).
    climbed: Option<TypeRef>,
    /// Per-tick snapshot shared across all AI seats in [`crate::game::Game`].
    roster: Option<Arc<TickRoster>>,
    /// [`Script::enemy_starts`], kept for the rest of a think.
    enemy_starts: Option<Arc<[CellXY]>>,
    /// [`Script::own`] (design: own AI, #53 and #59: one object scan a
    /// think instead of one per question).
    own: Option<OwnList>,
    /// Single-pass per-think summary of the house's owned objects.
    own_summary: Option<Arc<OwnSummary>>,
    /// Tech counts include off-map objects omitted from the live roster.
    presence: Option<Arc<tech::Presence>>,
    /// [`Script::field_refinery`] kept for the rest of a think.
    field_refinery: Option<bool>,
    /// [`Script::seen_enemies`] (design: own AI, #53 and #59).
    seen: Option<Arc<[(ObjectId, CellXY)]>>,
    /// [`Script::known_objects`] with no object left out (design: own AI,
    /// #52 and #57: one object scan a think instead of one per cell
    /// tested).
    known: Option<Arc<[Known]>>,
    /// The free-gap test's map of [`Script::known_objects`] (design: own
    /// AI, #52 and #57).
    blocked: Option<Arc<Blocked>>,
    /// [`Script::home`] (design: own AI, #59).
    home: Option<Option<CellXY>>,
    /// [`Script::of_role`] by role (design: own AI, #53 and #59).
    roles: BTreeMap<Role, Arc<[ObjectId]>>,
    /// [`Script::candidates`] by role (design: own AI, #59 and #60).
    candidates: BTreeMap<Role, Arc<[TypeRef]>>,
    /// [`Script::explored_ore`] (design: own AI, #58: one scan of the map
    /// a think instead of one per question).
    ore: Option<Arc<[(CellXY, bool)]>>,
    /// [`Script::ore_goal`] (design: own AI, #58).
    ore_goal: Option<Option<CellXY>>,
    /// [`Script::water_goal`] kept for the rest of a think.
    water_goal: Option<Option<CellXY>>,
    /// [`Script::place_refinery`] by type, kept for the rest of a think.
    refinery_cells: BTreeMap<TypeRef, Option<CellXY>>,
    /// Cross-region disk test of [`Script::reaches`], keyed by
    /// `(zone, region, target_cell, range_leptons)`.
    reaches_disk: BTreeMap<(u8, u32, CellXY, i32), bool>,
    /// [`Script::harvesters_wanted`] (design: own AI, #58).
    wanted: Option<usize>,
    /// [`Script::startable`] by type (design: own AI, #60).
    startable: BTreeMap<TypeRef, bool>,
    /// [`Script::knows_field`] (design: own AI, #64: one scan of the map a
    /// think for the lifter, drainer and economy questions instead of one
    /// each).
    knows_field: Option<bool>,
    /// Whether the house builds no refinery by a new field this think
    /// ([`Script::stay_on_home_field`]; design: own AI, #449, B11). Read
    /// from the difficulty the think is given, so it is no state.
    home_field_only: bool,
    /// Whether the round keeps the types sent alone to the hard level's
    /// smaller share this think ([`Script::spend_less_alone`]; design: own
    /// AI, #449, B12). Read from the difficulty the think is given, so it is
    /// no state.
    less_alone: bool,
    /// Whether navy is suppressed on this tick (e.g. Siege Hard / Vanguard on
    /// land-connected maps, or Raptor), so `water_goal` neither walks power
    /// plants nor pulls building placement toward ponds. Read from the current
    /// world and difficulty, so it is no state.
    skip_navy: bool,
}

impl PlaceMemo {
    fn get(&self, t: TypeRef) -> Option<Option<CellXY>> {
        self.0
            .borrow()
            .as_ref()
            .and_then(|m| m.cells.get(&t).copied())
    }

    fn put(&self, t: TypeRef, found: Option<CellXY>) {
        if let Some(m) = self.0.borrow_mut().as_mut() {
            m.cells.insert(t, found);
        }
    }

    fn unblocker(&self, t: TypeRef, depth: u32) -> Option<Option<TypeRef>> {
        self.0
            .borrow()
            .as_ref()
            .and_then(|m| m.unblockers.get(&(t, depth)).copied())
    }

    fn put_unblocker(&self, t: TypeRef, depth: u32, found: Option<TypeRef>) {
        if let Some(m) = self.0.borrow_mut().as_mut() {
            m.unblockers.insert((t, depth), found);
        }
    }

    fn buildable(&self, t: TypeRef) -> Option<bool> {
        self.0
            .borrow()
            .as_ref()
            .and_then(|m| m.buildable.get(&t).copied())
    }

    fn put_buildable(&self, t: TypeRef, yes: bool) {
        if let Some(m) = self.0.borrow_mut().as_mut() {
            m.buildable.insert(t, yes);
        }
    }

    fn limited(&self, t: TypeRef) -> Option<bool> {
        self.0
            .borrow()
            .as_ref()
            .and_then(|m| m.limited.get(&t).copied())
    }

    fn put_limited(&self, t: TypeRef, yes: bool) {
        if let Some(m) = self.0.borrow_mut().as_mut() {
            m.limited.insert(t, yes);
        }
    }

    fn set_climbed(&self, t: TypeRef) {
        if let Some(m) = self.0.borrow_mut().as_mut() {
            m.climbed = Some(t);
        }
    }

    /// Whether a think runs (answers are kept).
    fn thinking(&self) -> bool {
        self.0.borrow().is_some()
    }

    /// The answer `field` keeps for the current think, else `make`'s, kept
    /// for the rest of the think when one runs. No borrow is held while
    /// `make` runs, so it may ask the memo itself.
    fn keep<T: Clone>(
        &self,
        field: fn(&mut Kept) -> &mut Option<T>,
        make: impl FnOnce() -> T,
    ) -> T {
        let kept = self.0.borrow_mut().as_mut().and_then(|m| field(m).clone());
        if let Some(v) = kept {
            return v;
        }
        let v = make();
        if let Some(m) = self.0.borrow_mut().as_mut() {
            *field(m) = Some(v.clone());
        }
        v
    }

    /// [`PlaceMemo::keep`] for an answer kept by key in map `field`.
    fn keep_by<K: Ord + Copy, T: Clone>(
        &self,
        field: fn(&mut Kept) -> &mut BTreeMap<K, T>,
        key: K,
        make: impl FnOnce() -> T,
    ) -> T {
        let kept = self
            .0
            .borrow_mut()
            .as_mut()
            .and_then(|m| field(m).get(&key).cloned());
        if let Some(v) = kept {
            return v;
        }
        let v = make();
        if let Some(m) = self.0.borrow_mut().as_mut() {
            field(m).insert(key, v.clone());
        }
        v
    }
}

/// What [`Script`] remembers of the house's income between thinks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Watch {
    credits: i32,
    loads: i64,
    stall_since: Option<i32>,
    last_sale: Option<i32>,
    selling: bool,
    /// Whether the house has known a resource cell on the map (explored),
    /// as a person remembers having seen a field (M7b AI round 2).
    #[serde(default)]
    knew_field: bool,
    /// The balance owed and the start price of each item on the house's
    /// lines at the last think, by the item's object (M8 step B5).
    #[serde(default)]
    owed: BTreeMap<ObjectId, (i32, i32)>,
    /// The credits the house has earned since the watch began
    /// ([`Script::watch_income`]).
    #[serde(default)]
    earned: i64,
    /// `earned` at the start of the current window, once one has begun.
    #[serde(default)]
    mark: Option<i64>,
    /// The credits earned over the last whole window of
    /// [`INCOME_WINDOW`] ticks, once one has passed.
    #[serde(default)]
    income: Option<i64>,
    /// The world's next object id at the last think: objects made since
    /// have ids from it on (#50).
    #[serde(default)]
    next_id: Option<u32>,
    /// The house's buildings being sold at the last think, with the refund
    /// each pays when it goes (#50).
    #[serde(default)]
    sales: BTreeMap<ObjectId, i32>,
}

impl Script {
    /// A script for `house` playing `plan`; [`Script::set_starts`] gives
    /// it the cells to attack.
    pub fn new(house: HouseId, plan: Plan) -> Self {
        Self {
            house,
            plan,
            targets: Vec::new(),
            next_army: [0; ARMY_KINDS.len()],
            waiting_since: None,
            waves: 0,
            scout: None,
            watch: Watch::default(),
            home_cell: None,
            placed: PlaceMemo::default(),
            climb_lines: ClimbLines::default(),
        }
    }

    /// A think starts: [`Script::place_cell`], [`Script::unblocker`] and
    /// [`Script::buildable`] keep their answers until [`Script::end_think`].
    pub(crate) fn begin_think(&self) {
        *self.placed.0.borrow_mut() = Some(Kept::default());
    }

    /// Standalone entry points own a fresh memo. A caller that already
    /// started a think keeps its roster and answers through the handoff.
    pub(crate) fn begin_think_if_idle(&self) -> bool {
        if self.placed.thinking() {
            return false;
        }
        self.begin_standalone_think(ThinkInput::None);
        true
    }

    /// Start a memo for a caller that previously ran without a placement map.
    pub(crate) fn begin_standalone_think(&self, input: ThinkInput) {
        self.begin_think_input(input);
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            m.direct_gaps = true;
        }
    }

    /// [`Script::begin_think`] with the house's own list already made: the
    /// list [`Script::own`] would scan for, from one pass over all houses
    /// (design: own AI, AP1's seam: on a tick between thinks that scan was
    /// most of what `rebuild_yard`, which asks it first, cost).
    pub(crate) fn begin_think_with_own(&self, own: Arc<[ObjectId]>) {
        *self.placed.0.borrow_mut() = Some(Kept {
            own: Some(OwnList::Owned(own)),
            ..Kept::default()
        });
    }

    /// [`Script::begin_think`] with the tick's shared [`TickRoster`].
    pub(crate) fn begin_think_with_roster(&self, roster: Arc<TickRoster>) {
        let own = roster.own_list(self.house);
        *self.placed.0.borrow_mut() = Some(Kept {
            roster: Some(roster),
            own,
            ..Kept::default()
        });
    }

    /// Suppresses base walks toward water (`Script::water_goal`) and
    /// naval-yard climbs during this think when the caller's script builds no
    /// navy on this map (so `Brain::plant_first` never reacts to a doomed
    /// naval yard order).
    pub(crate) fn skip_navy(&self) {
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            m.skip_navy = true;
            m.water_goal = None;
        }
    }

    fn skip_navy_active(&self) -> bool {
        self.placed.0.borrow().as_ref().is_some_and(|m| m.skip_navy)
    }

    /// Starts a think from `input`.
    pub(crate) fn begin_think_input(&self, input: ThinkInput) {
        match input {
            ThinkInput::None => self.begin_think(),
            ThinkInput::Own(own) => self.begin_think_with_own(own),
            ThinkInput::Roster(roster) => self.begin_think_with_roster(roster),
        }
    }

    /// The tick's shared [`TickRoster`], if this think was given one.
    pub(crate) fn tick_roster(&self) -> Option<Arc<TickRoster>> {
        self.placed
            .0
            .borrow()
            .as_ref()
            .and_then(|m| m.roster.clone())
    }

    /// Roster for visiting each friendly object exactly once. An accepted
    /// save can contain duplicate or out-of-order allies. In that case use
    /// the world scan with its original house membership test instead.
    pub(crate) fn allied_roster(&self, w: &World) -> Option<Arc<TickRoster>> {
        let roster = self.tick_roster()?;
        let allies = &w.houses[usize::from(self.house.0)].allies;
        (roster.tracks(self.house)
            && allies.is_sorted_by(|a, b| a < b)
            && allies.iter().all(|&h| roster.tracks(h)))
        .then_some(roster)
    }

    /// The kept [`Script::seen_enemies`] list, if already computed in this think.
    pub(crate) fn kept_seen(&self) -> Option<Arc<[(ObjectId, CellXY)]>> {
        self.placed.0.borrow().as_ref().and_then(|m| m.seen.clone())
    }

    /// Whether the house currently owns a living on-map construction yard.
    /// Reads the O(1) precomputed flag from [`TickRoster`] when available.
    pub(crate) fn has_yard(&self, w: &World) -> bool {
        if let Some(has) = self
            .placed
            .0
            .borrow()
            .as_ref()
            .and_then(|m| m.roster.as_ref())
            .and_then(|r| r.has_yard(self.house))
        {
            return has;
        }
        self.own(w)
            .iter()
            .any(|&id| w.obj(id).is_some_and(|o| is_yard(w, o)))
    }

    /// For the rest of the think that has begun, the house builds no
    /// refinery by a new field ([`Script::field_refinery`]): the easy level
    /// (design: own AI, #449, B11). Outside a think it does nothing.
    pub(crate) fn stay_on_home_field(&self) {
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            m.home_field_only = true;
        }
    }

    /// For the rest of the think that has begun, the round keeps the types
    /// the house sends alone to [`HARD_SPENT_SHARE`]: the hard level
    /// (design: own AI, #449, B12). Outside a think it does nothing.
    pub(crate) fn spend_less_alone(&self) {
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            m.less_alone = true;
        }
    }

    /// The think is over: the kept answers go.
    pub(crate) fn end_think(&self) {
        *self.placed.0.borrow_mut() = None;
    }

    /// [`Script::end_think`], handing the kept answers on to another
    /// script that thinks next on the same world (design: perf (#543): the
    /// Siege and Vanguard scripts asked their own script again what the
    /// base's brain had just found).
    pub(crate) fn end_think_handing(&self) -> Handed {
        Handed(self.placed.0.borrow_mut().take())
    }

    /// [`Script::begin_think`] (with the house's own list when given one),
    /// keeping from `handed`, which `giver` kept on the same world in the
    /// same tick, the answers that depend only on the world and the house
    /// (and on the plan's names, targets, or home when those match).
    /// The think's flags start afresh, as after [`Script::begin_think`].
    /// Design: perf (#543).
    pub(crate) fn begin_think_handed(
        &self,
        w: &World,
        giver: &Script,
        handed: Handed,
        input: ThinkInput,
    ) {
        let Some(k) = handed.0.filter(|_| giver.house == self.house) else {
            // nocite: design. A loaded script can have eyes for another
            // house. The seat supplied the brain's list to both scripts.
            if let ThinkInput::Roster(roster) = input {
                let ids: Arc<[ObjectId]> = match roster.own_slice(giver.house) {
                    Some(ids) => Arc::from(ids),
                    None if usize::from(giver.house.0) < w.houses.len() => giver.scan_own(w).into(),
                    None => Arc::default(),
                };
                self.begin_think_with_own(ids);
            } else {
                self.begin_think_input(input);
            }
            return;
        };
        let same_list = match &input {
            ThinkInput::None => true,
            ThinkInput::Own(ids) => {
                matches!(&k.own, Some(OwnList::Owned(old)) if Arc::ptr_eq(ids, old))
            }
            ThinkInput::Roster(_) => !matches!(&k.own, Some(OwnList::Owned(_))),
        };
        let (roster, own) = match input {
            ThinkInput::None => (k.roster, k.own),
            ThinkInput::Own(own) => (k.roster, Some(OwnList::Owned(own))),
            ThinkInput::Roster(roster) => {
                let own = roster.own_list(self.house).or(k.own);
                (Some(roster), own)
            }
        };
        let same_names = giver.plan.names == self.plan.names;
        let same_targets = giver.targets == self.targets;
        let same_home = same_list
            && k.home.is_some_and(|home| {
                if self.home_cell == giver.home_cell {
                    return true;
                }
                // nocite: design. Never eagerly resolve an out-of-square saved
                // home. The receiver may never ask for distances to its yards.
                let side = i32::from(w.cells.grid.footprint().coordinate_side());
                if self
                    .home_cell
                    .is_some_and(|c| !(0..side).contains(&c.x) || !(0..side).contains(&c.y))
                {
                    return false;
                }
                home == match own.as_deref() {
                    Some(ids) => self.find_home_in(w, ids),
                    None => self.find_home_in(w, &self.scan_own(w)),
                }
            });
        let same_wanted = same_home
            && same_names
            && giver.plan.harvesters == self.plan.harvesters
            && giver.watch.knew_field == self.watch.knew_field;
        *self.placed.0.borrow_mut() = Some(Kept {
            roster,
            enemy_starts: if same_targets { k.enemy_starts } else { None },
            presence: k.presence,
            buildable: k.buildable,
            limited: k.limited,
            own,
            own_summary: if same_list { k.own_summary } else { None },
            seen: k.seen,
            known: k.known,
            blocked: k.blocked,
            home: if same_home { k.home } else { None },
            cells: if same_home && same_targets {
                k.cells
            } else if same_home {
                k.cells
                    .into_iter()
                    .filter(|&(t, _)| !naval_building(w, t))
                    .collect()
            } else {
                BTreeMap::new()
            },
            unblockers: if same_home {
                k.unblockers
            } else {
                BTreeMap::new()
            },
            water_goal: if same_home && same_targets && !k.skip_navy {
                k.water_goal
            } else {
                None
            },
            roles: if same_names { k.roles } else { BTreeMap::new() },
            candidates: if same_names {
                k.candidates
            } else {
                BTreeMap::new()
            },
            ore: k.ore,
            ore_goal: if same_home && same_names {
                k.ore_goal
            } else {
                None
            },
            refinery_cells: if same_home && same_names {
                k.refinery_cells
            } else {
                BTreeMap::new()
            },
            wanted: if same_wanted { k.wanted } else { None },
            reaches_disk: k.reaches_disk,
            startable: k.startable,
            knows_field: k.knows_field,
            ..Kept::default()
        });
    }

    /// Where the house places its done building of type `t`, on a think
    /// tick or between thinks alike: an anti-air defence ordered against a
    /// drainer beside it (M8 step B6, `antiair::place_goal`), a refinery by
    /// its field, and while the naval yard has no cell, another building
    /// toward the water; else the spiral's cell.
    pub(crate) fn done_cell(&self, w: &World, t: TypeRef) -> Option<CellXY> {
        let aa = crate::antiair::place_goal(self, w, t).and_then(|g| self.place_near(w, t, g));
        let toward = || {
            (!naval_building(w, t))
                .then(|| self.water_goal(w))
                .flatten()
                .and_then(|g| self.place_toward(w, t, g))
        };
        aa.or_else(|| self.place_refinery(w, t))
            .or_else(toward)
            .or_else(|| self.place_cell(w, t))
    }

    /// Places a done building of the house, on a think tick or between
    /// thinks alike: the first, line by line, that [`Script::done_cell`]
    /// finds a cell for, so that a done defence on its own line is placed
    /// while a building no cell takes waits on another. With `give_up` (a
    /// think tick), a done building that has had no cell for
    /// [`PLACE_PATIENCE`] ticks is cancelled, its line emptied of the type
    /// and its cost refunded (S-0404 claim 6), as a person cancels a
    /// building that fits nowhere and builds something else. Returns
    /// whether the house has a done building.
    // design: own AI (#40): only the first done building was looked at, and one with no cell waited on its line for good, so that nothing else was built
    pub(crate) fn place_done(&self, w: &World, give_up: bool, out: &mut Vec<Order>) -> bool {
        let done: Vec<(TypeRef, i32)> = w
            .econ
            .lines
            .lines
            .iter()
            .filter(|l| l.house == self.house)
            .filter_map(|l| {
                let item = l.item.as_ref()?;
                (item.t.kind == Kind::Building).then_some((item.t, item.done_tick?))
            })
            .collect();
        let mut placed = false;
        for &(t, at) in &done {
            let cell = if placed { None } else { self.done_cell(w, t) };
            if let Some(cell) = cell {
                // One a think: two placed at once may ask for the same cell.
                placed = true;
                out.push(Order::Place {
                    what: t,
                    cell: Some(cell),
                });
            } else if give_up && !placed && w.tick - at >= PLACE_PATIENCE {
                // spec: S-0404 claim 6 (a done item is cancelled and refunded; the cancel-all order also empties a queued copy)
                out.push(Order::CancelAll { what: t });
            }
        }
        !done.is_empty()
    }

    /// The tech-climb building the script ordered in the current think, if
    /// any: the one Build order a special building of the brain replaces.
    /// Another role-less building's Build order (a held item's resume, a
    /// sensor or a superweapon building) is not one.
    pub(crate) fn climbed(&self) -> Option<TypeRef> {
        self.placed.0.borrow().as_ref().and_then(|m| m.climbed)
    }

    /// Sets the enemy start cells to visit: every start cell but the one
    /// nearest the house's first objects.
    pub fn set_starts(&mut self, w: &World, starts: &[CellXY]) {
        let home = self.home(w);
        // design: own AI (#27): the start nearest the house's first objects is its own, however far they stand from it (bases off, or the base unit placed off its waypoint); one within five cells only was left out, and the own start could be the first target
        let own = home.and_then(|h| {
            starts
                .iter()
                .copied()
                .min_by_key(|&c| (dist2(c, h), c.y, c.x))
        });
        self.targets = starts.iter().copied().filter(|&c| Some(c) != own).collect();
        // design: #439 (dummy mode: the start nearest a dummy-mode house's first objects is no start to visit)
        let spared: Vec<CellXY> = (0..w.houses.len())
            .map(|i| HouseId(i as u8))
            .filter(|&h| w.dummy_spares(Some(self.house), Some(h)))
            .filter_map(|h| first_objects_cell(w, h))
            .filter_map(|at| {
                starts
                    .iter()
                    .copied()
                    .min_by_key(|&c| (dist2(c, at), c.y, c.x))
            })
            .collect();
        self.targets.retain(|c| !spared.contains(c));
        if let Some(h) = home {
            self.targets.sort_by_key(|&c| dist2(c, h));
        }
    }

    /// Whether `t` may be used for `role` under the plan's names.
    fn allowed(&self, w: &World, t: TypeRef, role: Role) -> bool {
        let n = &self.plan.names;
        let list = match role {
            Role::Power => &n.power,
            Role::Refinery => &n.refinery,
            Role::Yard | Role::Factory(_) => &n.factories,
            Role::Harvester => &n.harvester,
            Role::Army => &n.army,
        };
        plays(w, t, role) && (list.is_empty() || list.iter().any(|x| x == name_of(w, t)))
    }

    /// The types the house can build now for `role`, cheapest first: not
    /// one at its build limit, whose icon is dark and whose build order
    /// the sim refuses.
    /// The list is kept for the rest of a think (design: own AI, #59 and
    /// #60).
    pub(crate) fn candidates(&self, w: &World, role: Role) -> Arc<[TypeRef]> {
        self.placed.keep_by(
            |m| &mut m.candidates,
            role,
            || self.find_candidates(w, role).into(),
        )
    }

    /// [`Script::candidates`]'s search.
    fn find_candidates(&self, w: &World, role: Role) -> Vec<TypeRef> {
        let mut v: Vec<TypeRef> = all_types(w)
            .into_iter()
            // design: own AI (#6): a type at its limit is no candidate, so the next one is tried; spec: S-0407 claims 9 and 13 (at limit: refused when the order is issued)
            .filter(|&t| self.allowed(w, t, role) && self.buildable(w, t) && !self.at_limit(w, t))
            .collect();
        v.sort_by_key(|&t| (production::cost_field(w, t), t.kind as u8, t.index));
        v
    }

    /// The cost of the cheapest army type the house can build now (0 with
    /// none).
    fn cheapest_army(&self, w: &World) -> i32 {
        self.candidates(w, Role::Army)
            .first()
            .map_or(0, |&t| production::cost_field(w, t))
    }

    /// Single-pass summary of the house's owned objects, kept for the rest of
    /// a think.
    pub(crate) fn own_summary(&self, w: &World) -> Arc<OwnSummary> {
        self.placed.keep(
            |m| &mut m.own_summary,
            || {
                let memo = self.placed.0.borrow();
                let supplied = match memo.as_ref().and_then(|k| k.own.as_ref()) {
                    Some(OwnList::Owned(ids)) => Some(ids.as_ref()),
                    _ => None,
                };
                Arc::new(OwnSummary::build(w, self.house, supplied))
            },
        )
    }

    /// Cached [`crate::power::plant_output`] for the house.
    pub(crate) fn plant_output(&self, w: &World) -> i32 {
        self.own_summary(w).plant_output
    }

    /// Cached [`crate::power::short`] for the house.
    pub(crate) fn power_short(&self, w: &World) -> bool {
        crate::power::short_with(w, self.house, self.plant_output(w))
    }

    /// Cached [`crate::power::short_after`] for the house.
    pub(crate) fn power_short_after(&self, w: &World, t: TypeRef) -> bool {
        crate::power::short_after_with(w, self.house, self.plant_output(w), t)
    }

    /// The house's living objects on the map, in object order; one scan a
    /// think, the list kept for the rest of it (design: own AI, #53 and
    /// #59: the world does not change while a brain thinks).
    pub(crate) fn own(&self, w: &World) -> OwnList {
        self.placed
            .keep(|m| &mut m.own, || OwnList::Owned(self.scan_own(w).into()))
    }

    /// Living on-map objects from the world, independent of any seat override.
    pub(crate) fn world_own(&self, w: &World) -> OwnList {
        self.tick_roster()
            .and_then(|roster| roster.own_list(self.house))
            .unwrap_or_else(|| OwnList::Owned(self.scan_own(w).into()))
    }

    /// [`Script::own`]'s scan.
    fn scan_own(&self, w: &World) -> Vec<ObjectId> {
        w.objects
            .values()
            .filter(|o| o.owner == Some(self.house) && counts_as_own(o))
            .map(|o| o.id)
            .collect()
    }

    /// The house's deployed slave miners and other buildings with slaves
    /// (S-0402 claim 19): economy, like its harvesters.
    pub(crate) fn slave_buildings(&self, w: &World) -> Vec<ObjectId> {
        self.own(w)
            .iter()
            .copied()
            .filter(|&id| {
                w.obj(id).is_some_and(|o| o.kind == Kind::Building) && slaves::is_master(w, id)
            })
            .collect()
    }

    /// Whether the house has a refinery for the plan: a refinery building,
    /// or a slave miner on the move, which acts as its slaves' refinery
    /// whether it is a vehicle or deployed (S-0402 claim 14). A person
    /// whose slave miners have packed up to move on does not build another
    /// refinery for that.
    pub(crate) fn has_refinery(&self, w: &World) -> bool {
        // spec: S-0402 claim 14 (a slave miner acts as its slaves' refinery as a vehicle too)
        !self.of_role(w, Role::Refinery).is_empty()
            || self.own(w).iter().any(|&id| {
                w.obj(id)
                    .is_some_and(|o| is_slave_miner(w, tech::type_of(o)))
            })
    }

    /// The nearest explored cell to `from` that holds a resource, the first
    /// in cell order on equal distance: where a person sends a slave miner.
    fn field_cell(&self, w: &World, from: CellXY) -> Option<CellXY> {
        self.explored_ore(w)
            .iter()
            .filter(|&&(_, usable)| usable)
            .map(|&(c, _)| c)
            .min_by_key(|&c| (dist2(c, from), c.y, c.x))
    }

    /// The explored cells of the map that hold a resource, in cell order,
    /// each with whether it is usable ([`World`]'s `cells.usable`); one scan
    /// a think, the list kept for the rest of it (design: own AI, #58: the
    /// field questions of a think each scanned the whole map). Also populates
    /// `knows_field`.
    fn explored_ore(&self, w: &World) -> Arc<[(CellXY, bool)]> {
        let ore = self.placed.keep(
            |m| &mut m.ore,
            || {
                w.cells
                    .grid
                    .iter()
                    // spec: S-0401 claim 1 (the overlay determines resource presence)
                    .filter(|&(c, cell)| {
                        cell.overlay != glasnost_map::NO_OVERLAY
                            && resource::tiberium_of_overlay(w, cell.overlay).is_some()
                            && shroud::explored(w, self.house, c)
                    })
                    .map(|(c, _)| (c, w.cells.usable(c)))
                    .collect()
            },
        );
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            m.knows_field = Some(!ore.is_empty());
        }
        ore
    }

    /// The house's objects on the map that play `role`. A slave with a
    /// master (S-0402 claim 14) works for its master and is never army, even
    /// when its type is armed.
    /// The list is kept for the rest of a think (design: own AI, #53 and
    /// #59).
    pub(crate) fn of_role(&self, w: &World, role: Role) -> Arc<[ObjectId]> {
        self.placed
            .keep_by(|m| &mut m.roles, role, || self.find_of_role(w, role).into())
    }

    /// [`Script::of_role`]'s search.
    fn find_of_role(&self, w: &World, role: Role) -> Vec<ObjectId> {
        self.own(w)
            .iter()
            .copied()
            .filter(|&id| {
                w.obj(id).is_some_and(|o| {
                    let t = tech::type_of(o);
                    self.allowed(w, t, role)
                        || (role == Role::Army && plays(w, t, role) && paratrooper(w, t))
                })
                    && !(role == Role::Army && slaves::is_slave(w, id))
                    // A person orders only what they can select.
                    && (matches!(role, Role::Yard | Role::Power | Role::Refinery | Role::Factory(_))
                        || targeting::selectable(w, id))
            })
            .collect()
    }

    /// The house's home: the cell of its construction yard. Once known it
    /// is kept from think to think: it stays while a yard stands on it,
    /// and while the house has no yard (a lost yard does not move it to
    /// the house's oldest unit, wherever that stands); when the yard there
    /// is gone and the house has another, it moves to the yard nearest it
    /// (a captured enemy yard with a lower object number does not move it
    /// into the enemy base while the house's own yard stands). Before it
    /// is known: the house's first yard, else its first building, else its
    /// first object.
    pub(crate) fn home(&self, w: &World) -> Option<CellXY> {
        self.placed.keep(|m| &mut m.home, || self.find_home(w))
    }

    /// [`Script::home`]'s search.
    // design: own AI (#12): home was the house's first yard by object number, else its first object
    fn find_home(&self, w: &World) -> Option<CellXY> {
        self.find_home_in(w, &self.own(w))
    }

    fn find_home_in(&self, w: &World, own: &[ObjectId]) -> Option<CellXY> {
        let yards: Vec<CellXY> = own
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| is_yard(w, o))
            .map(|o| o.pos.cell())
            .collect();
        if let Some(h) = self.home_cell {
            if yards.is_empty() || yards.contains(&h) {
                return Some(h);
            }
            return yards
                .iter()
                .copied()
                .min_by_key(|&c| (dist2(c, h), c.y, c.x));
        }
        yards.first().copied().or_else(|| {
            own.iter()
                .filter_map(|&id| w.obj(id))
                .find(|o| o.kind == Kind::Building)
                .or_else(|| own.first().and_then(|&id| w.obj(id)))
                .map(|o| o.pos.cell())
        })
    }

    /// Keeps the house's home for the next thinks ([`Script::home`]).
    fn keep_home(&mut self, w: &World) {
        self.home_cell = self.home(w);
    }

    /// The enemy start cells (the map's start waypoints of the other
    /// players: lobby knowledge), in visiting order, less those where an
    /// ally's base stands ([`Script::ally_base_at`]). Read at every think,
    /// so an alliance made during the game counts from then on.
    pub(crate) fn enemy_starts(&self, w: &World) -> Arc<[CellXY]> {
        self.placed.keep(
            |m| &mut m.enemy_starts,
            || {
                let me = &w.houses[usize::from(self.house.0)];
                if !me.allies.iter().any(|&h| h != self.house) {
                    return Arc::from(self.targets.as_slice());
                }
                self.targets
                    .iter()
                    .copied()
                    .filter(|&c| !self.ally_base_at(w, c))
                    .collect()
            },
        )
    }

    /// Whether a building of a player house that this house allies (not
    /// itself) stands within [`ALLY_BASE`] cells of start cell `c`: that
    /// start is an ally's base, and a person sends no wave there. Allies
    /// share their sight (S-0409 claim 2), so the house sees the building;
    /// the alliance is this house's view of it (S-0414 claim 12: an
    /// alliance is one-way), as the sim's targeting reads it (S-0309
    /// claim 18).
    pub(crate) fn ally_base_at(&self, w: &World, c: CellXY) -> bool {
        let me = &w.houses[usize::from(self.house.0)];
        let r = i64::from(ALLY_BASE) * i64::from(ALLY_BASE);
        w.objects.non_terrain_values().any(|o| {
            o.on_map
                && o.kind == Kind::Building
                && o.owner.is_some_and(|h| {
                    h != self.house
                        && me.allied_with(h)
                        && w.houses
                            .get(usize::from(h.0))
                            .is_some_and(|x| x.role == glasnost_sim::world::HouseRole::Player)
                })
                && dist2(o.pos.cell(), c) <= r
                && shroud::explored(w, self.house, o.pos.cell())
        })
    }

    /// Where the next wave would go, without choosing it: the seen enemy
    /// nearest home, else the next enemy start cell.
    pub(crate) fn attack_goal(&self, w: &World) -> Option<CellXY> {
        let home = self.home(w)?;
        let seen = self.seen_enemies(w);
        seen.iter()
            .copied()
            .min_by_key(|&(e, c)| (dist2(c, home), e))
            .map(|(_, c)| c)
            .or_else(|| self.next_start(w, &seen))
    }

    /// The enemy start cell waves go to while they see no enemy: the
    /// nearest start that may still hold an enemy base, one the house has
    /// not explored or where it sees an enemy building within
    /// [`ALLY_BASE`] cells; with none, `None`: the house knows of no enemy
    /// base. A person takes on one enemy base at a time, the nearest, and
    /// moves on once it is gone (M8 step A4 round 8, the lead's note 52:
    /// each wave went to the next start in turn, so in a game of three or
    /// more the waves were spread over every enemy).
    fn next_start(&self, w: &World, seen: &[(ObjectId, CellXY)]) -> Option<CellXY> {
        // design: own AI (#27): a start seen empty (explored, S-0409 claims 9 and 19, with no enemy building seen by it) is no goal; with every start so, the ferry, the rally points and the teleport's landing aim at none, where they aimed at the starts in turn
        self.enemy_starts(w)
            .iter()
            .copied()
            .find(|&c| !self.cleared(w, c, seen))
    }

    /// Whether start cell `c` holds no enemy base the house knows of: it has
    /// explored the cell and sees no enemy building within [`ALLY_BASE`]
    /// cells of it.
    fn cleared(&self, w: &World, c: CellXY, seen: &[(ObjectId, CellXY)]) -> bool {
        let r = i64::from(ALLY_BASE) * i64::from(ALLY_BASE);
        shroud::explored(w, self.house, c)
            && !seen.iter().any(|&(e, at)| {
                dist2(at, c) <= r && w.obj(e).is_some_and(|o| o.kind == Kind::Building)
            })
    }

    /// Where a ferry would go, without choosing it: the seen enemy
    /// building nearest home, else the next enemy start cell, else the
    /// seen enemy of any kind nearest home. A person
    /// ferries infantry to the enemy's base, not to a unit that flies or
    /// stands where no one walks.
    pub(crate) fn base_goal(&self, w: &World) -> Option<CellXY> {
        self.base_goal_for(w, None)
    }

    /// [`Script::base_goal`] for units of movement zone `zone`: only a
    /// building whose cell lies in a reach region of that zone (S-0212
    /// claim 4) counts, so that a naval yard on the water, which no one
    /// walks to, does not make every infantry unit seem to need a ferry.
    pub(crate) fn base_goal_for(&self, w: &World, zone: Option<MovementZone>) -> Option<CellXY> {
        let home = self.home(w)?;
        let seen = self.seen_enemies(w);
        let nearest = |buildings: bool| {
            seen.iter()
                .copied()
                .filter(|&(e, _)| !buildings || w.obj(e).is_some_and(|o| o.kind == Kind::Building))
                // design: own AI (#9): the goal is a building the zone's units can stand by
                .filter(|&(_, c)| {
                    zone.is_none_or(|z| matches!(regions::reach_in(w, c, z), Reach::Region(_)))
                })
                .min_by_key(|&(e, c)| (dist2(c, home), e))
                .map(|(_, c)| c)
        };
        // design: own AI (#27): with every start seen empty of buildings, the seen enemy nearest home that the zone's units can stand by (an enemy base vehicle not yet deployed), and with none, no goal
        nearest(true)
            .or_else(|| self.next_start(w, &seen))
            .or_else(|| nearest(false))
    }

    /// Whether the line of `t` holds an item or a queue.
    pub(crate) fn busy(&self, w: &World, t: TypeRef) -> bool {
        production::line_of(w, self.house, t)
            .is_some_and(|l| l.item.is_some() || !l.queue.is_empty())
    }

    /// Whether the line of `t` holds `t`, as its item or in its queue.
    pub(crate) fn in_line(&self, w: &World, t: TypeRef) -> bool {
        production::line_of(w, self.house, t)
            .is_some_and(|l| l.item.as_ref().is_some_and(|i| i.t == t) || l.queue.contains(&t))
    }

    /// Whether a build order for `t` would start it or join its line's
    /// queue: the line is idle, or its queue is below the limit (S-0404
    /// claim 3, the queue limit counts queued types).
    pub(crate) fn queue_room(&self, w: &World, t: TypeRef) -> bool {
        // spec: S-0404 claim 3 (the queue limit counts queued types)
        let max = w.rules().econ.production.max_queued;
        production::line_of(w, self.house, t)
            .is_none_or(|l| l.item.is_none() || (l.queue.len() as i32) < max)
    }

    /// Orders a build of the cheapest type the house can build for `role`
    /// when its line is free; returns the type ordered.
    fn build(&self, w: &World, role: Role, out: &mut Vec<Order>) -> Option<TypeRef> {
        let t = self
            .candidates(w, role)
            .iter()
            .copied()
            .find(|&t| self.placeable(w, t))?;
        self.order_build(w, t, out)
    }

    /// Orders a build of `t` when its line is free.
    fn order_build(&self, w: &World, t: TypeRef, out: &mut Vec<Order>) -> Option<TypeRef> {
        if self.busy(w, t) {
            return None;
        }
        out.push(Order::Build { what: t });
        Some(t)
    }

    /// Whether `t` is not a building or the spiral has a cell for it now,
    /// so that a finished building never waits on its line for a cell.
    fn placeable(&self, w: &World, t: TypeRef) -> bool {
        t.kind != Kind::Building || self.place_cell(w, t).is_some()
    }

    /// The building types that meet prerequisite entry `p` (S-0407
    /// claim 8): the building itself or a member of the group.
    fn meeting(w: &World, p: tech::Prereq) -> Vec<u32> {
        match p {
            tech::Prereq::Building(i) => vec![i],
            tech::Prereq::Group(g) => w.rules().econ.tech.groups[g as usize].clone(),
            tech::Prereq::Upgrade(_) | tech::Prereq::Unmet => Vec::new(),
        }
    }

    /// The factory building types that could make `t`: of its kind, naval
    /// for a naval vehicle (S-0404 Terms).
    fn factories_for(w: &World, t: TypeRef) -> Vec<u32> {
        let naval = t.kind == Kind::Vehicle && production::naval(w, t);
        w.rules()
            .buildings
            .iter()
            .enumerate()
            .filter(|(_, b)| b.factory.is_some_and(|f| f.kind() == t.kind) && b.naval == naval)
            .map(|(i, _)| i as u32)
            .collect()
    }

    /// A building the house can build and place now that clears a blocker
    /// of `t`, looking `depth` buildings deeper when the one that clears it
    /// is blocked itself; `None` when `t` is not blocked, is refused for
    /// another reason (tech level, owner, side) or nothing clears it.
    pub(crate) fn unblocker(&self, w: &World, t: TypeRef, depth: u32) -> Option<TypeRef> {
        if let Some(found) = self.placed.unblocker(t, depth) {
            return found;
        }
        let found = self.search_unblocker(w, t, depth);
        self.placed.put_unblocker(t, depth, found);
        found
    }

    /// Share the simulation's counts only during an immutable think.
    /// Standalone queries keep their direct, short-circuiting scans.
    fn presence(&self, w: &World) -> Option<Arc<tech::Presence>> {
        self.placed.thinking().then(|| {
            self.placed.keep(
                |m| &mut m.presence,
                || Arc::new(tech::Presence::of(w, self.house)),
            )
        })
    }

    fn present_count(&self, w: &World, t: TypeRef) -> i32 {
        self.presence(w).map_or_else(
            || tech::present_count(w, self.house, t),
            |p| p.present_count(w, t),
        )
    }

    /// Whether the house can build `t` now ([`tech::buildable`]), the
    /// answer kept for the rest of a think.
    pub(crate) fn buildable(&self, w: &World, t: TypeRef) -> bool {
        if let Some(yes) = self.placed.buildable(t) {
            return yes;
        }
        let yes = self
            .presence(w)
            .map_or_else(|| tech::buildable(w, self.house, t), |p| p.buildable(w, t));
        self.placed.put_buildable(t, yes);
        yes
    }

    /// [`crate::startable`] for the house, reusing cached `buildable`,
    /// `at_limit`, and [`OwnSummary::switched_on_factories`] instead of
    /// re-running `sidebar::legal -> tech::answer` or scanning `w.objects`;
    /// the answer is kept for the rest of a think (design: own AI, #60).
    pub(crate) fn startable(&self, w: &World, t: TypeRef) -> bool {
        self.placed.keep_by(
            |m| &mut m.startable,
            t,
            || {
                // spec: S-0407 claim 13 (a build order names a type offered to the house)
                if !tech::offered(w, self.house, t) {
                    return false;
                }
                let line = production::line_of(w, self.house, t);
                // spec: S-0411 claim 4 Legality (resuming a held item is exempt from limit and busy-line tests)
                let resuming = line
                    .and_then(|l| l.item.as_ref())
                    .is_some_and(|i| i.t == t && i.hold != production::Hold::None && !i.done());
                let is_building_line = matches!(
                    production::line_kind(w, t),
                    Some(production::LineKind::Building | production::LineKind::Defence)
                );
                // spec: S-0411 claim 6 (a building or defence line with an item takes no starting/queuing order)
                if !resuming && is_building_line && line.is_some_and(|l| l.item.is_some()) {
                    return false;
                }
                if !self.buildable(w, t) {
                    return false;
                }
                // `self.buildable(w, t)` guarantees `tech::answer != Answer::Refused`, so
                // `sidebar::legal`'s stale-offer check passes without re-running `tech::answer`.
                if !resuming && self.at_limit(w, t) {
                    return false;
                }
                // spec: S-0404 Terms and claim 3 (type eligibility and available dock)
                self.own_summary(w)
                    .switched_on_factories
                    .iter()
                    .any(|&id| w.obj(id).is_some_and(|b| tech::could_start(w, b, t)))
            },
        )
    }

    /// Whether a build order for `t` would be refused at issue now by its
    /// build limit or by claim 16's test, a full pad total for a dock-bound
    /// aircraft among them ([`tech::refused_at_issue`]), the answer kept for
    /// the rest of a think.
    fn at_limit(&self, w: &World, t: TypeRef) -> bool {
        if let Some(yes) = self.placed.limited(t) {
            return yes;
        }
        // spec: S-0407 claims 13 and 16 *At issue* (design: own AI, #426: a candidate the sidebar would refuse at issue is not chosen)
        let yes = self.presence(w).map_or_else(
            || tech::refused_at_issue(w, self.house, t),
            |p| p.refused_at_issue(w, t),
        );
        self.placed.put_limited(t, yes);
        yes
    }

    /// [`Script::unblocker`]'s search.
    fn search_unblocker(&self, w: &World, t: TypeRef, depth: u32) -> Option<TypeRef> {
        if self.buildable(w, t) {
            return None;
        }
        let blockers = self.presence(w).map_or_else(
            || tech::unmet_prerequisites(w, self.house, t),
            |p| p.unmet_prerequisites(w, t),
        )?;
        let mut options: Vec<Vec<u32>> =
            blockers.into_iter().map(|p| Self::meeting(w, p)).collect();
        // design: own AI (#49): a blocker that no building clears (an
        // upgrade or an unknown name, S-0407 claim 8 (d)) keeps the type
        // blocked whatever is built for the others, so none is climbed for it
        if options.iter().any(Vec::is_empty) {
            return None;
        }
        if options.is_empty() {
            // Every prerequisite is met: a factory of its kind may be
            // missing. A factory type the house already has does not help
            // (the type is refused for another reason, such as its build
            // limit or the factory's owner countries), so only the others
            // are tried.
            let missing: Vec<u32> = Self::factories_for(w, t)
                .into_iter()
                .filter(|&index| {
                    let b = TypeRef {
                        kind: Kind::Building,
                        index,
                    };
                    self.present_count(w, b) == 0
                })
                .collect();
            options.push(missing);
        }
        for list in options {
            let mut list: Vec<TypeRef> = list
                .into_iter()
                .map(|index| TypeRef {
                    kind: Kind::Building,
                    index,
                })
                .collect();
            list.sort_by_key(|&b| (production::cost_field(w, b), b.index));
            for b in list {
                if self.buildable(w, b) {
                    if self.placeable(w, b) {
                        return Some(b);
                    }
                } else if depth > 0
                    && let Some(x) = self.unblocker(w, b, depth - 1)
                {
                    return Some(x);
                }
            }
        }
        None
    }

    /// The next building of the tech climb: the cheapest building that
    /// clears a blocker of an army type the house cannot build yet (skipping
    /// naval buildings while [`Script::skip_navy`] is active for the think).
    pub(crate) fn climb(&self, w: &World) -> Option<TypeRef> {
        if self.skip_navy_active() {
            self.climb_excluding(w, naval_building)
        } else {
            self.climb_excluding(w, |_, _| false)
        }
    }

    /// Like [`Script::climb`], skipping candidate buildings for which `skip`
    /// returns true (e.g. naval yards or superweapon buildings on levels that
    /// forbid them), so dropping one never stalls the rest of the tech climb.
    pub(crate) fn climb_excluding(
        &self,
        w: &World,
        skip: impl Fn(&World, TypeRef) -> bool,
    ) -> Option<TypeRef> {
        all_types(w)
            .into_iter()
            .filter(|&t| self.allowed(w, t, Role::Army) && !self.buildable(w, t))
            .filter_map(|t| self.unblocker(w, t, CLIMB_DEPTH))
            .filter(|&b| !skip(w, b))
            .map(|b| (production::cost_field(w, b), b.index, b))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|(_, _, b)| b)
            // design: own AI (#40): the cheapest with a cell now, so that a building no cell takes is not ordered again after its cancel
            .find(|&b| self.placeable(w, b))
    }

    /// Every building the tech climb could ever give
    /// ([`Script::unblocker`]): a building that meets a prerequisite entry
    /// of some type, or a factory. The rules alone decide the list, so it
    /// holds every answer of the climb whatever the house has.
    fn climbable(w: &World) -> BTreeSet<TypeRef> {
        let tech = &w.rules().econ.tech;
        let factories = w
            .rules()
            .buildings
            .iter()
            .enumerate()
            .filter(|(_, b)| b.factory.is_some())
            .map(|(i, _)| i as u32);
        all_types(w)
            .into_iter()
            .filter_map(|x| tech.of(x))
            .flat_map(|f| f.prereq.iter().flat_map(|&p| Self::meeting(w, p)))
            .chain(factories)
            .map(|index| TypeRef {
                kind: Kind::Building,
                index,
            })
            .collect()
    }

    /// Whether the line of every building the base walk or the tech climb
    /// could give ([`Script::candidates`] for power, [`Script::climbable`])
    /// is busy: then [`Script::order_build`] orders none of them, whichever
    /// the searches would find (our own tooling for speed, #52: the searches
    /// ran every think while a building was in production and their answer
    /// was thrown away).
    fn climb_lines_busy(&self, w: &World) -> bool {
        if !self
            .candidates(w, Role::Power)
            .iter()
            .copied()
            .all(|t| self.busy(w, t))
        {
            return false;
        }
        let mut cache = self.climb_lines.0.borrow_mut();
        let needs_init = match cache.as_ref() {
            Some((rules, _)) => !std::ptr::eq(rules.as_ref(), w.rules()),
            None => true,
        };
        if needs_init {
            let mut kinds: Vec<Option<production::LineKind>> = Vec::new();
            for t in Self::climbable(w) {
                let lk = production::line_kind(w, t);
                if !kinds.contains(&lk) {
                    kinds.push(lk);
                }
            }
            *cache = Some((w.rules_arc(), kinds));
        }
        let (_, kinds) = cache.as_ref().expect("just populated");
        kinds.iter().all(|&lk| {
            lk.and_then(|k| {
                w.econ
                    .lines
                    .lines
                    .iter()
                    .find(|l| l.house == self.house && l.kind == k)
            })
            .is_some_and(|l| l.item.is_some() || !l.queue.is_empty())
        })
    }

    /// The credits the house earned over the last whole window of
    /// [`INCOME_WINDOW`] ticks; none before one has passed since the watch
    /// began.
    pub(crate) fn income(&self) -> Option<i64> {
        self.watch.income
    }

    /// Adds what the house earned since the last think to the watch, as a
    /// person reads it off the credits counter and the sidebar: the change
    /// of its credits plus what its lines paid meanwhile (S-0404 claim 4:
    /// each step is paid from the credits). A line item's payment is the
    /// fall of its balance owed since the last think (its start price less
    /// the balance for an item started since); an item gone from the lines
    /// paid the rest of its balance when its object is still there (done
    /// and released or placed), and was cancelled, its payments refunded
    /// (S-0404 claim 6, at an unchanged price), when not. An own object made
    /// since the last think and no longer on a line was started and done in
    /// between, and paid its whole start price. The refund of a building
    /// seen in its sale at the last think and gone now is no income
    /// (#50). A fall of the
    /// credits that no payment explains (a drain, S-0608) is no income.
    /// Every [`INCOME_WINDOW`] ticks the window's sum becomes
    /// [`Script::income`]. M8 step B5: a house that kept every harvester it
    /// wanted bought a yard vehicle on a mined-out map with an income of
    /// 275 to 600 credits per 1 500 ticks, and it stood on its line to the
    /// end of the game.
    fn watch_income(&mut self, w: &World) {
        let credits = w.houses[usize::from(self.house.0)].credits;
        let now: BTreeMap<ObjectId, (i32, i32)> = w
            .econ
            .lines
            .lines
            .iter()
            .filter(|l| l.house == self.house)
            .filter_map(|l| l.item.as_ref())
            .map(|i| (i.object, (i.owed, i.start_price)))
            .collect();
        let mut paid: i64 = now
            .iter()
            .map(|(id, &(owed, start))| {
                let before = self.watch.owed.get(id).map_or(start, |&(b, _)| b);
                i64::from(before) - i64::from(owed)
            })
            .sum();
        for (id, &(owed, start)) in &self.watch.owed {
            if now.contains_key(id) {
                continue;
            }
            paid += if w.obj(*id).is_some() {
                i64::from(owed)
            } else {
                -(i64::from(start) - i64::from(owed))
            };
        }
        // design: own AI (#50): an item started and done between two thinks
        // (an own object made since the last think, with a start price and
        // no longer on a line) paid its whole start price meanwhile (S-0404
        // claims 2 and 4).
        if let Some(first) = self.watch.next_id {
            paid += w
                .objects
                .range(ObjectId(first)..)
                .filter(|(id, o)| o.owner == Some(self.house) && !now.contains_key(id))
                .filter_map(|(_, o)| o.econ.start_price)
                .map(i64::from)
                .sum::<i64>();
        }
        // design: own AI (#50): the refund of a building the house sold
        // (S-0408 claim 1, paid when the build-down ends and the building
        // goes, S-0408 claims 6 and 17) is no income. A building seen in
        // its sale at a think and gone at the next paid it; one sold
        // whole between two thinks, or an upgrade sold off (claim 5), is
        // not seen.
        let refunds: i64 = self
            .watch
            .sales
            .iter()
            .filter(|&(id, _)| w.obj(*id).is_none_or(|o| o.owner != Some(self.house)))
            .map(|(_, &r)| i64::from(r))
            .sum();
        self.watch.sales = self
            .own_summary(w)
            .selling_buildings
            .iter()
            .filter_map(|&id| w.obj(id))
            .map(|o| (o.id, sell::refund(w, self.house, tech::type_of(o))))
            .collect();
        self.watch.next_id = Some(w.next_id);
        let gained = i64::from(credits) - i64::from(self.watch.credits) + paid - refunds;
        self.watch.earned += gained.max(0);
        self.watch.owed = now;
        // A window ends at each multiple of INCOME_WINDOW; the watch reads it at the first think at or after it (thinks come every THINK_PERIOD ticks, at the house's phase).
        if (w.tick - THINK_PERIOD).div_euclid(INCOME_WINDOW) != w.tick.div_euclid(INCOME_WINDOW) {
            if let Some(mark) = self.watch.mark {
                self.watch.income = Some(self.watch.earned - mark);
            }
            self.watch.mark = Some(self.watch.earned);
        }
    }

    /// Updates the economy watch and, when the house is broke (no income:
    /// no credits earned and no change in what its harvesters and its slaves
    /// on the map carry, for [`BROKE_PATIENCE`] ticks; and too few credits
    /// for its cheapest army unit), sells one building, as a person in its seat would, the
    /// costliest first (S-0408 claims 1 and 3: the refund goes to its
    /// credits; only a sellable building is chosen). It keeps one factory
    /// per kind while it has anything else to sell; a house with nothing
    /// left to fight with and nothing else to sell sells those too, which
    /// ends its part in the game.
    fn sell_when_broke(&mut self, w: &World, out: &mut Vec<Order>) {
        let t = w.tick;
        let credits = w.houses[usize::from(self.house.0)].credits;
        let loads: i64 = self
            .of_role(w, Role::Harvester)
            .iter()
            .filter_map(|&id| w.obj(id)?.econ.harvest.as_ref())
            .map(|h| h.load.iter().map(|&b| i64::from(b)).sum::<i64>())
            .sum::<i64>()
            + self
                .own(w)
                .iter()
                .filter_map(|&id| w.obj(id)?.econ.slave.as_ref())
                .map(|s| s.load.iter().map(|&b| i64::from(b)).sum::<i64>())
                .sum::<i64>();
        let refund = self.watch.last_sale.is_some_and(|s| t - s < SALE_WINDOW);
        let income = loads != self.watch.loads || (credits > self.watch.credits && !refund);
        self.watch.credits = credits;
        self.watch.loads = loads;
        if income {
            self.watch.stall_since = None;
            self.watch.selling = false;
            return;
        }
        let since = *self.watch.stall_since.get_or_insert(t);
        // Broke: too few credits for anything the house can build now.
        // design: own AI (#60): asked last, as the patience and the refund
        // decide alone most thinks (the test reads every type's tech).
        // design: own AI (#60): the price before the tech tree, as most
        // types cost more than a broke house holds.
        let affordable = || {
            all_types(w)
                .into_iter()
                .filter(|&a| credits >= production::cost_field(w, a))
                .any(|a| self.buildable(w, a))
        };
        if t - since < BROKE_PATIENCE || refund || affordable() {
            return;
        }
        self.watch.selling = true;
        let army = !self.of_role(w, Role::Army).is_empty();
        // design: while its harvesters wait for a lost refinery the house
        // keeps the construction yard that builds one, and sells the rest
        // first to pay for it (M8 step B8: in the quick lane a house sold
        // its yard first, the costliest building, and its two miners stood
        // for the rest of the game).
        let rebuilding = self.refinery_lost(w).is_some();
        // design: one factory per kind is kept while anything else is left
        // to sell, army or none: a house with no army and no money sells
        // its other buildings first to fund one, and sells out (which ends
        // its part in the game) only once the kept buildings are all it
        // has and it still cannot pay for a unit (M8 step A4 round 9b: a
        // house with no army sold its costliest building first, often its
        // war factory, and so the means to build the army its refunds paid
        // for). With an army the kept buildings are never sold.
        let keep = |id: ObjectId| {
            let Some(o) = w.obj(id) else { return true };
            (rebuilding && is_yard(w, o))
                || FACTORIES.iter().any(|&k| {
                    self.allowed(w, tech::type_of(o), Role::Factory(k))
                        && self.of_role(w, Role::Factory(k)).first() == Some(&id)
                })
        };
        let sellable: Vec<ObjectId> = self
            .own(w)
            .iter()
            .copied()
            .filter(|&id| w.obj(id).is_some_and(|o| o.econ.sale.is_none()) && sell::sellable(w, id))
            .collect();
        let costliest = |ids: &mut dyn Iterator<Item = ObjectId>| {
            ids.max_by_key(|&id| {
                let o = w.obj(id).expect("own object");
                (
                    production::cost_field(w, tech::type_of(o)),
                    std::cmp::Reverse(id),
                )
            })
        };
        let yard_kept = |id: ObjectId| rebuilding && w.obj(id).is_some_and(|o| is_yard(w, o));
        let sale = costliest(&mut sellable.iter().copied().filter(|&id| !keep(id))).or_else(|| {
            (!army)
                .then(|| costliest(&mut sellable.iter().copied().filter(|&id| !yard_kept(id))))
                .flatten()
        });
        if let Some(actor) = sale {
            // design: own AI (#50): its refund is no income at the think after it goes
            if let Some(o) = w.obj(actor) {
                let r = sell::refund(w, self.house, tech::type_of(o));
                self.watch.sales.insert(actor, r);
            }
            out.push(Order::Sell { actor });
            self.watch.last_sale = Some(t);
            self.watch.stall_since = Some(t);
        }
    }

    /// The harvesters the house keeps: the plan's count, and more while
    /// the explored resource around its refineries, slave miners,
    /// construction yards and home would keep them at work, one for every [`CELLS_PER_HARVESTER`]
    /// resource cells within [`FIELD_REACH`] cells, as a person adds
    /// harvesters to a large field. A person stops at twice the plan's
    /// count: more harvesters than that crowd the same fields and docks
    /// (M7b AI audit: two slave miners earned about a third of what two
    /// harvesters of the other sides earned on the same stock maps, and the
    /// house starved).
    /// The answer is kept for the rest of a think (design: own AI, #58).
    pub(crate) fn harvesters_wanted(&self, w: &World) -> usize {
        self.placed
            .keep(|m| &mut m.wanted, || self.find_harvesters_wanted(w))
    }

    /// [`Script::harvesters_wanted`]'s count.
    fn find_harvesters_wanted(&self, w: &World) -> usize {
        let mut centres = self.field_centres(w);
        centres.extend(self.home(w));
        // spec: S-0009 claim 2. A loaded home can be far outside the map.
        // Discard disks that cannot intersect the coordinate square before
        // either subtracting coordinates or adding local offsets.
        let bounds = -FIELD_REACH..=glasnost_map::geometry::MAX_COORDINATE + FIELD_REACH;
        centres.retain(|c| bounds.contains(&c.x) && bounds.contains(&c.y));
        centres.sort_unstable_by_key(|c| (c.y, c.x));
        centres.dedup();
        // nocite: design. Bound work per centre by the local search square.
        let side = (2 * FIELD_REACH + 1) as usize;
        let cached_ore = self
            .placed
            .0
            .borrow()
            .as_ref()
            .and_then(|m| m.ore.clone())
            .filter(|ore| ore.len() <= side * side);
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        let count = if centres.is_empty() {
            0
        } else if let Some(ore) = cached_ore {
            ore.iter()
                .filter(|&&(x, _)| centres.iter().any(|&c| dist2(x, c) <= reach))
                .count()
        } else if centres.len() == 1 {
            let c = centres[0];
            let mut found: usize = 0;
            for dy in -FIELD_REACH..=FIELD_REACH {
                for dx in -FIELD_REACH..=FIELD_REACH {
                    if dx * dx + dy * dy <= FIELD_REACH * FIELD_REACH {
                        let x = CellXY::new(c.x + dx, c.y + dy);
                        if resource::resource_at(w, x).is_some()
                            && shroud::explored(w, self.house, x)
                        {
                            found += 1;
                        }
                    }
                }
            }
            found
        } else {
            let mut cells = std::collections::BTreeSet::new();
            for c in centres {
                for dy in -FIELD_REACH..=FIELD_REACH {
                    for dx in -FIELD_REACH..=FIELD_REACH {
                        if dx * dx + dy * dy <= FIELD_REACH * FIELD_REACH {
                            let x = CellXY::new(c.x + dx, c.y + dy);
                            if resource::resource_at(w, x).is_some()
                                && shroud::explored(w, self.house, x)
                            {
                                cells.insert((x.y, x.x));
                            }
                        }
                    }
                }
            }
            cells.len()
        };
        let n = self.plan.harvesters as usize;
        if count == 0 && self.field_spent(w) {
            return 0;
        }
        let want = (count / CELLS_PER_HARVESTER).max(n);
        // A slave miner is its slaves' own refinery (S-0402 claim 14), so
        // nothing queues: a person buys one for every field its slaves can
        // work (M7b AI round 2: a Yuri house with two slave miners earned a
        // quarter of what its enemy's two harvesters did, beside fields
        // nobody worked).
        if self.slave_miners(w) {
            return want;
        }
        // A person stops at twice the plan's harvesters: more queue at the
        // refineries.
        want.min(2 * n) // nocite: tuning of our own opponent
    }

    /// The cells of the house's construction yards, refineries and slave
    /// miners: the centres of the fields it works.
    fn field_centres(&self, w: &World) -> Vec<CellXY> {
        self.own(w)
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| {
                slaves::is_master(w, o.id)
                    || is_yard(w, o)
                    || (o.kind == Kind::Building
                        && self.allowed(w, tech::type_of(o), Role::Refinery))
            })
            .map(|o| o.pos.cell())
            .collect()
    }

    /// The explored resource cell nearest home of a field the house does
    /// not work, nearer home than every enemy start cell, the first in
    /// cell order on equal distance: the far field a person sends a second
    /// yard to (a field in the enemy's half of the map is not one). A field
    /// is the explored resource cells joined by gaps of at most
    /// [`FIELD_GAP`] cells; the house works it when one of its cells lies
    /// within [`FIELD_REACH`] cells of one of the house's construction
    /// yards, refineries or slave miners (the field's edge grows away from
    /// them as the resource spreads).
    pub(crate) fn far_field(&self, w: &World) -> Option<CellXY> {
        self.fields(w).far
    }

    /// The far-field search of [`Self::far_field`] with its counts (the
    /// lane's expansion probe reads them).
    pub(crate) fn fields(&self, w: &World) -> Fields {
        let Some(home) = self.home(w) else {
            return Fields::default();
        };
        let centres = self.field_centres(w);
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        // The usable explored resource cells, in cell order.
        let ore: Vec<CellXY> = self
            .explored_ore(w)
            .iter()
            .filter(|&&(_, usable)| usable)
            .map(|&(c, _)| c)
            .collect();
        // design: own AI (#58): the fields are joined on a dense map of the
        // resource cells' bounding box (0 none, 1 a resource cell, 2 one of
        // a worked field) instead of ordered sets; the same cells join
        let x0 = ore.iter().map(|c| c.x).min().unwrap_or(0);
        let x1 = ore.iter().map(|c| c.x).max().unwrap_or(-1);
        let y0 = ore.iter().map(|c| c.y).min().unwrap_or(0);
        let y1 = ore.iter().map(|c| c.y).max().unwrap_or(-1);
        let wide = usize::try_from(x1 - x0 + 1).unwrap_or(0);
        let high = usize::try_from(y1 - y0 + 1).unwrap_or(0);
        let index = |c: CellXY| {
            ((x0..=x1).contains(&c.x) && (y0..=y1).contains(&c.y))
                .then(|| (c.y - y0) as usize * wide + (c.x - x0) as usize)
        };
        // The marks of the dense map.
        const NONE: u8 = 0; // nocite: a mark of our own search, not game behaviour
        const ORE: u8 = 1; // nocite: a mark of our own search, not game behaviour
        const WORKED: u8 = 2; // nocite: a mark of our own search, not game behaviour
        let mut state = vec![NONE; wide * high];
        let mut todo: Vec<CellXY> = Vec::new();
        for &c in &ore {
            let Some(i) = index(c) else { continue };
            if centres.iter().any(|&m| dist2(m, c) <= reach) {
                state[i] = WORKED;
                todo.push(c);
            } else {
                state[i] = ORE;
            }
        }
        while let Some(c) = todo.pop() {
            for dy in -FIELD_GAP - 1..=FIELD_GAP + 1 {
                for dx in -FIELD_GAP - 1..=FIELD_GAP + 1 {
                    let n = CellXY::new(c.x + dx, c.y + dy);
                    if let Some(i) = index(n)
                        && state[i] == ORE
                    {
                        state[i] = WORKED;
                        todo.push(n);
                    }
                }
            }
        }
        let worked = state.iter().filter(|&&s| s == WORKED).count();
        let enemy_starts = self.enemy_starts(w);
        let own_half: Vec<CellXY> = ore
            .iter()
            .copied()
            .filter(|&c| index(c).is_some_and(|i| state[i] == ORE))
            .filter(|&c| enemy_starts.iter().all(|&t| dist2(c, home) < dist2(c, t)))
            .collect();
        Fields {
            explored: ore.len(),
            worked,
            own_half: own_half.len(),
            far: own_half
                .into_iter()
                .min_by_key(|&c| (dist2(c, home), c.y, c.x)),
        }
    }

    /// Whether an explored cell of the map holds a resource for the house.
    fn knows_field(&self, w: &World) -> bool {
        if let Some(m) = self.placed.0.borrow_mut().as_mut() {
            if let Some(known) = m.knows_field {
                return known;
            }
            if let Some(ore) = m.ore.as_ref() {
                let known = !ore.is_empty();
                m.knows_field = Some(known);
                return known;
            }
        }
        self.placed.keep(
            |m| &mut m.knows_field,
            || {
                w.cells.grid.iter().any(|(c, cell)| {
                    // spec: S-0401 claim 1 (the overlay determines resource presence)
                    cell.overlay != glasnost_map::NO_OVERLAY
                        && resource::tiberium_of_overlay(w, cell.overlay).is_some()
                        && shroud::explored(w, self.house, c)
                })
            },
        )
    }

    /// Whether the fields the house has known are all mined out: it has
    /// known a resource cell (as of its last think) and no explored cell
    /// holds one now. A person does not buy harvesters for a map whose
    /// fields are all mined out, and then spends on the army (M7b AI round
    /// 2: a house kept wanting a lost slave miner on a map with no resource
    /// left, held its army for it and ended the game with 53 605 credits
    /// unspent at the tick limit). A house that has never seen a field is
    /// not told by this that there is none.
    pub(crate) fn field_spent(&self, w: &World) -> bool {
        self.watch.knew_field && !self.knows_field(w)
    }

    /// Whether the house's harvesters are slave miners (its first harvester
    /// candidate is one).
    pub(crate) fn slave_miners(&self, w: &World) -> bool {
        self.candidates(w, Role::Harvester)
            .first()
            .is_some_and(|&t| is_slave_miner(w, t))
    }

    /// The harvester count the house pays for before its army and before
    /// the other items on its lines: the plan's, or with slave miners
    /// every one it wants ([`Self::harvesters_wanted`]). M7b AI round 2: a
    /// Yuri house kept two slave miners, earned a quarter of its Allied
    /// enemy's income and bought the army while its third miner waited on
    /// its line for money.
    pub(crate) fn economy_target(&self, w: &World) -> usize {
        if self.slave_miners(w) {
            self.harvesters_wanted(w)
        } else {
            self.plan.harvesters as usize
        }
    }

    /// Whether the house keeps the plan's harvester count (deployed slave
    /// miners count), or wants none (a mined-out map, [`Self::field_spent`]):
    /// the condition for the extras of the base (superweapon buildings,
    /// sensors, defences of the brain's own).
    pub(crate) fn harvesters_kept(&self, w: &World) -> bool {
        self.of_role(w, Role::Harvester).len() + self.slave_buildings(w).len()
            >= self.plan.harvesters as usize
            || self.field_spent(w)
    }

    /// Whether the house keeps its [`Self::economy_target`], or wants no
    /// harvester (a mined-out map): while it does not, a harvester waiting
    /// on its line for money is paid first (`Brain::economy_first`).
    pub(crate) fn economy_kept(&self, w: &World) -> bool {
        self.of_role(w, Role::Harvester).len() + self.slave_buildings(w).len()
            >= self.economy_target(w)
            || self.field_spent(w)
    }

    /// The base role the plan builds next: the first missing role the
    /// house can build a type for now (a role it cannot build yet, such as
    /// a refinery that needs a factory first, does not hold up the others).
    /// Power is read off the plants without a blackout (`power::short`): a
    /// blackout is not answered with power plants.
    pub(crate) fn wanted_role(&self, w: &World) -> Option<Role> {
        self.base_role(w)
            .or_else(|| self.field_refinery(w).then_some(Role::Refinery))
    }

    /// Whether the role the plan builds next is the refinery by a new field
    /// ([`Script::field_refinery`]): no other base role is wanted (the
    /// lane's economy probe counts these spells, M8 step B9).
    pub(crate) fn wants_field_refinery(&self, w: &World) -> bool {
        self.base_role(w).is_none() && self.field_refinery(w)
    }

    /// [`Script::wanted_role`] without the refinery by a new field.
    fn base_role(&self, w: &World) -> Option<Role> {
        // design: a lost refinery its harvesters wait for comes before
        // power (M8 step B8): with no refinery the house has no income.
        if self.refinery_lost(w).is_some() {
            return Some(Role::Refinery);
        }
        let low_power = self.power_short(w) || self.of_role(w, Role::Power).is_empty();
        low_power
            .then_some(Role::Power)
            .into_iter()
            .chain((!self.has_refinery(w)).then_some(Role::Refinery))
            .chain(
                FACTORIES
                    .into_iter()
                    .map(Role::Factory)
                    .filter(|&f| self.of_role(w, f).is_empty()),
            )
            // design: own AI (#40): a role none of whose types has a cell now does not hold up the roles after it (`build` orders only a type with a cell)
            .find(|&r| {
                self.candidates(w, r)
                    .iter()
                    .copied()
                    .any(|t| self.placeable(w, t))
            })
    }

    /// The refinery type the house rebuilds before anything else, when it
    /// keeps harvesters (not slave miners, which are their slaves' own
    /// refinery, S-0402 claim 14) and owns no refinery (it lost them all,
    /// or, starting with a harvester, has built none yet): the cheapest
    /// refinery type it can build and place now. A harvester whose owner
    /// owns no refinery queues *guard* and stands (S-0402 claim 13), so the
    /// house earns nothing until one stands again; a person rebuilds it
    /// first, clearing the building line and holding the rest of the
    /// sidebar for it (`Brain::economy_first`), and keeps the construction
    /// yard while selling out (M8 step B8: in the quick lane a lost
    /// refinery waited behind a power plant on the building line at
    /// credits near 0, and the yard was sold). A house with no harvester
    /// left that sells out counts too, for a refinery type that comes with
    /// a free harvester (S-0404 claim 2, S-0402 claim 18): that refinery
    /// is its way back to an income.
    pub(crate) fn refinery_lost(&self, w: &World) -> Option<TypeRef> {
        if self.has_refinery(w) || self.slave_miners(w) {
            return None;
        }
        let harvesters = !self.of_role(w, Role::Harvester).is_empty();
        // design: a house selling out whose refinery and harvesters are
        // all gone rebuilds the refinery that brings a harvester, and keeps
        // the yard for it, as a person does (M8 step B10). Selling out
        // latches until the house earns again (`Script::sell_when_broke`),
        // and with no harvester that never came: such a house ordered
        // nothing and sold its yard first. A house that is not selling out
        // (the opening among them) keeps the plan's order.
        let brings_harvester = |t: TypeRef| {
            production::free_unit(w, t.index)
                .is_some_and(|f| role_of(w, f) == Some(Role::Harvester))
        };
        if !harvesters && !self.watch.selling {
            return None;
        }
        self.candidates(w, Role::Refinery)
            .iter()
            .copied()
            .find(|&t| {
                !keeps_slaves(w, t) && (harvesters || brings_harvester(t)) && self.placeable(w, t)
            })
    }

    /// The refinery type the plan orders for a new field
    /// ([`Script::field_refinery`]) when that is what it builds next: the
    /// cheapest one it can build and place now (`Script::build`'s pick).
    pub(crate) fn field_refinery_type(&self, w: &World) -> Option<TypeRef> {
        if !self.wants_field_refinery(w) {
            return None;
        }
        self.candidates(w, Role::Refinery)
            .iter()
            .copied()
            .find(|&t| !keeps_slaves(w, t) && self.placeable(w, t))
    }

    /// Whether the house builds a refinery beside a new field (M8 step
    /// B8): it keeps harvesters (not slave miners, S-0402 claim 14) and has
    /// a refinery, the explored resource within [`FIELD_REACH`] cells of
    /// its refineries would not keep one harvester at work (fewer than
    /// [`CELLS_PER_HARVESTER`] cells), the field of [`Script::ore_goal`]
    /// lies beyond that reach of every refinery, no refinery is on its
    /// lines, and a refinery type it can build both has a cell in the
    /// build spiral (`Script::placeable`) and fits with its foundation
    /// within that reach of the field. A person builds a refinery at the field his harvesters
    /// drive to once the one by his refinery runs dry (M8 step B8: in the
    /// quick lane on maps 2 and 8, with the refinery beside the home field,
    /// the Allied miners loaded a median of 15 to 34 cells from their only
    /// refinery once that field was mined down); one per field, since
    /// the new refinery puts that field within reach. A building that
    /// comes with a free unit gives the house a harvester with it (S-0402
    /// claim 18).
    pub(crate) fn field_refinery(&self, w: &World) -> bool {
        // design: own AI (#449, B11): at easy the house stays on the field by its base and builds no refinery by a new one (`stay_on_home_field`); a lost refinery is still rebuilt (`refinery_lost`)
        if self
            .placed
            .0
            .borrow()
            .as_ref()
            .is_some_and(|m| m.home_field_only)
        {
            return false;
        }
        self.placed
            .keep(|m| &mut m.field_refinery, || self.find_field_refinery(w))
    }

    /// [`Script::field_refinery`]'s search.
    fn find_field_refinery(&self, w: &World) -> bool {
        if self.slave_miners(w) || self.of_role(w, Role::Harvester).is_empty() {
            return false;
        }
        let refineries: Vec<CellXY> = self
            .of_role(w, Role::Refinery)
            .iter()
            .filter_map(|&id| w.obj(id))
            .map(|o| o.pos.cell())
            .collect();
        if refineries.is_empty() {
            return false;
        }
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        let cached_ore = self.placed.0.borrow().as_ref().and_then(|m| m.ore.clone());
        let has_enough = if let Some(ore) = cached_ore {
            ore.iter()
                .filter(|&&(c, usable)| usable && refineries.iter().any(|&r| dist2(r, c) <= reach))
                .nth(CELLS_PER_HARVESTER - 1)
                .is_some()
        } else {
            // Check only the local `FIELD_REACH` disk around refineries before
            // paying for a full-map `explored_ore` scan: stops after finding
            // `CELLS_PER_HARVESTER` usable explored resource cells.
            let mut found: Vec<CellXY> = Vec::with_capacity(CELLS_PER_HARVESTER);
            'outer: for &r in &refineries {
                for dy in -FIELD_REACH..=FIELD_REACH {
                    for dx in -FIELD_REACH..=FIELD_REACH {
                        if dx * dx + dy * dy <= FIELD_REACH * FIELD_REACH {
                            let x = CellXY::new(r.x + dx, r.y + dy);
                            if resource::resource_at(w, x).is_some()
                                && w.cells.usable(x)
                                && shroud::explored(w, self.house, x)
                                && !found.contains(&x)
                            {
                                found.push(x);
                                if found.len() >= CELLS_PER_HARVESTER {
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
            found.len() >= CELLS_PER_HARVESTER
        };
        if has_enough {
            return false;
        }
        let Some(goal) = self.ore_goal(w) else {
            return false;
        };
        let types: Vec<TypeRef> = self
            .candidates(w, Role::Refinery)
            .iter()
            .copied()
            .filter(|&t| !keeps_slaves(w, t))
            .collect();
        // design: the want holds only while the refinery could be ordered
        // and placed now (M8 step B9): `Script::build` orders a type only
        // when `Script::placeable` finds it a cell, so a refinery that fits
        // by the field but not in the build spiral was wanted with nothing
        // ever ordered, and the tech climb behind it waited. Read afresh at
        // every think, the want comes back when a cell opens, a new field
        // is explored or a harvester reaches one (`Script::ore_goal`).
        !refineries.iter().any(|&r| dist2(r, goal) <= reach)
            && !types.iter().any(|&t| self.in_line(w, t))
            && types.iter().any(|&t| {
                self.placeable(w, t) && self.refinery_site(w, t, goal, Some(reach)).is_some()
            })
    }

    /// The power plant the plan builds next: the cheapest power plant type
    /// the house can build and place now.
    pub(crate) fn plant_type(&self, w: &World) -> Option<TypeRef> {
        self.candidates(w, Role::Power)
            .iter()
            .copied()
            .find(|&t| self.placeable(w, t))
    }

    /// Deploy idle construction vehicles while the house has no yard.
    /// Leave a vehicle sent to a better deployment spot on its way.
    pub(crate) fn deploy_base(&self, w: &World, own: &[ObjectId], out: &mut Vec<Order>) {
        if own
            .iter()
            .any(|&id| w.obj(id).is_some_and(|o| is_yard(w, o)))
        {
            return;
        }
        for &id in own {
            let Some(o) = w.obj(id) else { continue };
            if o.kind == Kind::Vehicle
                && deploys_into_yard(w, o.kind, o.type_index)
                && idle(w, id)
                && !out.iter().any(|order| order.actor() == Some(id))
            {
                out.push(Order::Deploy { actor: id });
            }
        }
    }

    /// Keep existing harvesters working, independently of the build plan.
    pub(crate) fn send_harvesters(
        &self,
        w: &World,
        harvesters: &[ObjectId],
        has_refinery: bool,
        out: &mut Vec<Order>,
    ) {
        for &h in harvesters {
            let Some(o) = w.obj(h) else { continue };
            let resting = matches!(
                o.beh.current,
                None | Some(Behaviour::Guard) | Some(Behaviour::AreaGuard) | Some(Behaviour::Stop)
            );
            if is_slave_miner(w, tech::type_of(o)) {
                // A resting slave miner whose slaves are home is sent to
                // harvest at a field cell; it finds its site and deploys
                // there itself (S-0402 claim 22).
                if resting
                    && slaves::at_rest(w, h)
                    && let Some(c) = self.field_cell(w, o.pos.cell())
                {
                    out.push(Order::Behaviour {
                        actor: h,
                        behaviour: Behaviour::Harvest,
                        attack_move: false,
                        target: None,
                        dest: Some(Target::Cell(c)),
                    });
                }
            } else if has_refinery && (resting || idle(w, h) || stalled_unload(w, h)) {
                // A harvester that rests (whatever destination it kept), is
                // idle or stands stalled in *unload* is sent to harvest.
                out.push(Order::Behaviour {
                    actor: h,
                    behaviour: Behaviour::Harvest,
                    attack_move: false,
                    target: None,
                    dest: None,
                });
            }
        }
    }

    /// Rally-point clicks for the house's infantry factories that have
    /// none: on the cell `RALLY_AHEAD` cells beyond the foundation toward
    /// the attack goal (the click's own search picks the cell, S-0212
    /// table T5).
    fn rally_points(&self, w: &World, own: &[ObjectId], out: &mut Vec<Order>) {
        let goal = self.attack_goal(w);
        for &id in own {
            let Some(o) = w.obj(id) else { continue };
            let Some(b) = w.rules().buildings.get(o.type_index as usize) else {
                continue;
            };
            if o.kind != Kind::Building
                || o.guard_spot.is_some()
                || b.factory != Some(FactoryKind::Infantry)
            {
                continue;
            }
            let c = o.pos.cell();
            let (fw, fh) = o.foundation;
            // Per axis: beyond the side the goal lies on, the middle when the goal is level with the building (and beyond the far side with no goal).
            let toward = |lo: i32, n: i32, g: Option<i32>| match g {
                Some(g) if g < lo => lo - 1 - RALLY_AHEAD,
                Some(g) if g < lo + n => lo + n / 2, // nocite: the middle cell of the foundation side
                _ => lo + n + RALLY_AHEAD,
            };
            let at = CellXY::new(
                toward(c.x, fw, goal.map(|g| g.x)),
                toward(c.y, fh, goal.map(|g| g.y)),
            );
            let click = targeting::click(
                w,
                self.house,
                &[id],
                targeting::ClickOn::Cell(at),
                targeting::Modifiers::default(),
            );
            out.extend(
                click
                    .orders
                    .into_iter()
                    .filter(|o| matches!(o, Order::GuardSpot { .. })),
            );
        }
    }

    /// Whether the house is selling out (see [`Script::think`]).
    pub(crate) fn selling(&self) -> bool {
        self.watch.selling
    }

    /// The orders of one think.
    pub fn think(&mut self, w: &World) -> Vec<Order> {
        self.think_with(w, &mut ())
    }

    /// [`Script::think`], telling `p` which part of the plan runs (the
    /// tools' benchmark, `glasnost_sim::probe`, M8 C4 part 6); `p` reads
    /// nothing and changes nothing.
    pub fn think_with<P: Probe>(&mut self, w: &World, p: &mut P) -> Vec<Order> {
        let standalone = self.begin_think_if_idle();
        let out = self.think_kept(w, p);
        if standalone {
            self.end_think();
        }
        out
    }

    fn think_kept<P: Probe>(&mut self, w: &World, p: &mut P) -> Vec<Order> {
        let on = p.on();
        let mut mark = |part: &'static str| {
            if on {
                p.mark(Phase::Part(part));
            }
        };
        mark("ai:script:watch");
        self.keep_home(w);
        let mut out = Vec::new();
        let house = self.house;
        let own = self.own(w);
        if !self.watch.knew_field {
            self.watch.knew_field = self.knows_field(w);
        }
        self.watch_income(w);
        mark("ai:script:watch:sell");
        self.sell_when_broke(w, &mut out);
        let selling = self.watch.selling;

        mark("ai:script:deploy");
        // 1. Deploy the base unit.
        self.deploy_base(w, &own, &mut out);

        // 1b. A barracks without a rally point gets one, by a click on a
        // cell beyond it like a person's (S-0213 claim 20 (a)), so that its
        // infantry gather toward the attack goal (design). Without one a
        // released unit is only sent off the barracks to a cell next to it
        // (S-0417 claims 10 and 17).
        self.rally_points(w, &own, &mut out);

        mark("ai:script:buildings");
        // 2 and 3. Buildings: a done building is placed first; otherwise the
        // next wanted one is ordered.
        mark("ai:script:buildings:done");
        let placing = self.place_done(w, true, &mut out);
        if !placing && (!selling || self.refinery_lost(w).is_some()) {
            // design: a house selling out still rebuilds a lost refinery
            // its harvesters wait for (`Script::refinery_lost`, M8 step B8).
            mark("ai:script:buildings:wanted");
            let wanted = self.wanted_role(w);
            mark("ai:script:buildings:order");
            let walk = || {
                // The cheapest power plant with a cell toward the water.
                let goal = self.water_goal(w)?;
                self.candidates(w, Role::Power)
                    .iter()
                    .copied()
                    .find(|&t| self.place_toward(w, t, goal).is_some())
            };
            if let Some(role) = wanted {
                self.build(w, role, &mut out);
            } else if !selling && self.harvesters_kept(w) && !self.climb_lines_busy(w) {
                // design: own AI (#52): with every line a walk or climb
                // building could go on busy, the search's building would
                // not be ordered (`order_build`), so it is not searched for
                mark("ai:script:buildings:walk");
                let walked = walk();
                mark("ai:script:buildings:climb");
                if let Some(t) = walked.or_else(|| self.climb(w))
                    && self.order_build(w, t, &mut out).is_some()
                    && role_of(w, t).is_none()
                {
                    self.placed.set_climbed(t);
                }
            }
        }

        mark("ai:script:harvesters");
        // 4. Harvesters.
        let harvesters = self.of_role(w, Role::Harvester);
        let refineries = self.of_role(w, Role::Refinery);
        // Deployed slave miners count towards the harvesters kept.
        let economy = harvesters.len() + self.slave_buildings(w).len();
        self.send_harvesters(w, &harvesters, !refineries.is_empty(), &mut out);
        // A harvester is built once a refinery stands; a slave miner needs
        // none.
        let can_harvest = !refineries.is_empty()
            || self
                .candidates(w, Role::Harvester)
                .first()
                .is_some_and(|&t| is_slave_miner(w, t));
        let wanted = self.harvesters_wanted(w);
        if can_harvest && economy < wanted && !selling {
            self.build(w, Role::Harvester, &mut out);
        }

        mark("ai:script:army_types");
        // The army: one type round-robin per kind of factory, once the
        // plan's harvesters are kept (while a harvester can still be had:
        // a harvester type to build now, or a vehicle factory to build
        // while the house has none). Beyond the plan's count, up to every
        // slave miner the house wants (`economy_target`), the army waits
        // for the miner only while the house cannot pay for both beyond
        // what its running items still owe: a person with money builds the
        // army beside the extra miner.
        let vehicle_factory = Role::Factory(FactoryKind::Vehicle);
        let credits = w.houses[usize::from(house.0)].credits;
        let owed: i32 = w
            .econ
            .lines
            .lines
            .iter()
            .filter(|l| l.house == house)
            .filter_map(|l| l.item.as_ref())
            .filter(|i| !i.done() && i.hold == production::Hold::None)
            .map(|i| i.owed)
            .fold(0i32, i32::saturating_add);
        let harvester = self.candidates(w, Role::Harvester).first().copied();
        let rich = harvester.is_some_and(|t| {
            credits.saturating_sub(owed)
                >= production::cost_field(w, t).saturating_add(self.cheapest_army(w))
        });
        let short = economy < (self.plan.harvesters as usize).min(wanted)
            || (economy < self.economy_target(w).min(wanted) && !rich);
        let economy_first = !selling
            && short
            && (harvester.is_some()
                || (self.of_role(w, vehicle_factory).is_empty()
                    && !self.candidates(w, vehicle_factory).is_empty()));
        // Lifters are built by their own rule (`lifter::build_type`), not
        // in the round of army types.
        let army_types: Vec<TypeRef> = if economy_first {
            Vec::new()
        } else {
            self.candidates(w, Role::Army)
                .iter()
                .copied()
                .filter(|&t| !crate::lifter::lifter_type(w, t))
                .collect()
        };
        // Of the types whose line is free (a naval yard's and a war
        // factory's vehicles do not wait on each other), the one the house
        // has fewest of on the map, then the one it has built fewest of
        // (S-0407 claim 10's ever-built count), then the first from the
        // kind's counter on. A plain turn through a list that grows with
        // the tech tree reaches its later types too seldom in a short game,
        // and the two vehicle lines' picks moved one shared counter, so
        // some types were never built.
        let summary = self.own_summary(w);
        let living = |t: TypeRef| summary.on_map_live_counts.get(&t).copied().unwrap_or(0);
        // design: own AI (#449, B12): the types the house sends alone and
        // loses on use (`spent_alone`) are offered only while what it has
        // spent on them (S-0407 claim 10's ever-built counts at the types'
        // costs) is under a share of what it has spent on the rest of its
        // army, where a kind has another type to build. Ranked by what
        // stands on the map, such a type was first again at every free line
        // once used: in the paradrop-off normal mirror the second country
        // spent most of its army's credits on units that never joined a
        // wave.
        let (spent, fought) = w.houses[usize::from(house.0)]
            .econ
            .tech
            .ever_built
            .iter()
            .filter(|&(&t, _)| role_of(w, t) == Some(Role::Army))
            .fold((0i64, 0i64), |(s, f), (&t, &n)| {
                let c = i64::from(n) * i64::from(production::cost_field(w, t));
                if spent_alone(w, t) {
                    (s + c, f)
                } else {
                    (s, f + c)
                }
            });
        let less_alone = self
            .placed
            .0
            .borrow()
            .as_ref()
            .is_some_and(|m| m.less_alone);
        let share = if less_alone {
            HARD_SPENT_SHARE
        } else {
            SPENT_SHARE
        };
        let spent_open = spent * share < fought;
        for (k, kind) in ARMY_KINDS.into_iter().enumerate() {
            let mut of_kind: Vec<TypeRef> = army_types
                .iter()
                .copied()
                .filter(|t| t.kind == kind)
                .collect();
            if !spent_open && of_kind.iter().any(|&t| !spent_alone(w, t)) {
                of_kind.retain(|&t| !spent_alone(w, t));
            }
            let n = of_kind.len();
            let pick = (0..n)
                .filter(|&i| !self.busy(w, of_kind[i]))
                .min_by_key(|&i| {
                    let t = of_kind[i];
                    let built = tech::ever_built(w, self.house, t);
                    (
                        living(t),
                        built,
                        (i + n - (self.next_army[k] as usize) % n) % n,
                    )
                });
            if let Some(i) = pick {
                out.push(Order::Build { what: of_kind[i] });
                self.next_army[k] = (i + 1) as u32;
            }
        }

        mark("ai:script:army_units");
        // 5. Army units. An idle aircraft with ammunition left (on its pad,
        // rearmed) attacks the nearest seen enemy; it flies back to its pad
        // by itself (S-0501 claims 21 to 30).
        let (air, army): (Vec<ObjectId>, Vec<ObjectId>) = self
            .of_role(w, Role::Army)
            .iter()
            .copied()
            .partition(|&id| w.obj(id).is_some_and(|o| o.kind == Kind::Aircraft));
        let enemies = self.seen_enemies(w);
        let mut air_scratch: Vec<((i64, i32, i32), ObjectId)> = Vec::new();
        for id in air
            .into_iter()
            .filter(|&id| idle(w, id) && glasnost_sim::air::ammo_left(w, id))
        {
            let Some(at) = w.obj(id).map(|o| o.pos.cell()) else {
                continue;
            };
            air_scratch.clear();
            air_scratch.extend(enemies.iter().map(|&(e, c)| ((dist2(c, at), c.y, c.x), e)));
            // `enemies` is in `ObjectId` order, so sorting by `(key, e)`
            // preserves exact `min_by_key` tie-breaking while calling
            // `can_attack` only until the first passing target.
            air_scratch.sort_unstable();
            if let Some(&(_, e)) = air_scratch.iter().find(|&&(_, e)| can_attack(w, id, e)) {
                out.push(Order::Behaviour {
                    actor: id,
                    behaviour: Behaviour::Attack,
                    attack_move: false,
                    target: Some(Target::Object(e)),
                    dest: None,
                });
            }
        }
        let mut waiting: Vec<ObjectId> = Vec::new();
        let home = self.home(w);
        // The ferry's goal by the unit's movement zone (`base_goal_for`).
        let mut ahead: BTreeMap<Option<u8>, Option<CellXY>> = BTreeMap::new();
        // The nearest region cells to home (`reachable`), for the units
        // that gather there for a ferry.
        let mut gather: BTreeMap<(u8, u32), CellXY> = BTreeMap::new();
        // X-sorted enemy view for O(log E + K) `ENGAGE` window lookups.
        let mut enemies_by_x: Option<Vec<(i32, CellXY, ObjectId)>> = None;
        let engage_r = ENGAGE as i32;
        let engage_r2 = ENGAGE * ENGAGE;
        for id in army.iter().copied().filter(|&id| idle(w, id)) {
            let Some(o) = w.obj(id) else {
                continue;
            };
            let at = o.pos.cell();
            // design: own AI (#28): only an enemy the unit can fire at from where it stands, or reaches (its reach region, or its weapon's range from a cell of it, S-0212 claim 4) as the wave asks; an attack it could not carry out pinned it where it stood
            let mut region: Option<Option<u32>> = None;
            let unit_rules = w.rules().unit(o.kind, o.type_index);
            let zone = unit_rules.map(|u| u.zone);
            let water_bound = unit_rules.is_some_and(glasnost_sim::naval::water_only);
            let near = if enemies.is_empty() {
                None
            } else {
                let by_x = enemies_by_x.get_or_insert_with(|| {
                    let mut v: Vec<(i32, CellXY, ObjectId)> =
                        enemies.iter().map(|&(e, c)| (c.x, c, e)).collect();
                    v.sort_unstable_by_key(|&(x, _, e)| (x, e));
                    v
                });
                let lo = by_x.partition_point(|&(x, _, _)| x < at.x - engage_r);
                let hi = by_x.partition_point(|&(x, _, _)| x <= at.x + engage_r);
                let mut best: Option<(i64, ObjectId)> = None;
                for &(_, c, e) in &by_x[lo..hi] {
                    let d = dist2(c, at);
                    if d > engage_r2 || best.is_some_and(|b| (d, e) >= b) {
                        continue;
                    }
                    let t = Some(Target::Object(e));
                    // spec: S-0308 claims 3 and 14, S-0301 claim 9
                    let (slot, wp) = weapon::would_use(w, id, t);
                    if wp.is_none()
                        || matches!(
                            check::check_lasting(w, id, t, slot),
                            check::Answer::Illegal | check::Answer::Impossible
                        )
                    {
                        continue;
                    }
                    // O(1) same-region / flier / water fast path before `range::in_range`,
                    // falling back to `range::in_range` + cross-region `reaches` disk test.
                    let reg = *region.get_or_insert_with(|| self.reach_region(w, id));
                    let quick_reach = match (reg, zone) {
                        (None, _) | (_, None) => true,
                        (Some(r), Some(z)) => {
                            water_bound || regions::reach_in(w, c, z) == Reach::Region(r)
                        }
                    };
                    // spec: S-0215 claim 37 (b) (the range test of S-0307 with the weapon chosen for the target)
                    if quick_reach
                        || range::in_range(w, id, wp, t, None)
                        || self.reaches(w, id, reg, e, c)
                    {
                        best = Some((d, e));
                    }
                }
                best.map(|(_, e)| e)
            };
            if let Some(e) = near {
                out.push(Order::Behaviour {
                    actor: id,
                    behaviour: Behaviour::Attack,
                    attack_move: false,
                    target: Some(Target::Object(e)),
                    dest: None,
                });
            } else if let Some(h) = home
                && let Some(g) = {
                    let zone = w
                        .obj(id)
                        .and_then(|o| w.rules().unit(o.kind, o.type_index))
                        .map(|u| u.zone);
                    *ahead
                        .entry(zone.map(|z| z as u8))
                        .or_insert_with(|| self.base_goal_for(w, zone))
                }
                && self.needs_ferry(w, id, g)
            {
                // Infantry that cannot walk to the goal waits at home for
                // a ferry (the brain's ferry takes idle infantry from
                // there) instead of standing at the nearest shore.
                // design: own AI (#29): the nearest region cells to home are kept for the think (one search a region, not one a unit), and a unit that already stands at the cell nearest home it can reach (stranded on an islet) is not sent there again at every think
                let dest = (dist2(at, h) > FERRY_GATHER * FERRY_GATHER)
                    .then(|| self.reachable(w, id, h, &mut gather))
                    .filter(|&d| dist2(d, at) > ARRIVED * ARRIVED);
                if let Some(dest) = dest {
                    out.push(Order::Behaviour {
                        actor: id,
                        behaviour: Behaviour::Move,
                        attack_move: false,
                        target: None,
                        dest: Some(Target::Cell(dest)),
                    });
                }
            } else if !crate::lifter::is_lifter(w, id) {
                // design: own AI (#13): a lifter keeps to its own part (`lifter::keeps_order` drops a wave's order to it), so it does not count toward a wave
                waiting.push(id);
            }
        }
        mark("ai:script:waves");
        let since = *self.waiting_since.get_or_insert(w.tick);
        if waiting.is_empty() {
            self.waiting_since = None;
        }
        // design: a guard stays home when a wave goes, a share of the
        // army between GUARD_MIN and GUARD_MAX: its units nearest home, whether they wait or fight
        // there; no wave goes before the opening is over; each wave asks
        // for more units than the last, and a wave that goes for patience
        // alone is at least half the size asked for (M8 step A4 round 8,
        // the lead's note 52: every unit went as soon as six waited, from
        // the start of the game)
        // design: the end-game (M8 step A4 round 9b): a house clearly
        // winning (`finishing`: it has looked at the enemy base and what it
        // sees fight there is worth a third of its army or less) sends its
        // waves at the plan's first size, not grown, while the enemy can
        // still build, its guard kept; once nothing it sees of the enemy
        // builds, a wave goes with whatever waits, and with one enemy house
        // left the guard goes too (in the synthetic skirmish three tanks
        // stood at home, two as the guard, before an enemy left with a lab
        // and a harvester, for good)
        let winning = if w.tick >= OPENING {
            self.finishing(w, &enemies)
        } else {
            None
        };
        let finish = winning == Some(false);
        let guard_n = if finish && self.enemy_houses_left(w) <= 1 {
            0
        } else {
            (army.len() / GUARD_SHARE).clamp(GUARD_MIN, GUARD_MAX)
        };
        if let Some(h) = home {
            let mut by_home: Vec<(i64, ObjectId)> = army
                .iter()
                .filter_map(|&id| w.obj(id).map(|o| (dist2(o.pos.cell(), h), id)))
                .collect();
            by_home.sort_unstable();
            let guard: BTreeSet<ObjectId> = by_home
                .into_iter()
                .take(guard_n)
                .map(|(_, id)| id)
                .collect();
            waiting.retain(|id| !guard.contains(id));
        }
        let plan_wave = self.plan.wave as usize;
        let size = match winning {
            Some(false) => 1,
            Some(true) => plan_wave.max(1),
            None => (plan_wave + WAVE_GROWTH * (self.waves as usize))
                .min(WAVE_MAX.max(plan_wave))
                .max(1),
        };
        let goes = |n: usize| {
            n >= size || (n >= size.div_ceil(2) && w.tick - since >= WAVE_PATIENCE) // nocite: tuning of our own opponent (half a wave)
        };
        // The units the scout is chosen from when no wave goes.
        let mut scouting = waiting.clone();
        if w.tick >= OPENING && goes(waiting.len()) {
            // Each unit goes to the seen enemy nearest home that it can
            // reach and attack (a person does not send riflemen to stand at
            // the shore by a ship), else all go to the next enemy start cell.
            // design: the seen enemy of the house whose building stands
            // nearest home comes first, so that in a game of three or more
            // a wave takes on one enemy (M8 step A4 round 8, note 52)
            let home = self.home(w);
            let from = w.obj(waiting[0]).map(|o| o.pos.cell());
            let mut by_home: Vec<(ObjectId, CellXY)> = enemies.to_vec();
            if let Some(h) = home {
                let focus = enemies
                    .iter()
                    .filter_map(|&(e, c)| {
                        let o = w.obj(e)?;
                        (o.kind == Kind::Building).then_some((dist2(c, h), e, o.owner))
                    })
                    .min()
                    .and_then(|(_, _, owner)| owner);
                let other =
                    |e: ObjectId| focus.is_some_and(|f| w.obj(e).and_then(|o| o.owner) != Some(f));
                by_home.sort_by_key(|&(e, c)| (other(e), dist2(c, h), e));
            }
            let mut picks: BTreeMap<(Kind, u32, Option<u32>), Option<CellXY>> = BTreeMap::new();
            let mut fallback: Option<Option<CellXY>> = None;
            // The nearest region cells, kept per goal (`reachable`).
            let mut near: BTreeMap<CellXY, BTreeMap<(u8, u32), CellXY>> = BTreeMap::new();
            // The units the wave would send, with their destinations.
            let mut sends: Vec<(ObjectId, CellXY)> = Vec::new();
            for &id in &waiting {
                let Some(o) = w.obj(id) else { continue };
                let at = o.pos.cell();
                let region = self.reach_region(w, id);
                let key = (o.kind, o.type_index, region);
                let pick = *picks.entry(key).or_insert_with(|| {
                    by_home
                        .iter()
                        .find(|&&(e, c)| can_attack(w, id, e) && self.reaches(w, id, region, e, c))
                        .map(|&(_, c)| c)
                });
                let goal = pick.or_else(|| {
                    *fallback.get_or_insert_with(|| {
                        // design: the nearest start that may still hold an enemy base (`next_start`), M8 step A4 round 8
                        // design: own AI (#27): else the nearest cell the house does not see; with none, no goal: the house has seen every start empty and every cell the wave could search, and the wave went to the starts in turn
                        self.next_start(w, &enemies)
                            .or_else(|| from.and_then(|f| self.unseen_cell(w, f, id)))
                    })
                });
                if let Some(c) = goal {
                    let dest = self.reachable(w, id, c, near.entry(c).or_default());
                    // design: own AI (#11): a unit whose destination is where it stands (a ship off an inland enemy, at the water nearest it; a vehicle stranded on an island) is parked: it does not count toward the wave and is not sent again
                    if dist2(dest, at) > ARRIVED * ARRIVED {
                        sends.push((id, dest));
                    }
                }
            }
            if goes(sends.len()) {
                self.waiting_since = None;
                // design: the end-game's waves do not make the next battle's wave larger
                if winning.is_none() {
                    self.waves += 1;
                }
                for (id, dest) in sends {
                    out.push(Order::Behaviour {
                        actor: id,
                        behaviour: Behaviour::Move,
                        attack_move: true,
                        target: None,
                        dest: Some(Target::Cell(dest)),
                    });
                }
                return out;
            }
            // Parked units do not keep the patience running.
            if sends.is_empty() {
                self.waiting_since = None;
            }
            scouting = sends.into_iter().map(|(id, _)| id).collect();
        }
        if let Some(h) = home {
            self.send_scout(w, h, &scouting, &mut out);
        }
        out
    }

    /// design: while no wave goes, one army unit at a time, the fastest of
    /// those waiting (not the guard), explores the house's own side of the
    /// map ([`Script::scout_cell`]), so the house finds the tech buildings
    /// near it while its army builds up; a person scouts for oil derricks
    /// first thing (M8 step A4 round 8, the lead's note 48: with no early
    /// wave the house saw them late). The scout is kept until it is idle
    /// again or gone.
    fn send_scout(&mut self, w: &World, h: CellXY, waiting: &[ObjectId], out: &mut Vec<Order>) {
        self.scout = self
            .scout
            .filter(|&s| w.obj(s).is_some_and(|o| o.on_map && o.health > 0) && !idle(w, s));
        if self.scout.is_some() {
            return;
        }
        let speed = |id: ObjectId| {
            w.obj(id)
                .and_then(|o| w.rules().unit(o.kind, o.type_index))
                .map_or(0, |u| u.speed)
        };
        let Some(s) = waiting
            .iter()
            .copied()
            .filter(|&id| self.reach_region(w, id).is_some())
            .max_by_key(|&id| (speed(id), std::cmp::Reverse(id)))
        else {
            return;
        };
        if let Some(c) = self.scout_cell(w, s, h) {
            out.push(Order::Behaviour {
                actor: s,
                behaviour: Behaviour::Move,
                attack_move: false,
                target: None,
                dest: Some(Target::Cell(c)),
            });
            self.scout = Some(s);
        }
    }

    /// The reach region unit `id` stands in for its movement zone (S-0212
    /// claim 4); `None` for a unit that flies (S-0502), has no zone or
    /// stands outside every region.
    pub(crate) fn reach_region(&self, w: &World, id: ObjectId) -> Option<u32> {
        let o = w.obj(id)?;
        if crate::jumpjets::flies(w, id) {
            return None;
        }
        let zone = w.rules().unit(o.kind, o.type_index)?.zone;
        match regions::reach_in(w, o.pos.cell(), zone) {
            Reach::Region(r) => Some(r),
            _ => None,
        }
    }

    /// Whether unit `id`, in reach region `region` ([`Script::reach_region`]),
    /// goes for enemy `e` at cell `c`: `c` lies in that region, or the unit
    /// has none, or it is a ship (it fires from the water nearest the
    /// enemy, as a person sends ships to the water off an enemy base), or
    /// `e` stands on the land of another region and the unit's weapon
    /// reaches it from a cell of its own region (a person drives
    /// a long-range gun to the shore facing an enemy across the water;
    /// [`Script::reachable`] then sends it to the region's cell nearest
    /// `c`, which is in range if any is).
    pub(crate) fn reaches(
        &self,
        w: &World,
        id: ObjectId,
        region: Option<u32>,
        e: ObjectId,
        c: CellXY,
    ) -> bool {
        let Some(r) = region else { return true };
        let Some(u) = w.obj(id).and_then(|o| w.rules().unit(o.kind, o.type_index)) else {
            return true;
        };
        let zone = u.zone;
        if glasnost_sim::naval::water_only(u) || regions::reach_in(w, c, zone) == Reach::Region(r) {
            return true;
        }
        // design: a ground unit whose weapon reaches an enemy on the land of another region from a usable cell of its own region goes for it, so that a long-range gun is not left at home on an island map (M8 AI seams: the launcher of the island tech climb sat 22 cells from enemies on the far shore while a shore cell had them at 10); an enemy on the water is not one (a person does not send a tank to stand at the shore by a ship)
        if !matches!(regions::reach_in(w, c, zone), Reach::Region(_)) {
            return false;
        }
        let (slot, wp) = weapon::would_use(w, id, Some(Target::Object(e)));
        if wp.is_none() {
            return false;
        }
        // spec: S-0307 claim 13 (the firer's weapon range, leptons)
        let range_leptons = range::firer_weapon_range(w, id, slot);
        self.placed.keep_by(
            |m| &mut m.reaches_disk,
            (zone as u8, r, c, range_leptons),
            || {
                let range = i64::from(range_leptons);
                // spec: S-0204 claim 2 (a cell is 256 leptons)
                let lepton = 256i64;
                let cells = (range + lepton - 1) / lepton;
                let span = i32::try_from(cells).unwrap_or(i32::MAX);
                (-span..=span).any(|dy| {
                    (-span..=span).any(|dx| {
                        let k = CellXY::new(c.x + dx, c.y + dy);
                        dist2(k, c) * lepton * lepton <= range * range
                            && w.cells.usable(k)
                            && regions::reach_in(w, k, zone) == Reach::Region(r)
                    })
                })
            },
        )
    }

    /// Whether unit `id` is infantry that cannot walk to `goal`: it stands
    /// in a reach region of its movement zone (S-0212 claim 4) that does
    /// not hold the goal, and it does not fly (S-0502).
    pub(crate) fn needs_ferry(&self, w: &World, id: ObjectId, goal: CellXY) -> bool {
        let Some(o) = w.obj(id) else { return false };
        if o.kind != Kind::Infantry || crate::jumpjets::flies(w, id) {
            return false;
        }
        let Some(zone) = w.rules().unit(o.kind, o.type_index).map(|u| u.zone) else {
            return false;
        };
        let from = regions::reach_in(w, o.pos.cell(), zone);
        matches!(from, Reach::Region(_)) && regions::reach_in(w, goal, zone) != from
    }

    /// Where unit `id` goes for goal `c`: the goal itself when it lies in
    /// the unit's reach region (S-0212 claim 4), else the nearest cell of
    /// that region to the goal, the first in cell order on equal distance,
    /// as a person sends ships to the water off an enemy base. `near`
    /// keeps the answers of one wave by zone and region.
    pub(crate) fn reachable(
        &self,
        w: &World,
        id: ObjectId,
        c: CellXY,
        near: &mut BTreeMap<(u8, u32), CellXY>,
    ) -> CellXY {
        let Some(o) = w.obj(id) else { return c };
        // A jumpjet flies over what stops the ground (S-0502): its goal needs no reach region.
        if crate::jumpjets::flies(w, id) {
            return c;
        }
        let Some(zone) = w.rules().unit(o.kind, o.type_index).map(|u| u.zone) else {
            return c;
        };
        let Reach::Region(r) = regions::reach_in(w, o.pos.cell(), zone) else {
            return c;
        };
        if regions::reach_in(w, c, zone) == Reach::Region(r) {
            return c;
        }
        *near
            .entry((zone as u8, r))
            .or_insert_with(|| nearest_in_region(w, c, zone, r))
    }

    /// The nearest cell of the search grid, from `from`, that is in the
    /// usable area, that the house does not see now and that unit `id` can
    /// go to: in its reach region (S-0212 claim 4) when it has one
    /// ([`Script::reach_region`]); the first in cell order on equal
    /// distance.
    fn unseen_cell(&self, w: &World, from: CellXY, id: ObjectId) -> Option<CellXY> {
        let region = self.reach_region(w, id);
        let zone = w
            .obj(id)
            .and_then(|o| w.rules().unit(o.kind, o.type_index))
            .map(|u| u.zone);
        // design: own AI (#10): a search cell the wave cannot reach (the middle of a lake) stays unseen when the wave stands on the nearest shore, and it was picked again on every think; only cells of the unit's own region are searched
        let goes = |c: CellXY| match (region, zone) {
            (Some(r), Some(z)) => regions::reach_in(w, c, z) == Reach::Region(r),
            _ => true,
        };
        // design: perf (#546) the search grid's cells are stepped through (`search_grid`), in the same order
        search_grid(w, SEARCH_STEP)
            .into_iter()
            .filter(|&c| w.cells.usable(c) && !shroud::seen(w, self.house, c) && goes(c))
            .min_by_key(|&c| (dist2(c, from), c.y, c.x))
    }

    /// Where scout `s` goes from home `h`: the cell of the search grid
    /// nearest `h` that the house has not explored (S-0409 Terms), in the
    /// usable area and in the scout's reach region (S-0212 claim 4), and
    /// nearer `h` than every enemy start; the first in cell order on equal
    /// distance. `None` when the house's side is explored.
    fn scout_cell(&self, w: &World, s: ObjectId, h: CellXY) -> Option<CellXY> {
        let o = w.obj(s)?;
        let zone = w.rules().unit(o.kind, o.type_index)?.zone;
        let Reach::Region(r) = regions::reach_in(w, o.pos.cell(), zone) else {
            return None;
        };
        let starts = self.enemy_starts(w);
        // design: perf (#546) the search grid's cells are stepped through (`search_grid`), in the same order
        search_grid(w, SEARCH_STEP)
            .into_iter()
            .filter(|&c| {
                let d = dist2(c, h);
                w.cells.usable(c)
                    && !shroud::explored(w, self.house, c)
                    && starts.iter().all(|&e| d < dist2(c, e))
                    && regions::reach_in(w, c, zone) == Reach::Region(r)
            })
            .min_by_key(|&c| (dist2(c, h), c.y, c.x))
    }

    /// Whether the house is clearly winning, as a person reads it off the
    /// map, and if so whether the enemy can still build: `None` when it is
    /// not; `Some(builds)` when it knows where the enemy is left (it sees an
    /// enemy building and has explored the enemy start cell nearest each
    /// one it sees: it has looked at the enemy base, not only at a building
    /// a scout came by; or it sees no enemy building and every enemy start
    /// is cleared, so what is left of the enemy is to be searched for) and
    /// what it sees of the enemy that fights (army units, and armed
    /// buildings: S-0214 Terms, a weapon in the slot it uses) is worth, by
    /// cost, at most a [`FINISH_SHARE`]th of its own army. `builds` is
    /// whether an enemy object it sees can build (a factory or yard
    /// building, or a vehicle that deploys into a yard). design: such an
    /// enemy cannot stop the house's army; one that can build may yet raise
    /// a raid (M8 step A4 round 9b; in the synthetic skirmish the enemy's
    /// last harvester stood on cells the house had not explored, and the
    /// house's tanks stood at the cleared enemy base for good).
    pub(crate) fn finishing(&self, w: &World, enemies: &[(ObjectId, CellXY)]) -> Option<bool> {
        let worth = |o: &Object| i64::from(production::cost_field(w, tech::type_of(o)));
        let starts = self.enemy_starts(w);
        let mut building = false;
        let mut builds = false;
        let mut theirs: i64 = 0;
        for (o, c) in enemies.iter().filter_map(|&(e, c)| Some((w.obj(e)?, c))) {
            if o.kind == Kind::Building {
                building = true;
                let base = starts
                    .iter()
                    .copied()
                    .min_by_key(|&s| (dist2(s, c), s.y, s.x));
                if base.is_some_and(|s| !shroud::explored(w, self.house, s)) {
                    return None;
                }
                builds |= w
                    .rules()
                    .buildings
                    .get(o.type_index as usize)
                    .is_some_and(|b| b.factory.is_some());
                if glasnost_sim::combat::weapon::armed(w, o.id) {
                    theirs += worth(o);
                }
            } else if deploys_into_yard(w, o.kind, o.type_index) {
                builds = true;
            } else if role_of(w, tech::type_of(o)) == Some(Role::Army) {
                theirs += worth(o);
            }
        }
        let ours: i64 = self
            .of_role(w, Role::Army)
            .iter()
            .filter_map(|&id| w.obj(id))
            .map(worth)
            .sum();
        let known =
            building || (!starts.is_empty() && starts.iter().all(|&s| self.cleared(w, s, enemies)));
        (known && theirs * FINISH_SHARE <= ours).then_some(builds)
    }

    /// The enemy player houses still in the game: those that are not
    /// defeated, which a person is told of (S-0414 claim 5: a message names
    /// the defeated house), in the house's view of the alliances.
    pub(crate) fn enemy_houses_left(&self, w: &World) -> usize {
        let me = &w.houses[usize::from(self.house.0)];
        (0..w.houses.len())
            .map(|i| HouseId(i as u8))
            .filter(|&h| {
                let x = &w.houses[usize::from(h.0)];
                h != self.house
                    && !me.allied_with(h)
                    && x.role == glasnost_sim::world::HouseRole::Player
                    && !x.removed
                    && !glasnost_sim::econ::victory::defeated(w, h)
                    // design: #439 (dummy mode: a dummy-mode house is no enemy house the AI plays against)
                    && !w.dummy_spares(Some(self.house), Some(h))
            })
            .count()
    }

    /// Enemy objects on cells the house has explored, with their cells: fog
    /// of war is off in a skirmish (S-0409 claim 19), so a person in the
    /// house's seat sees what stands on every explored cell, except a
    /// cloaked object the house does not sense (S-0516 claim 28) and a
    /// unit it is shown as its disguise (claims 35 and 37); a building is
    /// seen by any explored cell of its foundation (#37).
    /// One scan a think, the list kept for the rest of it (design: own AI,
    /// #53 and #59).
    pub(crate) fn seen_enemies(&self, w: &World) -> Arc<[(ObjectId, CellXY)]> {
        self.placed
            .keep(|m| &mut m.seen, || self.scan_seen_enemies(w).into())
    }

    /// The [`Script::seen_enemies`] whose object passes `pick`, in object
    /// order: read off the kept list when the think has one, else found by
    /// one scan that asks `pick` before the view and the disguise (design:
    /// own AI, #56: on a tick between thinks the defence wants only the
    /// enemies near the base or raiding it, and the view of every enemy on
    /// the map was most of that tick's AI time). `pick` must only read the
    /// world.
    pub(crate) fn seen_enemies_where(
        &self,
        w: &World,
        pick: impl Fn(&Object) -> bool,
    ) -> Vec<(ObjectId, CellXY)> {
        let kept = self.placed.0.borrow().as_ref().and_then(|m| m.seen.clone());
        match kept {
            Some(seen) => seen
                .iter()
                .copied()
                .filter(|&(id, _)| w.obj(id).is_some_and(&pick))
                .collect(),
            None => self.scan_seen_where(w, pick),
        }
    }

    /// [`Script::seen_enemies`]'s scan.
    fn scan_seen_enemies(&self, w: &World) -> Vec<(ObjectId, CellXY)> {
        self.scan_seen_where(w, |_| true)
    }

    /// The enemy test shared by sight and the between-think defence pass.
    pub(crate) fn enemy_flags(&self, w: &World) -> [bool; HOUSE_SLOTS] {
        let me = &w.houses[usize::from(self.house.0)];
        let mut is_enemy = [false; HOUSE_SLOTS];
        for (i, h) in w.houses.iter().take(HOUSE_SLOTS).enumerate() {
            let owner = HouseId(i as u8);
            // The house's view of the alliance, as the sim's targeting reads it (S-0309 claim 18).
            // design: #439 (dummy mode: a dummy-mode house's objects are no enemy the AI sees)
            is_enemy[i] = owner != self.house
                && !me.allied_with(owner)
                && h.role == glasnost_sim::world::HouseRole::Player
                && !w.dummy_spares(Some(self.house), Some(owner));
        }
        is_enemy
    }

    /// The seen enemies whose object passes `pick`, in object order. The
    /// cloak is asked only of an enemy that `pick` takes (it and `pick`
    /// only read the world, so the answer is the same as asking it of
    /// every object first; design: own AI, #53 and #56).
    fn scan_seen_where(
        &self,
        w: &World,
        pick: impl Fn(&Object) -> bool,
    ) -> Vec<(ObjectId, CellXY)> {
        let is_enemy = self.enemy_flags(w);
        if let Some(roster) = self.tick_roster() {
            return roster
                .player_live
                .iter()
                .filter(|e| is_enemy[usize::from(e.owner.0)])
                .filter_map(|e| {
                    let o = w.obj(e.id)?;
                    (pick(o)
                        && crate::in_view(w, self.house, e.id)
                        && !crate::shown_as_disguise(w, self.house, e.id))
                    .then_some((e.id, e.cell))
                })
                .collect();
        }
        w.objects
            .values()
            .filter(|o| o.on_map && o.health > 0)
            .filter_map(|o| {
                let owner = o.owner?;
                if !is_enemy[usize::from(owner.0)] {
                    return None;
                }
                let c = o.pos.cell();
                // A cloaked enemy the house does not sense is not seen (S-0516 claim 28: not drawn for it); a building by any explored cell of it (`crate::in_view`, #37).
                let seen = || crate::in_view(w, self.house, o.id);
                // design: own AI (#37): an enemy unit the house is shown as its disguise is taken for what it shows (S-0516 claims 35 and 37)
                let disguised = || crate::shown_as_disguise(w, self.house, o.id);
                (pick(o) && seen() && !disguised()).then_some((o.id, c))
            })
            .collect()
    }

    /// The first cell of a square spiral around the construction yard where
    /// a place order for `t` is legal, the cell test passes and the
    /// foundation is free. A naval building is looked for in the wider
    /// spiral, as a person looks for the water near the base.
    pub fn place_cell(&self, w: &World, t: TypeRef) -> Option<CellXY> {
        if let Some(found) = self.placed.get(t) {
            return found;
        }
        let found = self.search_place_cell(w, t);
        self.placed.put(t, found);
        found
    }

    /// [`Script::place_cell`]'s search. The gap narrows pass by pass, and
    /// only the free-gap test depends on the gap: the order's legality and
    /// the cell test of each spiral cell are asked once, on its first pass,
    /// and remembered for the later ones (the same answer as asking every
    /// pass, in the same order, with less work). The legality and the cell
    /// test are asked through one `placement::PlaceSearch` for the type,
    /// the cell test first (both only read the world, so either order gives
    /// the same answer, and a naval yard's wide spiral is mostly land,
    /// where the cell test fails at once), and the free-gap test reads the
    /// objects the house knows of, listed once for the search
    /// ([`Script::known_objects`]).
    fn search_place_cell(&self, w: &World, t: TypeRef) -> Option<CellXY> {
        let is_naval = naval_building(w, t);
        let rings = if is_naval { WIDE_RINGS } else { SPIRAL_RINGS };
        let cells: Vec<CellXY> = self.spiral(w, rings).collect();
        let mut legal: Vec<Option<bool>> = vec![None; cells.len()];
        let search = placement::PlaceSearch::new(w, self.house, t, &cells);
        let p = search.place_type();
        let free = self.free_footprint_test(w);
        let mut water_ok: BTreeMap<u32, bool> = BTreeMap::new();
        let mut region_dist: BTreeMap<u32, i64> = BTreeMap::new();
        let starts = if is_naval {
            Some(self.enemy_starts(w))
        } else {
            None
        };
        let mut region_score = |r: u32| -> i64 {
            *region_dist.entry(r).or_insert_with(|| {
                starts
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .map(|&e| dist2(nearest_in_region(w, e, MovementZone::Water, r), e))
                    .min()
                    .unwrap_or(0)
            })
        };
        // A cramped base (a start in a small clearing) has no cell with the
        // usual gap: the gap narrows, as a person squeezes a building in
        // when the room is short, down to none. For naval yards, skip tiny
        // enclosed ponds and prefer the qualifying water body nearest an enemy.
        (0..=GAP).rev().find_map(|gap| {
            let mut best: Option<(i64, CellXY)> = None;
            for (&c, l) in cells.iter().zip(legal.iter_mut()) {
                if is_naval {
                    let Some(r) = naval_water_ok(w, c, &mut water_ok) else {
                        continue;
                    };
                    let score = region_score(r);
                    if best.is_some_and(|(b, _)| score >= b) {
                        continue;
                    }
                    let ok = *l.get_or_insert_with(|| {
                        (p.upgrade_of.is_some() || search.cell_test(w, c))
                            && search.place_legal(w, c)
                    });
                    if !ok || !free(p, c, gap) {
                        continue;
                    }
                    best = Some((score, c));
                    if starts.as_deref().is_none_or(<[CellXY]>::is_empty) {
                        break;
                    }
                } else {
                    let ok = *l.get_or_insert_with(|| {
                        (p.upgrade_of.is_some() || search.cell_test(w, c))
                            && search.place_legal(w, c)
                    });
                    if ok && free(p, c, gap) {
                        return Some(c);
                    }
                }
            }
            best.map(|(_, c)| c)
        })
    }

    /// The first cell of a square spiral around `goal`, ring by ring up to
    /// [`SPIRAL_RINGS`], where a place order for `t` is legal, the cell
    /// test passes and the foundation is free, the gap narrowing as in
    /// [`Script::place_cell`]: a building placed where it is needed, as a
    /// person drops a defence beside the building under attack (M8 step
    /// B6, `antiair::place_goal`).
    pub(crate) fn place_near(&self, w: &World, t: TypeRef, goal: CellXY) -> Option<CellXY> {
        let ring = |r: i32| {
            (-r..=r).flat_map(move |dy| {
                (-r..=r)
                    .filter(move |dx| dx.abs() == r || dy.abs() == r)
                    .map(move |dx| CellXY::new(goal.x + dx, goal.y + dy))
            })
        };
        // design: perf (#546) the gap-free part of the test is taken once per cell, not once per gap
        let cells: Vec<CellXY> = (0..=SPIRAL_RINGS).flat_map(ring).collect();
        let search = placement::PlaceSearch::new(w, self.house, t, &cells);
        let p = search.place_type();
        let free = self.free_footprint_test(w);
        let mut fits: Vec<Option<bool>> = vec![None; cells.len()];
        (0..=GAP).rev().find_map(|gap| {
            cells.iter().zip(fits.iter_mut()).find_map(|(&c, f)| {
                let ok = *f.get_or_insert_with(|| {
                    search.place_legal(w, c) && (p.upgrade_of.is_some() || search.cell_test(w, c))
                });
                (ok && free(p, c, gap)).then_some(c)
            })
        })
    }

    /// The cells of the square spiral around the construction yard, ring by
    /// ring up to `rings`.
    fn spiral(&self, w: &World, rings: i32) -> impl Iterator<Item = CellXY> {
        let home = self.home(w);
        (1..=rings).flat_map(move |ring| {
            (-ring..=ring).flat_map(move |dy| {
                (-ring..=ring)
                    .filter(move |dx| dx.abs() == ring || dy.abs() == ring)
                    .filter_map(move |dx| home.map(|h| CellXY::new(h.x + dx, h.y + dy)))
            })
        })
    }

    /// The part of a placement check that does not depend on the gap.
    #[cfg(test)]
    fn order_fits(&self, w: &World, t: TypeRef, c: CellXY) -> bool {
        // The place order's conditions and the cell test (S-0406 claims 3 to 6, 8 and 12).
        placement::place_legal(w, self.house, t, c) && self.cell_fits(w, t, c)
    }

    /// The cell test of [`Script::order_fits`] (S-0406 claims 3 and 8); an
    /// upgrade needs only the place order's conditions.
    #[cfg(test)]
    fn cell_fits(&self, w: &World, t: TypeRef, c: CellXY) -> bool {
        placement::place_type(w, t.index).upgrade_of.is_some()
            || placement::cell_test(w, t.index, c, &placement::Test::order(self.house))
    }

    /// The water the base grows toward: when a naval factory type that the
    /// house has none of is buildable but has no cell to stand on, the
    /// nearest explored site within the wide spiral where its foundation
    /// would stand but for the distance to the base (the cursor shows the
    /// foundation fits, S-0406 claims 3 and 5, and only the adjacency of
    /// claim 4 fails), the first in cell order on equal distance. With no
    /// such site the base does not grow: a person does not lay buildings
    /// toward water too small or too far for the yard (M7b AI audit: on a
    /// map with a narrow strip of water the base walked nine power plants
    /// toward it and starved the economy).
    /// Kept for the rest of a think.
    pub(crate) fn water_goal(&self, w: &World) -> Option<CellXY> {
        if self.skip_navy_active() {
            return None;
        }
        self.placed
            .keep(|m| &mut m.water_goal, || self.find_water_goal(w))
    }

    /// [`Script::water_goal`]'s search.
    fn find_water_goal(&self, w: &World) -> Option<CellXY> {
        let home = self.home(w)?;
        let stuck: Vec<(u32, placement::PlaceType)> = w
            .rules()
            .buildings
            .iter()
            .enumerate()
            .filter(|(i, b)| {
                let t = TypeRef {
                    kind: Kind::Building,
                    index: *i as u32,
                };
                b.naval
                    && b.factory.is_some()
                    && self.present_count(w, t) == 0
                    && self.buildable(w, t)
                    && !self.placeable(w, t)
            })
            .map(|(i, _)| (i as u32, placement::place_type(w, i as u32)))
            .collect();
        if stuck.is_empty() {
            return None;
        }
        let test = placement::Test::order(self.house);
        let starts = self.enemy_starts(w);
        let mut water_ok: BTreeMap<u32, bool> = BTreeMap::new();
        let mut region_dist: BTreeMap<u32, i64> = BTreeMap::new();
        let r = WIDE_RINGS;
        let mut best: Option<((i64, i64, i32, i32), CellXY)> = None;
        for dy in -r..=r {
            for dx in -r..=r {
                let c = CellXY::new(home.x + dx, home.y + dy);
                if !w
                    .cells
                    .grid
                    .get(c)
                    .is_some_and(|cell| cell.land == glasnost_map::terrain::land::WATER)
                {
                    continue;
                }
                let Some(reg) = naval_water_ok(w, c, &mut water_ok) else {
                    continue;
                };
                if !stuck.iter().any(|(t, p)| {
                    explored_with(w, self.house, p, c)
                        && placement::cell_test_with(w, *t, p, c, &test)
                }) {
                    continue;
                }
                let score = *region_dist.entry(reg).or_insert_with(|| {
                    starts
                        .iter()
                        .map(|&e| dist2(nearest_in_region(w, e, MovementZone::Water, reg), e))
                        .min()
                        .unwrap_or(0)
                });
                let key = (score, dist2(c, home), c.y, c.x);
                if best.is_none_or(|(b, _)| key < b) {
                    best = Some((key, c));
                }
            }
        }
        best.map(|(_, c)| c)
    }

    /// The legal cell for `t` in the wider spiral nearest to `goal`, when it
    /// is nearer than every building of the house: a step of the base
    /// toward the water.
    fn place_toward(&self, w: &World, t: TypeRef, goal: CellXY) -> Option<CellXY> {
        let reach = self
            .own(w)
            .iter()
            .filter_map(|&id| w.obj(id))
            .filter(|o| o.kind == Kind::Building)
            .map(|o| dist2(o.pos.cell(), goal))
            .min()?;
        // design: perf (#546) the cells are taken nearest first and the first that fits answers: the same cell as the least key over those that fit (the keys differ by cell)
        let mut near: Vec<CellXY> = self
            .spiral(w, WIDE_RINGS)
            .filter(|&c| dist2(c, goal) < reach)
            .collect();
        if near.is_empty() {
            return None;
        }
        near.sort_by_key(|&c| (dist2(c, goal), c.y, c.x));
        let search = placement::PlaceSearch::new(w, self.house, t, &near);
        let p = search.place_type();
        // nocite: original Deathmatch staging. Both corners must be within
        // RADIUS of home. Reject impossible spans before adding them to a cell.
        if glasnost_sim::deathmatch::preparing(w) {
            let diameter = 2 * glasnost_sim::deathmatch::RADIUS as u32;
            if p.size.0.abs_diff(1) > diameter || p.size.1.abs_diff(1) > diameter {
                return None;
            }
        }
        let free = self.free_footprint_test(w);
        near.into_iter().find(|&c| {
            search.place_legal(w, c)
                && (p.upgrade_of.is_some() || search.cell_test(w, c))
                && free(p, c, GAP)
        })
    }

    /// The explored resource cell a refinery goes beside: the one nearest
    /// home (first in cell order on equal distance) with at least
    /// [`CELLS_PER_HARVESTER`] explored resource cells within
    /// [`FIELD_REACH`] cells, a field that keeps a harvester at work; with
    /// none, the explored resource cell nearest home.
    /// The answer is kept for the rest of a think (design: own AI, #58).
    fn ore_goal(&self, w: &World) -> Option<CellXY> {
        self.placed
            .keep(|m| &mut m.ore_goal, || self.find_ore_goal(w))
    }

    /// [`Script::ore_goal`]'s search.
    fn find_ore_goal(&self, w: &World) -> Option<CellXY> {
        let home = self.home(w)?;
        let reach = self.harvester_reach(w, home);
        let mut ore: Vec<CellXY> = self
            .explored_ore(w)
            .iter()
            .filter(|&&(_, usable)| usable)
            .map(|&(c, _)| c)
            .filter(|&c| {
                reach.is_empty()
                    || reach
                        .iter()
                        .any(|&(z, r)| regions::reach_in(w, c, z) == Reach::Region(r))
            })
            .collect();
        ore.sort_by_key(|&c| (dist2(c, home), c.y, c.x));
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        let rich = |c: CellXY| {
            ore.iter()
                .filter(|&&o| dist2(o, c) <= reach)
                .nth(CELLS_PER_HARVESTER - 1)
                .is_some()
        };
        ore.iter()
            .copied()
            .find(|&c| rich(c))
            .or_else(|| ore.first().copied())
    }

    /// The reach regions (S-0212 claim 4) the house's harvesters drive
    /// in, each with its movement zone: those its harvesters stand in
    /// (not slave miners, which go by their own rules, S-0402 claim 14,
    /// nor one that flies), or, with none on the map, those of the cells
    /// within [`HOME_RING`] cells of `home` for the zone of each harvester
    /// type of its plan, where one would leave the base. A person sends a
    /// harvester only to a field its order can reach (M8 step B9: the
    /// pathing query a person's order gives); empty when nothing is known,
    /// and then no field is left out.
    fn harvester_reach(&self, w: &World, home: CellXY) -> Vec<(MovementZone, u32)> {
        let mut out: Vec<(MovementZone, u32)> = Vec::new();
        let mut add = |z: MovementZone, c: CellXY| {
            if let Reach::Region(r) = regions::reach_in(w, c, z)
                && !out.contains(&(z, r))
            {
                out.push((z, r));
            }
        };
        let mut any = false;
        for &id in self.of_role(w, Role::Harvester).iter() {
            let Some(o) = w.obj(id) else { continue };
            if is_slave_miner(w, tech::type_of(o)) || crate::jumpjets::flies(w, id) {
                continue;
            }
            if let Some(u) = w.rules().unit(o.kind, o.type_index) {
                any = true;
                add(u.zone, o.pos.cell());
            }
        }
        if !any {
            // Every harvester type of the plan, buildable now or not: a
            // house with no harvester yet has no war factory either, and
            // its first harvester may come later or with a refinery
            // (S-0404 claim 2).
            let types = all_types(w)
                .into_iter()
                .filter(|&t| self.allowed(w, t, Role::Harvester));
            for t in types {
                if is_slave_miner(w, t) {
                    continue;
                }
                let Some(u) = w.rules().unit(t.kind, t.index) else {
                    continue;
                };
                for dy in -HOME_RING..=HOME_RING {
                    for dx in -HOME_RING..=HOME_RING {
                        add(u.zone, CellXY::new(home.x + dx, home.y + dy));
                    }
                }
            }
        }
        out
    }

    /// Where a person puts a refinery (M8 step B8): in the wider spiral
    /// around the construction yard, the legal cell whose foundation is
    /// nearest the field of [`Script::ore_goal`], with no resource under
    /// it, the gap narrowing as in [`Script::place_cell`]. A harvester
    /// leaves its refinery for the field after every load, so a refinery
    /// beside the field shortens every trip; the spiral's first legal cell
    /// lies wherever the spiral starts (M8 step B8: in the quick lane the
    /// Allied miners loaded 10 to 16 cells from their refinery and spent a
    /// third of each cycle on the way out). None for a house whose
    /// refineries are slave miners (S-0402 claim 14), for a type that keeps
    /// slaves ([`keeps_slaves`]: a slave miner's building goes where the
    /// slave-miner rules send it; before its first war factory a Yuri-style
    /// house builds no slave-miner vehicle, M8 step B8), or for another
    /// role.
    pub(crate) fn place_refinery(&self, w: &World, t: TypeRef) -> Option<CellXY> {
        self.placed.keep_by(
            |m| &mut m.refinery_cells,
            t,
            || self.find_place_refinery(w, t),
        )
    }

    /// [`Script::place_refinery`]'s search.
    fn find_place_refinery(&self, w: &World, t: TypeRef) -> Option<CellXY> {
        if role_of(w, t) != Some(Role::Refinery) || self.slave_miners(w) || keeps_slaves(w, t) {
            return None;
        }
        let goal = self.ore_goal(w)?;
        self.refinery_site(w, t, goal, None)
    }

    /// [`Script::place_refinery`]'s search toward `goal`, among the cells
    /// whose foundation centre lies within `within` (a squared distance)
    /// of it when given.
    fn refinery_site(
        &self,
        w: &World,
        t: TypeRef,
        goal: CellXY,
        within: Option<i64>,
    ) -> Option<CellXY> {
        let (fw, fh) = if t.kind == Kind::Building {
            w.rules()
                .buildings
                .get(t.index as usize)
                .map_or((0, 0), |b| b.foundation)
        } else {
            (0, 0)
        };
        let centre = |c: CellXY| CellXY::new(c.x + fw / 2, c.y + fh / 2); // nocite: the middle cell of the foundation
        let mut cells: Vec<CellXY> = self
            .spiral(w, WIDE_RINGS)
            .filter(|&c| within.is_none_or(|r| dist2(centre(c), goal) <= r))
            .collect();
        if cells.is_empty() {
            return None;
        }
        cells.sort_by_key(|&c| (dist2(centre(c), goal), c.y, c.x));
        let search = placement::PlaceSearch::new(w, self.house, t, &cells);
        let p = search.place_type();
        let mut legal: Vec<Option<bool>> = vec![None; cells.len()];
        let free = self.free_footprint_test(w);
        (0..=GAP).rev().find_map(|gap| {
            cells.iter().zip(legal.iter_mut()).find_map(|(&c, l)| {
                let ok = *l.get_or_insert_with(|| {
                    // spec: S-0406 claim 3. Reject an invalid foundation before
                    // Deathmatch staging computes its opposite corner.
                    search.cell_test(w, c)
                        && search.place_legal(w, c)
                        && footprint_cells(p, c).all(|f| resource::resource_at(w, f).is_none())
                });
                (ok && free(p, c, gap)).then_some(c)
            })
        })
    }

    /// Whether the foundation's cells hold no object and keep a gap of
    /// [`GAP`] cells to other buildings, so that units can leave the
    /// factories and reach the docks.
    pub(crate) fn free(&self, w: &World, t: TypeRef, c: CellXY) -> bool {
        self.free_but(w, t, c, None)
    }

    /// [`Script::free`], not counting object `but`.
    pub(crate) fn free_but(&self, w: &World, t: TypeRef, c: CellXY, but: Option<ObjectId>) -> bool {
        self.free_gap(w, t, c, but, GAP)
    }

    /// [`Script::free_but`] with a gap of `gap` cells.
    fn free_gap(&self, w: &World, t: TypeRef, c: CellXY, but: Option<ObjectId>, gap: i32) -> bool {
        let p = placement::place_type(w, t.index);
        if but.is_none()
            && let Some(blocked) = self.gap_map(w)
            && let Some(free) = blocked.free_footprint(&p, c, gap)
        {
            return free;
        }
        free_among_footprint(&self.known_objects(w), &p, c, gap, but)
    }

    /// The allocation-free free-gap test over a building's foundation footprint,
    /// for a search that asks it of many cells: [`Blocked::free_footprint`]
    /// during a think, else [`free_among_footprint`] over the objects listed
    /// once (the same answers).
    fn free_footprint_test(
        &self,
        w: &World,
    ) -> impl Fn(&placement::PlaceType, CellXY, i32) -> bool {
        let blocked = self.gap_map(w);
        let known = self.known_objects(w);
        move |p, c, gap| {
            blocked
                .as_ref()
                .and_then(|b| b.free_footprint(p, c, gap))
                .unwrap_or_else(|| free_among_footprint(&known, p, c, gap, None))
        }
    }

    /// nocite: design. The existing Game path uses the widest gap's bounds
    /// even when they wrap. Previously direct callers need per-gap checks then.
    fn gap_map(&self, w: &World) -> Option<Arc<Blocked>> {
        let direct = self.placed.0.borrow().as_ref()?.direct_gaps;
        let blocked = self.blocked(w);
        (!(direct && blocked.wrapped_gap)).then_some(blocked)
    }

    /// The think's [`Blocked`] map of the objects the house knows.
    fn blocked(&self, w: &World) -> Arc<Blocked> {
        self.placed.keep(
            |m| &mut m.blocked,
            || Arc::new(Blocked::new(&self.known_objects(w), w.cells.grid.len())),
        )
    }

    /// The objects the free-gap test looks at, in object order: only what
    /// the house knows, its own objects and those on cells it has explored
    /// (the AI sees only its own house's shroud; fog is off in a skirmish,
    /// S-0409 claim 19), on the map. One scan a think, the list kept for
    /// the rest of it (design: own AI, #52 and #57: the scan was made for
    /// every cell a spiral tested); [`free_among_footprint`] leaves out the object a
    /// test does not count.
    fn known_objects(&self, w: &World) -> Arc<[Known]> {
        self.placed
            .keep(|m| &mut m.known, || self.scan_known_objects(w).into())
    }

    /// [`Script::known_objects`]'s scan.
    fn scan_known_objects(&self, w: &World) -> Vec<Known> {
        w.objects
            .values()
            .filter(|o| {
                o.on_map
                    && (o.owner == Some(self.house)
                        || shroud::explored(w, self.house, o.pos.cell()))
            })
            .map(|o| Known {
                id: o.id,
                // A building's position is its top-left cell's centre.
                top_left: o.pos.cell(),
                foundation: (o.kind == Kind::Building).then_some(o.foundation),
            })
            .collect()
    }

    /// A diagnostic of the house's plan, counts only (local-lane reports):
    /// whether it keeps its harvesters, for every role it lacks the cells
    /// that the placement spiral turns down by stage, the enemies it has
    /// seen and whether its army reaches them by the movement zone.
    pub fn diagnose(&self, w: &World) -> String {
        use std::fmt::Write as _;
        let mut s = String::new();
        let _ = write!(
            s,
            "selling {}, harvesters {}/{} (slave buildings {}), waiting since {:?}",
            self.watch.selling,
            self.of_role(w, Role::Harvester).len(),
            self.plan.harvesters,
            self.slave_buildings(w).len(),
            self.waiting_since
        );
        let wanted = [Role::Power, Role::Refinery]
            .into_iter()
            .chain(FACTORIES.into_iter().map(Role::Factory));
        for role in wanted {
            let have = self.of_role(w, role).len();
            let cands = self.candidates(w, role);
            let _ = write!(
                s,
                "; {role:?}: have {have}, buildable types {}",
                cands.len()
            );
            if have == 0
                && let Some(&t) = cands.first()
            {
                let (mut cells, mut legal, mut test, mut free, mut bare) = (0, 0, 0, 0, 0);
                for c in self.spiral(w, SPIRAL_RINGS) {
                    cells += 1;
                    let ok = placement::place_legal(w, self.house, t, c);
                    legal += usize::from(ok);
                    let t2 = ok
                        && placement::cell_test(w, t.index, c, &placement::Test::order(self.house));
                    test += usize::from(t2);
                    free += usize::from(t2 && self.free(w, t, c));
                    bare += usize::from(t2 && self.free_gap(w, t, c, None, 0));
                }
                let _ = write!(
                    s,
                    " (first type: of {cells} spiral cells {legal} legal, {test} pass the cell test, {free} also keep the gap, {bare} are free of objects)"
                );
            }
        }
        let enemies = self.seen_enemies(w);
        let ebuild = enemies
            .iter()
            .filter(|&&(e, _)| w.obj(e).is_some_and(|o| o.kind == Kind::Building))
            .count();
        let _ = write!(
            s,
            "; seen enemies {} (buildings {ebuild}); army {}",
            enemies.len(),
            self.of_role(w, Role::Army).len()
        );
        let mut reach: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        if let Some(home) = self.home(w) {
            // design: own AI (#51): every tick ends with the regions up to
            // date, so the world is read as it is; it is copied only when
            // they are not (before the first tick).
            let probe: std::borrow::Cow<'_, World> =
                if w.regions.dirty || w.regions.region.is_empty() {
                    let mut p = w.clone();
                    regions::ensure(&mut p);
                    std::borrow::Cow::Owned(p)
                } else {
                    std::borrow::Cow::Borrowed(w)
                };
            if let Some(&(_, goal)) = enemies.iter().min_by_key(|&&(_, c)| dist2(c, home)) {
                for &id in self.of_role(w, Role::Army).iter() {
                    let Some(o) = w.obj(id) else { continue };
                    let Some(zone) = w.rules().unit(o.kind, o.type_index).map(|u| u.zone) else {
                        continue;
                    };
                    let mine = regions::reach_in(&probe, o.pos.cell(), zone);
                    let e = reach.entry(format!("{zone:?}")).or_default();
                    e.0 += 1;
                    e.1 += usize::from(
                        matches!(mine, Reach::Region(_))
                            && mine == regions::reach_in(&probe, goal, zone),
                    );
                }
            }
        }
        let _ = write!(
            s,
            "; army reaching the nearest seen enemy, by zone (units, reaching): {reach:?}"
        );
        s
    }
}

#[cfg(test)]
mod place_cell_tests {
    use super::*;
    use crate::{fixture, game::Game};

    /// The placement search as it was before M8 C4 part 2: every pass asks
    /// every spiral cell the whole test, the place order's conditions first
    /// and the free gap as it was before M8 C4 part 6.
    fn three_passes(s: &Script, w: &World, t: TypeRef) -> Option<CellXY> {
        let rings = if naval_building(w, t) {
            WIDE_RINGS
        } else {
            SPIRAL_RINGS
        };
        (0..=GAP).rev().find_map(|gap| {
            s.spiral(w, rings)
                .find(|&c| s.order_fits(w, t, c) && free_gap_as_before(s, w, t, c, gap))
        })
    }

    /// The free-gap test as it was before M8 C4 part 6: each object the
    /// house knows asked in turn.
    fn free_gap_as_before(s: &Script, w: &World, t: TypeRef, c: CellXY, gap: i32) -> bool {
        let cells = placement::foundation_cells(w, t.index, c);
        w.objects
            .values()
            .filter(|o| {
                o.on_map && (o.owner == Some(s.house) || shroud::explored(w, s.house, o.pos.cell()))
            })
            .all(|o| {
                let tl = o.pos.cell();
                if o.kind == Kind::Building {
                    let (fw, fh) = o.foundation;
                    cells.iter().all(|k| {
                        k.x < tl.x - gap
                            || k.x > tl.x + fw - 1 + gap
                            || k.y < tl.y - gap
                            || k.y > tl.y + fh - 1 + gap
                    })
                } else {
                    !cells.contains(&tl)
                }
            })
    }

    /// The skirmishes the placement tests play: a roomy base, a cramped one
    /// (where the gap narrows), a sea along one side and a strait (where a
    /// naval yard's wide spiral is mostly land and the cell test and the
    /// adjacency disagree).
    fn placement_maps() -> Vec<(&'static str, glasnost_map::Map)> {
        vec![
            ("synthetic", fixture::map()),
            ("synthetic-cramped", fixture::map_cramped(5)),
            ("synthetic-naval", fixture::map_naval()),
            ("synthetic-strait", fixture::map_strait()),
        ]
    }

    /// Our tooling for speed (M8 C4 part 6): a placement search for a house
    /// and a building type answers every cell of the map, inside its window
    /// and outside it, as the place order's conditions (S-0406 claims 3 to
    /// 6 and 12) and the cell test (claims 3 and 8) answer it asked afresh,
    /// at several points of a game, for every house.
    #[test]
    fn the_placement_search_answers_every_cell_as_the_place_order_and_the_cell_test() {
        let mut compared = 0;
        let mut legal = 0;
        let mut tested = 0;
        for (name, map) in placement_maps() {
            let mut g = Game::new(
                fixture::rules(),
                &map,
                name,
                fixture::catalogue(),
                fixture::setup(3),
            )
            .expect("the skirmish loads");
            for _ in 0..3 {
                for _ in 0..800 {
                    g.step();
                }
                let w = &g.world;
                let all: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).collect();
                for h in 0..w.houses.len() {
                    let house = HouseId(h as u8);
                    let s = Script::new(house, Plan::default());
                    for t in all_types(w)
                        .into_iter()
                        .filter(|t| t.kind == Kind::Building)
                    {
                        let rings = if naval_building(w, t) {
                            WIDE_RINGS
                        } else {
                            SPIRAL_RINGS
                        };
                        let window: Vec<CellXY> = s.spiral(w, rings).collect();
                        let search = placement::PlaceSearch::new(w, house, t, &window);
                        let test = placement::Test::order(house);
                        for &c in &all {
                            let want = placement::place_legal(w, house, t, c);
                            assert_eq!(
                                search.place_legal(w, c),
                                want,
                                "{name}, house {h}, {t:?}, {c:?}"
                            );
                            let want_cell = placement::cell_test(w, t.index, c, &test);
                            assert_eq!(
                                search.cell_test(w, c),
                                want_cell,
                                "{name}, house {h}, {t:?}, {c:?}"
                            );
                            compared += 1;
                            legal += usize::from(want);
                            tested += usize::from(want_cell);
                        }
                    }
                }
            }
        }
        assert!(legal > 0 && legal < compared, "{legal} of {compared}");
        assert!(tested > 0 && tested < compared, "{tested} of {compared}");
    }

    /// Our tooling for speed (M8 C4 parts 2 and 6): the search that asks
    /// each cell's legality once, through one placement search and the
    /// objects listed once, and the answers kept for a think, give every
    /// house the cell the three passes give, for every building type, at
    /// several points of a game, on each of the placement maps.
    #[test]
    fn the_kept_and_once_asked_placement_answers_match_the_three_passes() {
        let maps = placement_maps();
        let mut compared = 0;
        let mut found = 0;
        let mut unblocked = 0;
        for (name, map) in maps {
            let mut g = Game::new(
                fixture::rules(),
                &map,
                name,
                fixture::catalogue(),
                fixture::setup(3),
            )
            .expect("the skirmish loads");
            for _ in 0..4 {
                for _ in 0..600 {
                    g.step();
                }
                let w = &g.world;
                let houses = w.houses.len();
                for h in 0..houses {
                    let s = Script::new(HouseId(h as u8), Plan::default());
                    s.begin_think();
                    for t in all_types(w)
                        .into_iter()
                        .filter(|t| t.kind == Kind::Building)
                    {
                        let want = three_passes(&s, w, t);
                        assert_eq!(s.place_cell(w, t), want, "house {h}, type {t:?}");
                        assert_eq!(s.place_cell(w, t), want, "kept: house {h}, type {t:?}");
                        compared += 1;
                        found += usize::from(want.is_some());
                    }
                    // The clearing buildings and the tech climb, kept and
                    // asked afresh (a script outside a think keeps nothing).
                    let plain = Script::new(HouseId(h as u8), Plan::default());
                    for t in all_types(w) {
                        let can = tech::buildable(w, HouseId(h as u8), t);
                        assert_eq!(s.buildable(w, t), can, "house {h}, {t:?}");
                        assert_eq!(s.buildable(w, t), can, "kept: house {h}, {t:?}");
                        for depth in 0..=CLIMB_DEPTH {
                            let want = plain.unblocker(w, t, depth);
                            assert_eq!(s.unblocker(w, t, depth), want, "house {h}, {t:?}, {depth}");
                            unblocked += usize::from(want.is_some());
                        }
                    }
                    assert_eq!(s.climb(w), plain.climb(w), "house {h}");
                    s.end_think();
                    assert!(s.placed.0.borrow().is_none());
                    assert!(plain.placed.0.borrow().is_none());
                }
            }
        }
        assert!(
            compared > 0 && found > 0 && found < compared,
            "{found} of {compared}"
        );
        assert!(unblocked > 0);
    }

    /// The house's objects as [`Script::own`] listed them before batch 2.
    fn own_as_before(s: &Script, w: &World) -> Vec<ObjectId> {
        w.objects
            .values()
            .filter(|o| o.owner == Some(s.house) && o.on_map && o.health > 0)
            .map(|o| o.id)
            .collect()
    }

    /// [`Script::seen_enemies`] as before batch 2: the cloak asked of every
    /// object.
    fn seen_as_before(s: &Script, w: &World) -> Vec<(ObjectId, CellXY)> {
        let me = &w.houses[usize::from(s.house.0)];
        w.objects
            .values()
            .filter(|o| o.on_map && o.health > 0)
            .filter_map(|o| {
                let owner = o.owner?;
                let h = w.houses.get(usize::from(owner.0))?;
                let enemy = owner != s.house
                    && !me.allied_with(owner)
                    && h.role == glasnost_sim::world::HouseRole::Player;
                let c = o.pos.cell();
                // The view rule of #37: any explored cell of a building, no disguise shown.
                let seen =
                    crate::in_view(w, s.house, o.id) && !crate::shown_as_disguise(w, s.house, o.id);
                (enemy && seen).then_some((o.id, c))
            })
            .collect()
    }

    /// [`Script::home`] as before batch 2, for a script with no home kept
    /// yet, with the first building before the first object (design: own
    /// AI, #12).
    fn home_as_before(s: &Script, w: &World) -> Option<CellXY> {
        let own = own_as_before(s, w);
        own.iter()
            .find(|&&id| w.obj(id).is_some_and(|o| is_yard(w, o)))
            .or_else(|| {
                own.iter()
                    .find(|&&id| w.obj(id).is_some_and(|o| o.kind == Kind::Building))
            })
            .or(own.first())
            .and_then(|&id| w.obj(id))
            .map(|o| o.pos.cell())
    }

    /// The free-gap test as before batch 2: the house's known objects
    /// listed afresh, without `but`, for each test.
    fn free_but_as_before(
        s: &Script,
        w: &World,
        t: TypeRef,
        c: CellXY,
        but: Option<ObjectId>,
        gap: i32,
    ) -> bool {
        let cells = placement::foundation_cells(w, t.index, c);
        w.objects
            .values()
            .filter(|o| {
                o.on_map
                    && Some(o.id) != but
                    && (o.owner == Some(s.house) || shroud::explored(w, s.house, o.pos.cell()))
            })
            .all(|o| {
                let tl = o.pos.cell();
                if o.kind == Kind::Building {
                    let (fw, fh) = o.foundation;
                    cells.iter().all(|k| {
                        k.x < tl.x - gap
                            || k.x > tl.x + fw - 1 + gap
                            || k.y < tl.y - gap
                            || k.y > tl.y + fh - 1 + gap
                    })
                } else {
                    !cells.contains(&tl)
                }
            })
    }

    /// The fixture games the kept-list test plays: the placement maps, the
    /// islands, and the M6c, M7a and M7b duels (cloaked units, drainers,
    /// superweapons).
    fn kept_games() -> Vec<Game> {
        let mut games: Vec<Game> = placement_maps()
            .into_iter()
            .chain([("synthetic-islands", fixture::map_islands())])
            .map(|(name, map)| {
                Game::new(
                    fixture::rules(),
                    &map,
                    name,
                    fixture::catalogue(),
                    fixture::setup(3),
                )
                .expect("the skirmish loads")
            })
            .collect();
        games.push(
            Game::new(
                crate::fixture_m6c::rules(),
                &crate::fixture_m6c::map(),
                crate::fixture_m6c::MAP_NAME,
                fixture::catalogue(),
                crate::fixture_m6c::setup(2),
            )
            .expect("the M6c duel loads"),
        );
        games.push(
            Game::new(
                crate::fixture_m7a::rules(),
                &crate::fixture_m7a::map(),
                crate::fixture_m7a::MAP_NAME,
                fixture::catalogue(),
                crate::fixture_m7a::setup(17),
            )
            .expect("the M7a duel loads"),
        );
        games.push(
            Game::new(
                crate::fixture_m7b::rules(),
                &crate::fixture_m7b::map(),
                crate::fixture_m7b::MAP_NAME,
                fixture::catalogue(),
                crate::fixture_m7b::setup(11),
            )
            .expect("the M7b duel loads"),
        );
        games
    }

    /// Our tooling for speed (design: own AI, #52, #53, #57, #59 and #60):
    /// the house's objects, those of each role, the types it can build for
    /// each role, the enemies it sees, its home and the free-gap test
    /// (for every building type at every cell, with and without an object
    /// left out), kept for a think, answer as they did asked afresh, at
    /// several points of each fixture game, for every house, during a think
    /// and outside one.
    #[test]
    fn the_lists_kept_for_a_think_answer_as_asked_afresh() {
        let mut seen = 0;
        let mut free = 0;
        let mut tested = 0;
        let mut roles_found = 0;
        let mut candidates_found = 0;
        for mut g in kept_games() {
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                let all: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).collect();
                for h in 0..w.houses.len() {
                    let house = HouseId(h as u8);
                    let s = Script::new(house, Plan::default());
                    for thinking in [true, false] {
                        if thinking {
                            s.begin_think();
                        }
                        let own = own_as_before(&s, w);
                        let enemies = seen_as_before(&s, w);
                        for _ in 0..2 {
                            assert_eq!(&*s.own(w), own.as_slice(), "house {h}");
                            assert_eq!(&*s.seen_enemies(w), enemies.as_slice(), "house {h}");
                            assert_eq!(s.home(w), home_as_before(&s, w), "house {h}");
                        }
                        seen += enemies.len();
                        let plain = Script::new(house, Plan::default());
                        let roles = [
                            Role::Yard,
                            Role::Power,
                            Role::Refinery,
                            Role::Factory(FactoryKind::Infantry),
                            Role::Factory(FactoryKind::Vehicle),
                            Role::Harvester,
                            Role::Army,
                        ];
                        for _ in 0..2 {
                            for role in roles {
                                let units = plain.of_role(w, role);
                                assert_eq!(s.of_role(w, role), units, "house {h}, {role:?}");
                                roles_found += units.len();
                                let types = plain.candidates(w, role);
                                assert_eq!(s.candidates(w, role), types, "house {h}, {role:?}");
                                candidates_found += types.len();
                            }
                        }
                        let buts = [None, own.first().copied(), own.last().copied()];
                        for t in all_types(w)
                            .into_iter()
                            .filter(|t| t.kind == Kind::Building)
                            .take(3)
                        {
                            for &c in all.iter().step_by(5) {
                                for but in buts {
                                    for gap in 0..=GAP {
                                        let want = free_but_as_before(&s, w, t, c, but, gap);
                                        assert_eq!(
                                            s.free_gap(w, t, c, but, gap),
                                            want,
                                            "house {h}, {t:?}, {c:?}, {but:?}, gap {gap}"
                                        );
                                        tested += 1;
                                        free += usize::from(want);
                                    }
                                }
                            }
                        }
                        if thinking {
                            s.end_think();
                        }
                    }
                }
            }
        }
        assert!(seen > 0, "no enemy seen");
        assert!(free > 0 && free < tested, "{free} of {tested}");
        assert!(roles_found > 0 && candidates_found > 0);
    }

    /// [`Script::fields`] as before #58: the explored resource cells and the
    /// worked ones in ordered sets.
    fn fields_as_before(s: &Script, w: &World) -> Fields {
        let Some(home) = s.home(w) else {
            return Fields::default();
        };
        let centres = s.field_centres(w);
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        let ore: BTreeSet<(i32, i32)> = w
            .cells
            .grid
            .iter()
            .map(|(c, _)| c)
            .filter(|&c| {
                w.cells.usable(c)
                    && resource::resource_at(w, c).is_some()
                    && shroud::explored(w, s.house, c)
            })
            .map(|c| (c.y, c.x))
            .collect();
        let mut worked: BTreeSet<(i32, i32)> = ore
            .iter()
            .copied()
            .filter(|&(y, x)| {
                centres
                    .iter()
                    .any(|&m| dist2(m, CellXY::new(x, y)) <= reach)
            })
            .collect();
        let mut todo: Vec<(i32, i32)> = worked.iter().copied().collect();
        while let Some((y, x)) = todo.pop() {
            for dy in -FIELD_GAP - 1..=FIELD_GAP + 1 {
                for dx in -FIELD_GAP - 1..=FIELD_GAP + 1 {
                    let n = (y + dy, x + dx);
                    if ore.contains(&n) && worked.insert(n) {
                        todo.push(n);
                    }
                }
            }
        }
        let enemy_starts = s.enemy_starts(w);
        let own_half: Vec<CellXY> = ore
            .difference(&worked)
            .map(|&(y, x)| CellXY::new(x, y))
            .filter(|&c| enemy_starts.iter().all(|&t| dist2(c, home) < dist2(c, t)))
            .collect();
        Fields {
            explored: ore.len(),
            worked: worked.len(),
            own_half: own_half.len(),
            far: own_half
                .into_iter()
                .min_by_key(|&c| (dist2(c, home), c.y, c.x)),
        }
    }

    /// [`Script::field_cell`] as before #58: every cell of the map read.
    fn field_cell_as_before(s: &Script, w: &World, from: CellXY) -> Option<CellXY> {
        w.cells
            .grid
            .iter()
            .map(|(c, _)| c)
            .filter(|&c| {
                w.cells.usable(c)
                    && shroud::explored(w, s.house, c)
                    && resource::resource_at(w, c).is_some()
            })
            .min_by_key(|&c| (dist2(c, from), c.y, c.x))
    }

    /// [`Script::ore_goal`] as before #58: every cell of the map read, the
    /// goal searched at each call.
    fn ore_goal_as_before(s: &Script, w: &World) -> Option<CellXY> {
        let home = s.home(w)?;
        let reach = s.harvester_reach(w, home);
        let mut ore: Vec<CellXY> = w
            .cells
            .grid
            .iter()
            .map(|(c, _)| c)
            .filter(|&c| {
                w.cells.usable(c)
                    && resource::resource_at(w, c).is_some()
                    && shroud::explored(w, s.house, c)
                    && (reach.is_empty()
                        || reach
                            .iter()
                            .any(|&(z, r)| regions::reach_in(w, c, z) == Reach::Region(r)))
            })
            .collect();
        ore.sort_by_key(|&c| (dist2(c, home), c.y, c.x));
        let reach = i64::from(FIELD_REACH) * i64::from(FIELD_REACH);
        let rich = |c: CellXY| {
            ore.iter().filter(|&&o| dist2(o, c) <= reach).count() >= CELLS_PER_HARVESTER
        };
        ore.iter()
            .copied()
            .find(|&c| rich(c))
            .or_else(|| ore.first().copied())
    }

    /// Our tooling for speed (design: own AI, #58): the field answers read
    /// off the explored resource cells listed once a think (the far field
    /// joined on a dense map, the nearest field cell, the refinery's goal,
    /// the harvesters wanted and the field refinery's want) answer as the
    /// scans of the whole map did, at several points of each fixture game,
    /// for every house, during a think and outside one.
    #[test]
    fn the_field_answers_match_the_map_scans() {
        let mut explored = 0;
        let mut far = 0;
        let mut goals = 0;
        for mut g in kept_games() {
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                let froms: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).step_by(211).collect();
                for h in 0..w.houses.len() {
                    let house = HouseId(h as u8);
                    let s = Script::new(house, Plan::default());
                    for thinking in [true, false] {
                        if thinking {
                            s.begin_think();
                        }
                        let plain = Script::new(house, Plan::default());
                        for _ in 0..2 {
                            let want = fields_as_before(&s, w);
                            assert_eq!(s.fields(w), want, "house {h}");
                            explored += want.explored;
                            far += usize::from(want.far.is_some());
                            for &from in &froms {
                                assert_eq!(
                                    s.field_cell(w, from),
                                    field_cell_as_before(&s, w, from),
                                    "house {h}, {from:?}"
                                );
                            }
                            let goal = ore_goal_as_before(&s, w);
                            assert_eq!(s.ore_goal(w), goal, "house {h}");
                            goals += usize::from(goal.is_some());
                            assert_eq!(
                                s.harvesters_wanted(w),
                                plain.harvesters_wanted(w),
                                "house {h}"
                            );
                            assert_eq!(s.field_refinery(w), plain.field_refinery(w), "house {h}");
                        }
                        if thinking {
                            s.end_think();
                        }
                    }
                }
            }
        }
        assert!(
            explored > 0 && far > 0 && goals > 0,
            "{explored}, {far}, {goals}"
        );
    }

    /// Our tooling for speed (design: own AI, #52): every building the
    /// tech climb's search gives, for every type at every depth, is one of
    /// [`Script::climbable`], so that while the lines of all of them and of
    /// the power plants are busy ([`Script::climb_lines_busy`]) neither the
    /// climb's nor the base walk's building could be ordered; at several
    /// points of each fixture game, for every house.
    #[test]
    fn every_climb_answer_is_a_climbable_building() {
        let mut answers = 0;
        let mut busy = 0;
        for mut g in kept_games() {
            let climbable = Script::climbable(&g.world);
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                for h in 0..w.houses.len() {
                    let s = Script::new(HouseId(h as u8), Plan::default());
                    s.begin_think();
                    for t in all_types(w) {
                        for depth in 0..=CLIMB_DEPTH {
                            if let Some(b) = s.unblocker(w, t, depth) {
                                assert!(
                                    climbable.contains(&b),
                                    "house {h}, {t:?}, depth {depth}: {b:?}"
                                );
                                answers += 1;
                            }
                        }
                    }
                    if s.climb_lines_busy(w) {
                        busy += 1;
                        assert!(s.climb(w).is_none_or(|t| s.busy(w, t)), "house {h}");
                        assert!(
                            s.candidates(w, Role::Power)
                                .iter()
                                .copied()
                                .all(|t| s.busy(w, t)),
                            "house {h}"
                        );
                    }
                    s.end_think();
                }
            }
        }
        assert!(answers > 0 && busy > 0, "{answers} answers, {busy} busy");
    }

    /// Design: own AI (#60). The kept [`Script::startable`] gives
    /// [`crate::startable`]'s answer for every type, asked twice in a think
    /// (the second answer kept) and outside one, at several points of each
    /// fixture game, for every house.
    #[test]
    fn the_kept_startable_answer_is_the_plain_one() {
        let mut yes = 0;
        let mut no = 0;
        for mut g in kept_games() {
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                for h in 0..w.houses.len() {
                    let house = HouseId(h as u8);
                    let s = Script::new(house, Plan::default());
                    let plain = Script::new(house, Plan::default());
                    s.begin_think();
                    for t in all_types(w) {
                        let want = crate::startable(w, house, t);
                        assert_eq!(s.startable(w, t), want, "house {h}, {t:?}");
                        assert_eq!(s.startable(w, t), want, "kept: house {h}, {t:?}");
                        assert_eq!(plain.startable(w, t), want, "plain: house {h}, {t:?}");
                        if want {
                            yes += 1;
                        } else {
                            no += 1;
                        }
                    }
                    s.end_think();
                }
            }
        }
        assert!(yes > 0 && no > 0, "{yes} startable, {no} not");
    }

    /// Our tooling for speed (design: own AI, #64): whether the house knows
    /// a field, kept for a think, is the answer of a scan of the map, and
    /// the answer of a script outside a think.
    #[test]
    fn the_kept_field_answer_is_the_scan_of_the_map() {
        let mut known = 0;
        for mut g in kept_games() {
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                for h in 0..w.houses.len() {
                    let house = HouseId(h as u8);
                    let want = w.cells.grid.iter().any(|(c, _)| {
                        resource::resource_at(w, c).is_some() && shroud::explored(w, house, c)
                    });
                    let s = Script::new(house, Plan::default());
                    assert_eq!(s.knows_field(w), want, "plain: house {h}");
                    s.begin_think();
                    assert_eq!(s.knows_field(w), want, "house {h}");
                    assert_eq!(s.knows_field(w), want, "kept: house {h}");
                    s.end_think();
                    known += usize::from(want);
                }
            }
        }
        assert!(known > 0, "{known} known");
    }

    /// Our tooling for speed (design: own AI, AP1's seam): the one pass's
    /// list for each house is the house's own scan, and a think given it
    /// answers [`Script::own`] as a think that scans.
    #[test]
    fn the_lists_of_one_pass_are_each_houses_own_scan() {
        let mut listed = 0;
        let mut left_out = 0;
        for mut g in kept_games() {
            for _ in 0..3 {
                for _ in 0..900 {
                    g.step();
                }
                let w = &g.world;
                let by = own_by_house(w);
                assert_eq!(by.len(), w.houses.len());
                for (h, list) in by.iter().enumerate() {
                    let house = HouseId(h as u8);
                    let s = Script::new(house, Plan::default());
                    let want = s.scan_own(w);
                    assert_eq!(*list, want, "house {h}");
                    s.begin_think_with_own(list.clone().into());
                    assert_eq!(&*s.own(w), want.as_slice(), "given: house {h}");
                    s.end_think();
                    s.begin_think();
                    assert_eq!(&*s.own(w), want.as_slice(), "scanned: house {h}");
                    s.end_think();
                    listed += want.len();
                    left_out += w
                        .objects
                        .values()
                        .filter(|o| o.owner == Some(house) && !counts_as_own(o))
                        .count();
                }
            }
        }
        assert!(listed > 0, "{listed} listed");
        assert!(left_out > 0, "{left_out} left out");
    }
}

#[cfg(test)]
mod search_grid_tests {
    use super::*;
    use crate::fixture;
    use glasnost_sim::load::new_game;

    /// #540 and #546: the stepped search grid holds the cells the whole-map
    /// filter held, in the same order, on maps of several shapes and for
    /// the steps the scripts use.
    #[test]
    fn the_stepped_grid_is_the_filtered_map() {
        let maps = [
            fixture::map(),
            fixture::map_naval(),
            fixture::map_islands(),
            fixture::map_strait(),
            fixture::map_diagonal(),
        ];
        for map in maps {
            let w = new_game(
                fixture::rules(),
                &map,
                fixture::catalogue(),
                &fixture::setup(5),
            )
            .expect("the skirmish loads");
            // nocite: test data of our own (the scripts' steps and others)
            for step in [1, 2, 5, 6, 7, 8, 13] {
                let want: Vec<CellXY> = w
                    .cells
                    .grid
                    .iter()
                    .map(|(c, _)| c)
                    .filter(|c| c.x % step == 0 && c.y % step == 0)
                    .collect();
                assert!(!want.is_empty());
                assert_eq!(search_grid(&w, step), want, "step {step}");
            }
        }
    }
}

#[cfg(test)]
mod handed_tests {
    use super::*;
    use crate::{fixture, game::Game};

    fn kept<T>(s: &Script, f: impl Fn(&Kept) -> T) -> T {
        f(s.placed.0.borrow().as_ref().expect("a think runs"))
    }

    // spec: S-0407 claims 1, 4, 8, 9 and 16. The planning snapshot
    // must count more than the live units supplied by the caller.
    #[test]
    fn planning_presence_matches_direct_queries_and_expires() {
        use glasnost_sim::{deathmatch as dm, rules::Behaviour, testkit};
        let mut rules = fixture::ruleset();
        let plant = &mut rules.sim.buildings.get_mut("POWERPLANT").unwrap().econ;
        plant.build_limit = Some(1);
        plant.prerequisite = Some(vec!["REFINERY".into()]);
        let mut w = testkit::game_with(&rules, 32, 1);
        let yard = testkit::spawn(&mut w, Kind::Building, "YARD", 0, CellXY::new(25, 32), 0);
        let id = testkit::spawn(
            &mut w,
            Kind::Building,
            "POWERPLANT",
            0,
            CellXY::new(30, 32),
            0,
        );
        let plant = tech::type_of(w.obj(id).unwrap());
        let h = HouseId(0);
        let s = Script::new(h, Plan::default());
        let check = |w: &World| {
            assert!(s.presence(w).is_none());
            s.begin_think_with_own(Arc::default());
            let counts = s.presence(w).unwrap();
            for t in all_types(w) {
                assert_eq!(s.buildable(w, t), tech::buildable(w, h, t), "{t:?}");
                assert_eq!(s.at_limit(w, t), tech::refused_at_issue(w, h, t), "{t:?}");
                assert_eq!(s.present_count(w, t), tech::present_count(w, h, t), "{t:?}");
                assert_eq!(
                    counts.unmet_prerequisites(w, t),
                    tech::unmet_prerequisites(w, h, t),
                    "{t:?}"
                );
            }
            assert!(Arc::ptr_eq(&counts, &s.presence(w).unwrap()));
            s.end_think();
        };
        w.obj_mut(id).unwrap().health = 0;
        assert_eq!(tech::present_count(&w, h, plant), 1);
        check(&w);
        w.obj_mut(id).unwrap().on_map = false;
        assert_eq!(tech::present_count(&w, h, plant), 0);
        assert!(tech::refused_at_issue(&w, h, plant));
        check(&w);
        w.obj_mut(yard).unwrap().econ.secret = Some(plant);
        assert!(tech::buildable(&w, h, plant));
        check(&w);
        w.obj_mut(yard).unwrap().beh.queued = Some(Behaviour::Selling);
        assert!(!tech::buildable(&w, h, plant));
        check(&w);
        w.obj_mut(yard).unwrap().beh.queued = None;
        w.obj_mut(yard).unwrap().econ.secret = None;
        w.econ.settings.mode = dm::Mode::Deathmatch(vec![dm::Commander::default()]);
        check(&w);
    }

    /// A think's answers handed on (#543): those of the world and the house
    /// are kept, the plan's when the names match, and the script's own
    /// (its home and placements) and the think's flags start afresh; the
    /// kept answers are those a script asked afresh gives.
    #[test]
    fn a_handed_think_keeps_only_the_world_answers() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            fixture::setup(3),
        )
        .expect("the skirmish loads");
        for _ in 0..1200 {
            g.step();
        }
        let w = &g.world;
        let h = HouseId(0);
        let types = all_types(w);
        let giver = Script::new(h, Plan::default());
        let ask = |s: &Script| {
            s.own(w);
            s.own_summary(w);
            s.seen_enemies(w);
            s.known_objects(w);
            s.blocked(w);
            s.explored_ore(w);
            s.knows_field(w);
            s.home(w);
            s.of_role(w, Role::Army);
            s.candidates(w, Role::Army);
            for &t in &types {
                s.startable(w, t);
                s.at_limit(w, t);
                if t.kind == Kind::Building {
                    s.place_cell(w, t);
                }
            }
            s.unblocker(w, types[0], 0);
        };
        giver.begin_think();
        giver.stay_on_home_field();
        giver.spend_less_alone();
        ask(&giver);
        assert!(kept(&giver, |k| k.home.is_some() && !k.cells.is_empty()));

        // The same names and same home: world, plan, and home-keyed answers are
        // kept while think flags and climbed start afresh.
        let same = Script::new(h, Plan::default());
        same.begin_think_handed(w, &giver, giver.end_think_handing(), ThinkInput::None);
        assert!(giver.placed.0.borrow().is_none());
        assert!(kept(&same, |k| {
            k.climbed.is_none() && !k.home_field_only && !k.less_alone && k.field_refinery.is_none()
        }));
        assert!(kept(&same, |k| {
            k.own.is_some()
                && k.own_summary.is_some()
                && k.presence.is_some()
                && k.seen.is_some()
                && k.known.is_some()
                && k.blocked.is_some()
                && k.ore.is_some()
                && k.knows_field.is_some()
                && k.home.is_some()
                && !k.cells.is_empty()
                && !k.unblockers.is_empty()
                && !k.buildable.is_empty()
                && !k.limited.is_empty()
                && !k.startable.is_empty()
                && !k.roles.is_empty()
                && !k.candidates.is_empty()
        }));
        let fresh = Script::new(h, Plan::default());
        assert_eq!(same.own(w), fresh.own(w));
        assert_eq!(same.seen_enemies(w), fresh.seen_enemies(w));
        assert_eq!(same.home(w), fresh.home(w));
        assert_eq!(same.of_role(w, Role::Army), fresh.of_role(w, Role::Army));
        assert_eq!(
            same.candidates(w, Role::Army),
            fresh.candidates(w, Role::Army)
        );
        assert_eq!(same.knows_field(w), fresh.knows_field(w));
        for &t in &types {
            assert_eq!(same.startable(w, t), fresh.startable(w, t), "{t:?}");
            assert_eq!(same.at_limit(w, t), fresh.at_limit(w, t), "{t:?}");
            if t.kind == Kind::Building {
                assert_eq!(same.place_cell(w, t), fresh.place_cell(w, t), "{t:?}");
            }
        }
        same.end_think();

        // Different `home_cell` that still resolves to the same home (one yard)
        // keeps home-dependent answers and matches a fresh script.
        let giver = Script::new(h, Plan::default());
        giver.begin_think();
        ask(&giver);
        let mut same_resolved = Script::new(h, Plan::default());
        same_resolved.home_cell = Some(CellXY::new(99, 99));
        let mut fresh_resolved = Script::new(h, Plan::default());
        fresh_resolved.home_cell = Some(CellXY::new(99, 99));
        same_resolved.begin_think_handed(w, &giver, giver.end_think_handing(), ThinkInput::None);
        assert_eq!(same_resolved.home(w), fresh_resolved.home(w));
        same_resolved.end_think();

        // Genuinely different resolved home (no yard, so a kept `home_cell`
        // differs from the first building): home-dependent answers start afresh.
        let mut w_no_yard = w.clone();
        let yards: Vec<ObjectId> = w_no_yard
            .objects
            .values()
            .filter(|o| o.owner == Some(h) && is_yard(&w_no_yard, o))
            .map(|o| o.id)
            .collect();
        for id in yards {
            w_no_yard.objects.remove(&id);
        }
        let giver = Script::new(h, Plan::default());
        giver.begin_think();
        giver.own(&w_no_yard);
        giver.home(&w_no_yard);
        giver.unblocker(&w_no_yard, types[0], 0);
        for &t in &types {
            if t.kind == Kind::Building {
                giver.place_cell(&w_no_yard, t);
            }
        }
        let mut diff_home = Script::new(h, Plan::default());
        diff_home.home_cell = Some(CellXY::new(99, 99));
        diff_home.begin_think_handed(
            &w_no_yard,
            &giver,
            giver.end_think_handing(),
            ThinkInput::None,
        );
        assert!(kept(&diff_home, |k| {
            k.home.is_none()
                && k.cells.is_empty()
                && k.unblockers.is_empty()
                && k.ore_goal.is_none()
                && k.water_goal.is_none()
                && k.refinery_cells.is_empty()
                && k.wanted.is_none()
                && k.own.is_some()
        }));
        assert_eq!(diff_home.home(&w_no_yard), Some(CellXY::new(99, 99)));
        diff_home.end_think();

        // Other names: the plan's answers start afresh too.
        let giver = Script::new(h, Plan::default());
        giver.begin_think();
        ask(&giver);
        let mut plan = Plan::default();
        plan.names.army = vec!["other".into()];
        let other = Script::new(h, plan);
        other.begin_think_handed(w, &giver, giver.end_think_handing(), ThinkInput::None);
        assert!(kept(&other, |k| k.roles.is_empty()
            && k.candidates.is_empty()
            && k.ore_goal.is_none()
            && k.refinery_cells.is_empty()
            && k.wanted.is_none()
            && k.own.is_some()));
        other.end_think();

        // Another house: nothing is kept.
        let giver = Script::new(h, Plan::default());
        giver.begin_think();
        ask(&giver);
        let them = Script::new(HouseId(1), Plan::default());
        them.begin_think_handed(w, &giver, giver.end_think_handing(), ThinkInput::None);
        assert!(kept(&them, |k| k.own.is_none() && k.buildable.is_empty()));
        them.end_think();
    }
}

#[cfg(test)]
mod can_attack_tests {
    use super::*;
    use glasnost_sim::testkit::{self, mid, spawn};

    const SIZE: i32 = 32;

    // spec: S-0301 claim 9 (the own AI's lasting test, our design, PLAN §4.7: the firing rules must not rule the target illegal; reasons of the moment, reloading among them, do not count), S-0304 claim 1 (a versus value of exactly zero: illegal, S-0301 claim 9 rank 9) and S-0304 claim 2 (rearming comes before illegal; without force-fire the attack cursor does not appear on such an object)
    #[test]
    fn a_reloading_unit_cannot_attack_a_target_its_weapon_may_not_hurt() {
        let mut r = testkit::combat_ruleset();
        // The gun's warhead does nothing to class light (index 3, the cart's).
        r.sim
            .warheads
            .get_mut("HE")
            .unwrap()
            .verses
            .as_mut()
            .unwrap()[3] = glasnost_rules::sim::Decimal("0".into());
        let mut w = testkit::game_with(&r, SIZE, 7);
        let tank = spawn(&mut w, Kind::Vehicle, "CRUSHER", 0, mid(SIZE, 0, 0), 0);
        let cart = spawn(&mut w, Kind::Vehicle, "CART", 1, mid(SIZE, 3, 0), 0);
        let heavy = spawn(&mut w, Kind::Vehicle, "CRUSHER", 1, mid(SIZE, 0, 3), 0);
        assert!(!can_attack(&w, tank, cart));
        assert!(can_attack(&w, tank, heavy));
        let tick = w.tick;
        w.obj_mut(tank).unwrap().combat.rearm_until = tick + 50;
        assert!(!can_attack(&w, tank, cart));
        assert!(can_attack(&w, tank, heavy));
    }
}

#[cfg(test)]
mod unseen_cell_tests {
    use super::*;
    use crate::{fixture, game::Game};
    use glasnost_sim::testkit;

    // design: own AI (#10) and S-0212 claim 4 (reach regions): the wave's search cell, once the enemy starts are cleared, is one its lead unit can go to; a cell in the middle of a lake (or on an island in it) stays unseen from the shore and was picked again on every think
    #[test]
    fn the_search_cell_is_one_the_wave_can_reach() {
        let centre = fixture::at(-fixture::START_DX, -12);
        let mut m = fixture::map();
        let cells: Vec<CellXY> = m.cells.iter().map(|(c, _)| c).collect();
        for c in cells {
            let d = (c.x - centre.x).abs().max((c.y - centre.y).abs());
            if (2..=9).contains(&d)
                && let Some(cell) = m.cells.get_mut(c)
            {
                cell.tile = fixture::WATER_TILE;
                cell.overlay = glasnost_map::NO_OVERLAY;
            }
        }
        let g = Game::new(
            fixture::rules(),
            &m,
            "synthetic-lake",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the lake skirmish loads");
        let mut w = g.world.clone();
        let at = fixture::at(-fixture::START_DX + 4, 4);
        let tank = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, at, 0);
        let zone = w
            .rules()
            .unit(Kind::Vehicle, w.obj(tank).unwrap().type_index)
            .unwrap()
            .zone;
        let home = regions::reach_in(&w, at, zone);
        assert!(matches!(home, Reach::Region(_)));
        let s = Script::new(HouseId(0), fixture::plan());
        // The scene: the nearest unseen search cell is one the tank cannot reach.
        let nearest = w
            .cells
            .grid
            .iter()
            .map(|(c, _)| c)
            .filter(|c| c.x % SEARCH_STEP == 0 && c.y % SEARCH_STEP == 0)
            .filter(|&c| w.cells.usable(c) && !shroud::seen(&w, HouseId(0), c))
            .min_by_key(|&c| (dist2(c, centre), c.y, c.x))
            .expect("an unseen cell");
        assert_ne!(regions::reach_in(&w, nearest, zone), home, "{nearest:?}");
        let c = s.unseen_cell(&w, centre, tank).expect("a search cell");
        assert_eq!(regions::reach_in(&w, c, zone), home, "{c:?}");
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;
    use crate::{fixture, game::Game};
    use glasnost_sim::testkit;

    // design: own AI (#27): the goal of the ferry, the rally points and the teleport's landing is a start the house has not seen empty (explored, no enemy building by it: S-0409 claims 9 and 19); once it has seen every start empty it knows of no enemy base, and they aim at none. They aimed at the starts in turn, each one empty, while the waves searched the unseen cells.
    #[test]
    fn a_start_seen_empty_is_no_goal() {
        let map = fixture::map();
        let g = Game::new(
            fixture::rules(),
            &map,
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the skirmish loads");
        let mut w = g.world.clone();
        let gone: Vec<ObjectId> = w
            .objects
            .values()
            .filter(|o| o.owner.is_some_and(|h| h != HouseId(0)))
            .map(|o| o.id)
            .collect();
        for id in gone {
            glasnost_sim::objects::remove(&mut w, id);
        }
        let mut s = Script::new(HouseId(0), Plan::default());
        s.set_starts(&w, &crate::skirmish::start_cells(&map));
        let targets = s.enemy_starts(&w);
        assert!(!targets.is_empty());
        assert_eq!(s.attack_goal(&w), Some(targets[0]), "a start not explored");
        for &c in targets.iter() {
            shroud::area_reveal(
                &mut w,
                HouseId(0),
                glasnost_sim::world::Pos::centre(c, 0),
                6,
            );
        }
        assert_eq!(s.attack_goal(&w), None, "every start seen empty");
        assert_eq!(s.base_goal(&w), None, "every start seen empty");
    }

    // design: own AI (#27): the house's own start is no wave target when its base unit stands more than five cells off it (bases off, or the unit placed off its waypoint): it was the first target
    #[test]
    fn the_own_start_is_no_target_when_the_base_unit_stands_off_it() {
        let map = fixture::map();
        let g = Game::new(
            fixture::rules(),
            &map,
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the skirmish loads");
        let mut w = g.world.clone();
        let starts = crate::skirmish::start_cells(&map);
        let own: Vec<ObjectId> = w
            .objects
            .values()
            .filter(|o| o.owner == Some(HouseId(0)) && o.on_map)
            .map(|o| o.id)
            .collect();
        let first = w.obj(own[0]).expect("house 0's first object").pos.cell();
        let mine = *starts
            .iter()
            .min_by_key(|&&s| dist2(s, first))
            .expect("a start");
        for id in own {
            glasnost_sim::objects::remove(&mut w, id);
        }
        testkit::spawn(
            &mut w,
            Kind::Vehicle,
            "MASON",
            0,
            CellXY::new(mine.x + 8, mine.y),
            0,
        );
        let mut s = Script::new(HouseId(0), Plan::default());
        s.set_starts(&w, &starts);
        let targets = s.enemy_starts(&w);
        assert!(!targets.contains(&mine), "{targets:?} holds {mine:?}");
        assert_eq!(targets.len(), starts.len() - 1, "{targets:?}");
    }
}

#[cfg(test)]
mod income_tests {
    use super::*;
    use crate::{fixture, game::Game};
    use glasnost_sim::testkit;

    /// The fixture skirmish's world and a cell by house 0's first object.
    fn world() -> (World, CellXY) {
        let g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the skirmish loads");
        let w = g.world.clone();
        let home = w
            .objects
            .values()
            .find(|o| o.owner == Some(HouseId(0)) && o.on_map)
            .map(|o| o.pos.cell())
            .expect("house 0 has an object");
        (w, CellXY::new(home.x + 4, home.y + 4))
    }

    // spec: S-0009 claim 2. Sparse cached ore must agree with the local disk
    // even when a loaded home is beyond signed subtraction range.
    #[test]
    fn cached_ore_is_far_from_an_off_map_home() {
        let (w, _) = world();
        for (home, ore) in [
            (CellXY::new(i32::MIN + 50, 32), CellXY::new(60, 32)),
            (CellXY::new(32, i32::MIN + 50), CellXY::new(32, 60)),
            (CellXY::new(i32::MAX, 32), CellXY::new(60, 32)),
            (CellXY::new(32, i32::MIN), CellXY::new(32, 60)),
        ] {
            let mut s = Script::new(HouseId(0), fixture::plan());
            s.home_cell = Some(home);
            s.begin_think_with_own(Arc::from([]));
            assert_eq!(s.home(&w), Some(home));
            let local = s.find_harvesters_wanted(&w);
            s.placed.0.borrow_mut().as_mut().unwrap().ore = Some(Arc::from([(ore, true)]));
            assert_eq!(s.find_harvesters_wanted(&w), local);
            s.end_think();
        }
    }

    // nocite: design. Both public calls release their own answers and
    // leave the caller's memo intact when they are part of a larger think.
    #[test]
    fn script_and_special_respect_the_callers_think() {
        let (w, _) = world();
        let mut standalone = Script::new(HouseId(0), fixture::plan());
        let mut nested = standalone.clone();
        let mut expected = standalone.think(&w);
        assert!(!standalone.placed.thinking());
        crate::special::Special::default().think(&standalone, &w, &mut expected);
        assert!(!standalone.placed.thinking());

        let roster = TickRoster::new(&w);
        nested.begin_think_with_roster(Arc::clone(&roster));
        let mut actual = nested.think(&w);
        assert!(Arc::ptr_eq(&nested.tick_roster().unwrap(), &roster));
        crate::special::Special::default().think(&nested, &w, &mut actual);
        assert!(Arc::ptr_eq(&nested.tick_roster().unwrap(), &roster));
        nested.end_think();
        assert_eq!(actual, expected);
    }

    // design: own AI (#50): an item started and done between two thinks was paid for (S-0404 claim 4), so its price is no lost income
    #[test]
    fn an_item_made_between_two_thinks_is_no_lost_income() {
        let (mut w, at) = world();
        let house = HouseId(0);
        let mut s = Script::new(house, Plan::default());
        let c0 = w.houses[0].credits;
        s.watch.credits = c0;
        s.watch_income(&w);
        assert_eq!(s.watch.earned, 0);
        // Before the next think: a load pays 300 and a tank is bought and
        // made for 700, never seen on its line.
        let tank = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, at, 0);
        w.obj_mut(tank).unwrap().econ.start_price = Some(700);
        w.houses[0].credits = c0 + 300 - 700;
        w.tick += THINK_PERIOD;
        s.watch_income(&w);
        assert_eq!(s.watch.earned, 300);
    }

    // design: own AI (#50): the refund of a building the house sold (S-0408 claim 1) is no income
    #[test]
    fn a_sale_refund_is_no_income() {
        let (mut w, at) = world();
        let house = HouseId(0);
        let b = testkit::spawn(&mut w, Kind::Building, "REFINERY", 0, at, 0);
        w.obj_mut(b).unwrap().econ.sale = Some(sell::Sale::default());
        let mut s = Script::new(house, Plan::default());
        let c0 = w.houses[0].credits;
        s.watch.credits = c0;
        s.watch_income(&w);
        let refund = sell::refund(&w, house, tech::type_of(w.obj(b).unwrap()));
        assert!(refund > 0);
        glasnost_sim::objects::remove(&mut w, b);
        w.houses[0].credits = c0 + refund;
        w.tick += THINK_PERIOD;
        s.watch_income(&w);
        assert_eq!(s.watch.earned, 0);
    }
}

#[cfg(test)]
mod unblocker_tests {
    use super::*;
    use crate::{fixture, game::Game};

    /// Gives infantry type `t` the prerequisite list `prereq`.
    fn needing(w: &mut World, t: u32, prereq: Vec<tech::Prereq>) {
        let mut r = (*w.rules_arc()).clone();
        r.econ.tech.infantry[t as usize].prereq = prereq;
        w.rules = Some(std::sync::Arc::new(r));
    }

    // design: own AI (#49): a type with a blocker that no building clears (an upgrade or an unknown name, S-0407 claim 8 (d)) is never unblocked, so no building is climbed for it
    #[test]
    fn a_type_with_a_blocker_nothing_clears_has_no_unblocker() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the skirmish loads");
        for _ in 0..900 {
            g.step();
        }
        let mut w = g.world.clone();
        let house = HouseId(0);
        let s = Script::new(house, Plan::default());
        // The scene: a building the house lacks and can build and place now.
        let b = (0..w.rules().buildings.len() as u32)
            .map(|index| TypeRef {
                kind: Kind::Building,
                index,
            })
            .find(|&b| {
                tech::present_count(&w, house, b) == 0 && s.buildable(&w, b) && s.placeable(&w, b)
            })
            .expect("a building the house can add");
        let t = (0..w.rules().infantry.len() as u32)
            .find(|&index| {
                let t = TypeRef {
                    kind: Kind::Infantry,
                    index,
                };
                tech::unmet_prerequisites(&w, house, t).is_some()
            })
            .expect("an infantry type no other condition refuses");
        let infantry = TypeRef {
            kind: Kind::Infantry,
            index: t,
        };
        needing(&mut w, t, vec![tech::Prereq::Building(b.index)]);
        let s = Script::new(house, Plan::default());
        assert_eq!(s.unblocker(&w, infantry, CLIMB_DEPTH), Some(b));
        needing(
            &mut w,
            t,
            vec![tech::Prereq::Building(b.index), tech::Prereq::Unmet],
        );
        let s = Script::new(house, Plan::default());
        assert_eq!(s.unblocker(&w, infantry, CLIMB_DEPTH), None);
    }
}

/// Timing probe for perf batch PA2 (#546): the search-grid scans of the
/// scout and the wave, and the spirals of `place_near` and `place_toward`,
/// on the m7b map. A release probe, ignored by default; run with
/// `cargo test --release -p glasnost-ai --lib pa2_cost -- --ignored --nocapture`.
/// It prints a digest of the answers, which must not change.
#[cfg(test)]
mod pa2_cost {
    use super::*;
    use crate::{fixture, game::Game};
    use glasnost_sim::testkit;

    #[test]
    #[ignore = "a timing probe for #546; run it in release by hand"]
    // A local timing probe: reads the host clock and prints, outside the simulation.
    #[allow(
        clippy::disallowed_types,
        clippy::disallowed_methods,
        clippy::disallowed_macros
    )]
    fn pa2_cost_scout_place() {
        let map = crate::fixture_m7b::map();
        let g = Game::new(
            crate::fixture_m7b::rules(),
            &map,
            crate::fixture_m7b::MAP_NAME,
            fixture::catalogue(),
            crate::fixture_m7b::setup(11),
        )
        .expect("the skirmish loads");
        let mut w = g.world.clone();
        let mut s = Script::new(HouseId(0), Plan::default());
        s.set_starts(&w, &crate::skirmish::start_cells(&map));
        let home = s.home(&w).expect("a home");
        // nocite: our own probe's numbers (forty tanks by the yard)
        let spots: Vec<CellXY> = search_grid(&w, 2)
            .into_iter()
            .filter(|&c| w.cells.usable(c) && dist2(c, home) < 400)
            .take(40)
            .collect();
        let units: Vec<ObjectId> = spots
            .iter()
            .map(|&c| testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, c, 0))
            .collect();
        let w = &w;
        let mut answers: Vec<Option<CellXY>> = Vec::new();
        s.begin_think();
        let t = std::time::Instant::now();
        for &id in &units {
            answers.push(s.scout_cell(w, id, home));
            answers.push(s.unseen_cell(w, home, id));
        }
        let scans = t.elapsed();
        let types: Vec<TypeRef> = (0..w.rules().buildings.len() as u32)
            .map(|index| TypeRef {
                kind: Kind::Building,
                index,
            })
            .collect();
        // nocite: our own probe's goals (cells off the yard)
        let goals = [(12, 0), (0, 12), (-12, 0), (0, -12), (9, 9)]
            .map(|(dx, dy)| CellXY::new(home.x + dx, home.y + dy));
        let t = std::time::Instant::now();
        for &ty in &types {
            for &goal in &goals {
                answers.push(s.place_near(w, ty, goal));
                answers.push(s.place_toward(w, ty, goal));
            }
        }
        let places = t.elapsed();
        s.end_think();
        let digest = format!("{answers:?}")
            .bytes()
            // nocite: FNV-1a constants, a probe's digest
            .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
        println!(
            "pa2_cost scout_place: {} units, map cells {}: scans {scans:?}; {} types x {} goals: places {places:?}; digest {digest:016x}",
            units.len(),
            w.cells.grid.len(),
            types.len(),
            goals.len()
        );
    }
}

#[cfg(test)]
mod perf_equivalence_tests {
    use super::*;
    use crate::{fixture, game::Game};

    /// Expanding-ring `nearest_in_region` matches the full-map scan on
    /// multi-region maps including `(dist2, y, x)` ties and out-of-bounds queries.
    #[test]
    fn nearest_in_region_rings_match_full_scan() {
        let maps = [
            ("synthetic", fixture::map()),
            ("synthetic-islands", fixture::map_islands()),
            ("synthetic-strait", fixture::map_strait()),
        ];
        let mut checked = 0;
        for (name, map) in maps {
            let g = Game::new(
                fixture::rules(),
                &map,
                name,
                fixture::catalogue(),
                fixture::setup(5),
            )
            .expect("the skirmish loads");
            let w = &g.world;
            let side = i32::from(w.cells.grid.footprint().coordinate_side());
            let mut regions_seen = BTreeSet::new();
            for (c, _) in w.cells.grid.iter().step_by(23) {
                if !w.cells.usable(c) {
                    continue;
                }
                for zone in [MovementZone::Normal, MovementZone::Water] {
                    if let Reach::Region(r) = regions::reach_in(w, c, zone) {
                        regions_seen.insert((zone, r));
                    }
                }
            }
            let queries = [
                CellXY::new(0, 0),
                CellXY::new(side / 2, side / 2),
                CellXY::new(side - 1, side - 1),
                CellXY::new(-3, side / 2),
                CellXY::new(side + 4, -2),
                CellXY::new(side * 4, side * 4),
            ];
            for (zone, r) in regions_seen {
                for &q in &queries {
                    let want = w
                        .cells
                        .grid
                        .iter()
                        .map(|(k, _)| k)
                        .filter(|&k| {
                            w.cells.usable(k) && regions::reach_in(w, k, zone) == Reach::Region(r)
                        })
                        .min_by_key(|&k| (dist2(k, q), k.y, k.x))
                        .unwrap_or(q);
                    let got = nearest_in_region(w, q, zone, r);
                    assert_eq!(got, want, "{name} {zone:?} r={r} q={q:?}");
                    checked += 1;
                }
            }
        }
        // A far start whose distance to every usable cell still fits in
        // i32, but whose distance to the coordinate square's far edge does not.
        let mut w = glasnost_sim::testkit::game_with(&fixture::ruleset(), 32, 5);
        w.cells.grid.set_local([12, 12, 8, 8]);
        let zone = MovementZone::Normal;
        let Reach::Region(r) = regions::reach_in(&w, CellXY::new(32, 32), zone) else {
            panic!("the middle of the sandbox must be reachable");
        };
        for q in [
            CellXY::new(i32::MIN + 50, 32),
            CellXY::new(32, i32::MIN + 50),
        ] {
            let want = w
                .cells
                .grid
                .iter()
                .map(|(k, _)| k)
                .filter(|&k| {
                    w.cells.usable(k) && regions::reach_in(&w, k, zone) == Reach::Region(r)
                })
                .min_by_key(|&k| (dist2(k, q), k.y, k.x))
                .unwrap();
            assert_eq!(nearest_in_region(&w, q, zone, r), want);
        }
        assert!(checked > 0);
    }

    /// Allocation-free `Blocked::free_footprint` and `free_among_footprint`
    /// match `Blocked::free` and `free_among` for all fixture buildings and gaps.
    #[test]
    fn free_footprint_matches_foundation_slice_checks() {
        let mut g = Game::new(
            crate::fixture_m7b::rules(),
            &crate::fixture_m7b::map(),
            crate::fixture_m7b::MAP_NAME,
            fixture::catalogue(),
            crate::fixture_m7b::setup(11),
        )
        .expect("m7b loads");
        for _ in 0..800 {
            g.step();
        }
        let w = &g.world;
        let s = Script::new(HouseId(0), Plan::default());
        let known = s.scan_known_objects(w);
        let blocked = Blocked::new(&known, w.cells.grid.len());
        let home = s.home(w).expect("home");
        let btypes: Vec<u32> = (0..w.rules().buildings.len() as u32).collect();
        let mut checked = 0;
        for &idx in &btypes {
            let p = placement::place_type(w, idx);
            for dy in -4..=4 {
                for dx in -4..=4 {
                    let tl = CellXY::new(home.x + dx, home.y + dy);
                    let cells = placement::foundation_cells_of(&p, tl);
                    for gap in 0..=GAP {
                        let want = free_among(&known, &cells, gap, None);
                        assert_eq!(
                            free_among_footprint(&known, &p, tl, gap, None),
                            want,
                            "type {idx} tl={tl:?} gap={gap}"
                        );
                        if let Some(b_slice) = blocked.free(&cells, gap) {
                            assert_eq!(b_slice, want);
                        }
                        if let Some(b_fp) = blocked.free_footprint(&p, tl, gap) {
                            assert_eq!(b_fp, want, "blocked fp type {idx} tl={tl:?} gap={gap}");
                        }
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 0);
    }

    // spec: S-0406 claim 2 (eight-cell foundation, missing offset (2, 1))
    #[test]
    fn refinery_footprint_skips_the_open_cell_and_respects_the_gap() {
        let mut rules = fixture::ruleset();
        let refinery = rules.sim.buildings.get_mut("REFINERY").unwrap();
        refinery.foundation = Some([3, 3]);
        refinery.foundation_refinery = Some(true);
        let w = glasnost_sim::testkit::game_with(&rules, 32, 5);
        let index = w.rules().index_of(Kind::Building, "REFINERY").unwrap();
        let p = placement::place_type(&w, index);
        let tl = CellXY::new(4, 4);
        let omitted = CellXY::new(6, 5);
        let cells = placement::foundation_cells_of(&p, tl);
        assert_eq!(cells.len(), 8);
        assert!(!cells.contains(&omitted));
        let check = |p: &placement::PlaceType, at, obstacle, foundation| {
            let known = [Known {
                id: ObjectId(1),
                top_left: obstacle,
                foundation,
            }];
            let blocked = Blocked::new(&known, 12 * 12);
            let cells = placement::foundation_cells_of(p, at);
            assert_eq!(footprint_cells(p, at).collect::<Vec<_>>(), cells);
            for gap in 0..=GAP {
                let want = free_among(&known, &cells, gap, None);
                let direct = free_among_footprint(&known, p, at, gap, None);
                assert_eq!(direct, want);
                let fast = blocked.free_footprint(p, at, gap);
                assert_eq!(fast.unwrap_or(direct), want);
                assert_eq!(fast, blocked.free(&cells, gap));
            }
        };
        for obstacle in cells
            .into_iter()
            .chain([omitted, CellXY::new(7, 5), CellXY::new(2, 3)])
        {
            check(&p, tl, obstacle, None);
            check(&p, tl, obstacle, Some((1, 1)));
        }
        check(&placement::PlaceType::default(), tl, tl, None);
        check(&p, CellXY::new(-1, 4), tl, None);
    }

    #[test]
    fn roster_handoffs_match_fresh_answers_for_each_script_dependency() {
        use glasnost_sim::testkit::{self, spawn};
        let mut w = testkit::game_with(&fixture::ruleset(), 32, 1);
        let h = HouseId(0);
        let west = CellXY::new(25, 32);
        let east = CellXY::new(39, 32);
        for at in [west, east] {
            spawn(&mut w, Kind::Building, "YARD", 0, at, 0);
        }
        spawn(&mut w, Kind::Vehicle, "GUNNER", 0, CellXY::new(30, 32), 0);
        let roster = TickRoster::new(&w);
        let refinery = TypeRef {
            kind: Kind::Building,
            index: w.rules().index_of(Kind::Building, "REFINERY").unwrap(),
        };
        let ask = |s: &Script| {
            (
                s.home(&w),
                s.enemy_starts(&w),
                s.of_role(&w, Role::Army),
                s.candidates(&w, Role::Refinery),
                s.harvesters_wanted(&w),
                s.knows_field(&w),
                s.field_spent(&w),
                s.ore_goal(&w),
                s.water_goal(&w),
                s.place_cell(&w, refinery),
                s.place_refinery(&w, refinery),
            )
        };
        let mut giver = Script::new(h, fixture::plan());
        giver.targets = vec![CellXY::new(48, 32)];
        for change in [
            "same",
            "resolved",
            "home",
            "targets",
            "names",
            "plan",
            "knowledge",
        ] {
            giver.begin_think_with_roster(Arc::clone(&roster));
            let original = ask(&giver);
            let mut receiver = Script::new(h, fixture::plan());
            receiver.targets.clone_from(&giver.targets);
            match change {
                "resolved" => receiver.home_cell = Some(west),
                "home" => receiver.home_cell = Some(east),
                "targets" => receiver.targets = vec![CellXY::new(21, 33)],
                "names" => receiver.plan.names.army = vec!["WALKER".into()],
                "plan" => receiver.plan.harvesters += 1,
                "knowledge" => receiver.watch.knew_field = true,
                _ => {}
            }
            let fresh = ask(&receiver);
            assert_eq!(
                fresh == original,
                matches!(change, "same" | "resolved"),
                "{change}"
            );
            receiver.begin_think_handed(
                &w,
                &giver,
                giver.end_think_handing(),
                ThinkInput::Roster(Arc::clone(&roster)),
            );
            assert_eq!(ask(&receiver), fresh, "{change}");
            receiver.end_think();
        }
    }

    // spec: S-0212 claim 4 (reach regions), S-0307 claim 13 (weapon range),
    // spec: S-0204 claim 2 (leptons per cell)
    #[test]
    fn cross_region_disk_is_keyed_by_range_and_target_cell() {
        use glasnost_sim::testkit::spawn;
        let mut r = fixture::ruleset();
        let cannon = r.sim.weapons.get_mut("Cannon").unwrap();
        cannon.range = Some(glasnost_rules::sim::Decimal("12".into()));
        r.sim.vehicles.get_mut("CART").unwrap().primary = Some("Cannon".into());
        r.sim.weapons.get_mut("Gun").unwrap().range =
            Some(glasnost_rules::sim::Decimal("3".into()));
        let mut w = Game::new(
            Arc::new(glasnost_sim::rules::SimRules::new(&r, "strait")),
            &fixture::map_strait(),
            "strait",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap()
        .world;
        let short = spawn(&mut w, Kind::Vehicle, "GUNNER", 0, fixture::at(-7, 0), 0);
        let long = spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(-8, 0), 0);
        let near = spawn(&mut w, Kind::Vehicle, "GUNNER", 1, fixture::at(5, 0), 0);
        let far = spawn(&mut w, Kind::Vehicle, "GUNNER", 1, fixture::at(12, 0), 0);
        let s = Script::new(HouseId(0), fixture::plan());
        let region = s.reach_region(&w, short).unwrap();
        assert_eq!(s.reach_region(&w, long), Some(region));
        assert_ne!(s.reach_region(&w, near), Some(region));
        s.begin_think();
        for (actor, target, expected) in [
            (short, near, false),
            (long, near, true),
            (long, far, false),
            (long, near, true),
        ] {
            let c = w.obj(target).unwrap().pos.cell();
            let (slot, _) = weapon::would_use(&w, actor, Some(Target::Object(target)));
            let range = i64::from(range::firer_weapon_range(&w, actor, slot));
            let zone = w
                .rules()
                .unit(Kind::Vehicle, w.obj(actor).unwrap().type_index)
                .unwrap()
                .zone;
            let full_scan = w.cells.grid.iter().any(|(k, _)| {
                w.cells.usable(k)
                    && regions::reach_in(&w, k, zone) == Reach::Region(region)
                    && dist2(k, c) * 256 * 256 <= range * range
            });
            assert_eq!(full_scan, expected);
            assert_eq!(s.reaches(&w, actor, Some(region), target, c), full_scan);
        }
        s.end_think();
    }

    /// `TickRoster` and `OwnSummary` match direct world scans across houses.
    #[test]
    fn tick_roster_and_own_summary_match_direct_scans() {
        let mut g = Game::new(
            crate::fixture_m7b::rules(),
            &crate::fixture_m7b::map(),
            crate::fixture_m7b::MAP_NAME,
            fixture::catalogue(),
            crate::fixture_m7b::setup(11),
        )
        .expect("m7b loads");
        for _ in 0..1200 {
            g.step();
        }
        let w = &g.world;
        let roster = TickRoster::new(w);
        let by = own_by_house(w);
        for (h, expected) in by.iter().enumerate() {
            let house = HouseId(h as u8);
            if roster.tracks(house) {
                assert_eq!(roster.own_slice(house).unwrap(), expected.as_slice());
            }
            let s = Script::new(house, Plan::default());
            s.begin_think_with_roster(Arc::clone(&roster));
            let sum = s.own_summary(w);
            assert_eq!(sum.plant_output, crate::power::plant_output(w, house));
            assert_eq!(sum.absorbers, crate::absorber::absorbers(w, house));
            assert_eq!(sum.grinders, crate::grinder::grinders(w, house));
            assert_eq!(sum.bunkers, crate::bunker::bunkers(w, house));
            s.end_think();
        }
    }
    // nocite: design. An unused saved home must not trigger distance arithmetic.
    #[test]
    fn handoff_leaves_extreme_saved_home_unresolved() {
        use glasnost_sim::testkit::{self, spawn};
        let mut w = testkit::game_with(&fixture::ruleset(), 32, 1);
        let at = CellXY::new(25, 32);
        spawn(&mut w, Kind::Building, "YARD", 0, at, 0);
        let giver = Script::new(HouseId(0), fixture::plan());
        giver.begin_think();
        assert_eq!(giver.home(&w), Some(at));
        let mut receiver = Script::new(HouseId(0), fixture::plan());
        receiver.home_cell = Some(CellXY::new(i32::MIN, 0));
        receiver.begin_think_handed(&w, &giver, giver.end_think_handing(), ThinkInput::None);
        assert!(receiver.placed.0.borrow().as_ref().unwrap().home.is_none());
    }

    // nocite: design. Seat lists and world ownership can differ after load.
    #[test]
    fn supplied_lists_only_override_army_counts_in_the_summary() {
        use glasnost_sim::testkit::{self, spawn};
        let mut w = testkit::game_with_non_players(&fixture::ruleset(), 32, 1);
        let yard = spawn(&mut w, Kind::Building, "YARD", 0, CellXY::new(25, 32), 0);
        let player = spawn(&mut w, Kind::Vehicle, "GUNNER", 1, CellXY::new(30, 32), 0);
        let neutral = spawn(&mut w, Kind::Vehicle, "GUNNER", 2, CellXY::new(31, 32), 0);
        let receiver = Script::new(HouseId(0), fixture::plan());
        receiver.begin_think_with_own(Arc::default());
        let empty = receiver.own_summary(&w);
        assert!(empty.on_map_live_counts.is_empty());
        assert_eq!(&*receiver.world_own(&w), &[yard]);
        assert_eq!(empty.live_counts[&tech::type_of(w.obj(yard).unwrap())], 1);
        receiver.end_think();

        for (house, unit) in [(HouseId(1), player), (HouseId(2), neutral)] {
            let giver = Script::new(house, fixture::plan());
            let roster = TickRoster::new(&w);
            giver.begin_think_with_roster(Arc::clone(&roster));
            receiver.begin_think_handed(
                &w,
                &giver,
                giver.end_think_handing(),
                ThinkInput::Roster(roster),
            );
            assert_eq!(&*receiver.own(&w), &[unit]);
            assert_eq!(&*receiver.world_own(&w), &[yard]);
            let summary = receiver.own_summary(&w);
            assert_eq!(summary.live_counts, empty.live_counts);
            assert_eq!(
                summary.on_map_live_counts[&tech::type_of(w.obj(unit).unwrap())],
                1
            );
            receiver.end_think();
        }
    }

    // spec: S-0406 claim 3. A foundation extending beyond the map fails
    // before Deathmatch staging can overflow its far corner.
    #[test]
    fn oversized_foundations_fail_during_deathmatch_preparation() {
        use glasnost_sim::{deathmatch as dm, testkit};
        let mut rules = fixture::ruleset();
        rules.sim.buildings.get_mut("REFINERY").unwrap().foundation = Some([i32::MAX, 1]);
        let mut w = testkit::game_with(&rules, 32, 1);
        let home = CellXY::new(25, 32);
        testkit::spawn(&mut w, Kind::Building, "YARD", 0, home, 0);
        w.econ.settings.mode = dm::Mode::Deathmatch(vec![dm::Commander {
            home: Some(home),
            ..Default::default()
        }]);
        let s = Script::new(HouseId(0), Plan::default());
        let t = TypeRef {
            kind: Kind::Building,
            index: w.rules().index_of(Kind::Building, "REFINERY").unwrap(),
        };
        let goal = CellXY::new(31, 32);
        assert!(dm::staging_cell(&w, s.house, goal));
        assert_eq!(s.refinery_site(&w, t, goal, None), None);
        assert_eq!(s.place_toward(&w, t, goal), None);
    }

    // nocite: design. The widest gap wraps past MAX, but narrower gaps
    // still block this cell in standalone and Deathmatch placement searches.
    #[test]
    fn standalone_memo_preserves_direct_gaps_for_wrapping_foundations() {
        use glasnost_sim::testkit::{self, spawn};
        let mut w = testkit::game_with(&fixture::ruleset(), 32, 1);
        let yard = spawn(&mut w, Kind::Building, "YARD", 0, CellXY::new(0, 0), 0);
        w.obj_mut(yard).unwrap().foundation = (i32::MAX, i32::MAX);
        let s = Script::new(HouseId(0), Plan::default());
        let t = tech::type_of(w.obj(yard).unwrap());
        let p = placement::place_type(&w, t.index);
        let at = CellXY::new(25, 32);
        let check = |direct: bool| {
            let free = s.free_footprint_test(&w);
            for gap in 0..=GAP {
                let expected = !direct || gap == GAP;
                assert_eq!(free(&p, at, gap), expected);
                assert_eq!(s.free_gap(&w, t, at, None, gap), expected);
            }
        };
        check(true);
        assert!(s.begin_think_if_idle());
        check(true);
        s.end_think();
        s.begin_standalone_think(ThinkInput::Roster(TickRoster::new(&w)));
        check(true);
        s.end_think();
        s.begin_think();
        assert!(!s.begin_think_if_idle());
        check(false);
        s.end_think();
    }

    // nocite: design. Clip after applying release-mode wrapping to the gap.
    #[test]
    fn blocked_clips_extreme_saved_foundations() {
        let blocked = |size| {
            Blocked::new(
                &[Known {
                    id: ObjectId(1),
                    top_left: CellXY::new(0, 0),
                    foundation: Some((size, size)),
                }],
                4 * 4,
            )
        };
        let corner = [CellXY::new(3, 3)];
        assert_eq!(blocked(i32::MAX).free(&corner, GAP), Some(true));
        assert_eq!(blocked(i32::MAX - GAP).free(&corner, 0), Some(false));
    }
}
