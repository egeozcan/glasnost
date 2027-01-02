//! Entry outcomes (S-0209 claims 3 to 5): what a moving unit gets for a
//! neighbouring cell.
//!
//! Object states that later milestones own read as their default here:
//! nothing is being erased, invulnerable, a parasite or a slave. The cloak
//! state is S-0516's ([`crate::cloak::fully_cloaked`]).
//! Whether a gate is open is S-0215 claim 35 ([`crate::process::gate_open`]).
//! A wall's owner is S-0210 claim 14.

use glasnost_map::{CellXY, NO_OVERLAY};
use glasnost_rules::sim::MovementZone;

use crate::cells::position;
use crate::combat::data::WeaponId;
use crate::passability;
use crate::rules::UnitRules;
use crate::rules::{Behaviour, Kind};
use crate::world::{Layer, Object, ObjectId, Target, World};

/// The eight entry outcomes in order of increasing severity (S-0209 Terms).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// 0: the unit may enter.
    Clear,
    /// 1: a cloaked enemy stands there.
    CloakedBlocker,
    /// 2: friendly units on the move, or the vehicle-present flag.
    MovingBlocker,
    /// 3: an allied closed gate.
    ClosedFriendlyGate,
    /// 4: an allied wall that could be destroyed.
    FriendlyObstacle,
    /// 5: an enemy object the unit could destroy.
    EnemyObstacle,
    /// 6: friendly units standing still.
    StationaryFriendly,
    /// 7: the unit may not enter.
    Blocked,
}

/// The cell layer that counts for an asked cell (S-0209 Terms, *cell
/// layer*): (layer whose objects are listed, layer whose record is read).
pub fn layers_for(w: &World, c: CellXY, reference_level: i32) -> (Layer, Layer) {
    let Some(i) = w.cells.idx(c) else {
        return (Layer::Ground, Layer::Ground);
    };
    layers_for_idx(w, i, reference_level)
}

#[inline]
fn layers_for_idx(w: &World, i: usize, reference_level: i32) -> (Layer, Layer) {
    if !w.cells.deck[i] {
        return (Layer::Ground, Layer::Ground);
    }
    let lv = i32::from(w.cells.grid.cells()[i].level);
    // spec: S-0209 Terms (deck objects when the reference differs by more than 1; deck record when exactly 4 above)
    let objects = if (reference_level - lv).abs() > 1 {
        Layer::Deck
    } else {
        Layer::Ground
    };
    // spec: S-0209 Terms (the deck record when the reference is exactly 4 above)
    let record = if reference_level - lv == 4 {
        Layer::Deck
    } else {
        Layer::Ground
    };
    (objects, record)
}

/// A unit's reference height level: its cell's level, plus 4 on a deck
/// (S-0209 Terms).
pub fn reference_level(w: &World, id: ObjectId) -> i32 {
    let Some(o) = w.obj(id) else { return 0 };
    let lv = w.cells.cell(o.pos.cell()).map_or(0, |c| i32::from(c.level));
    // spec: S-0209 Terms (plus 4 while on a bridge deck)
    lv + if o.layer == Layer::Deck { 4 } else { 0 }
}

/// Whether an object has movement in progress (S-0107 Terms) or a
/// destination.
pub fn moving_or_dest(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| moving_or_dest_obj(w, o))
}

#[inline]
fn moving_or_dest_obj(w: &World, o: &Object) -> bool {
    o.dest.is_some() || in_progress_obj(w, o)
}

/// Whether a unit has movement in progress (S-0107 Terms).
pub fn in_progress(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| in_progress_obj(w, o))
}

#[inline]
fn in_progress_obj(w: &World, o: &Object) -> bool {
    moving_on_tick_obj(w, o)
        // spec: S-0107 Terms (movement in progress: true while the unit still has movement to carry out, so for the walk locomotor from the moment a destination reaches it, before any path is found, and while it waits for a running retry delay)
        // spec: S-0417 claim 17 (No path: a failed search ends the walk locomotor's movement in progress although the destination is kept, S-0212 claim 23)
        || (o.walk.is_some() && o.dest.is_some() && o.path.failed_for != o.dest)
        // spec: S-0208 Terms and claim 6 (r67: a walker whose destination was lost without its locomotor being told walks on towards the kept locomotor destination; S-0507 claim 6a)
        || o.walk.as_ref().is_some_and(|s| s.kept.is_some())
}

/// Movement in progress without a walker's destination that has no path
/// yet: a walking target, a stored path, or another locomotor's movement.
/// It is what S-0215 claim 11's readiness reads as "moving on this tick",
/// S-0107's *is moving now*: a walker that only waits for its path search,
/// with no walking target and no stored steps, has movement in progress but
/// is not moving now (S-0107 Terms: the two differ while a unit starts).
pub fn moving_on_tick(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| moving_on_tick_obj(w, o))
}

#[inline]
fn moving_on_tick_obj(w: &World, o: &Object) -> bool {
    o.walk.as_ref().is_some_and(|s| s.target.is_some())
        || o.drive
            .as_ref()
            .is_some_and(|d| d.track.is_some() || d.turning_in_place)
        // spec: S-0503 Terms (a hovering vehicle with a heading point is moving)
        || o.hover.as_ref().is_some_and(|h| h.point.is_some())
        // spec: S-0502 Terms and claim 20 (a jumpjet's locomotor is moving it in every jumpjet state except grounded and hovering)
        || (o.jump.is_some() && crate::jump::moving_now(w, o.id))
        || !o.path.steps.is_empty()
}

/// Whether a vehicle is *moving now* as its own locomotor's spec answers
/// it, for the walk counter (S-0102 claim 22a, *Moving now*): S-0207 claim
/// 23 and S-0504 claim 2 for a driving vehicle or ship, S-0503 Terms for a
/// hovering one, S-0502 claim 20 for a jumpjet. Another locomotor falls
/// back to S-0107's [`moving_on_tick`]. Reads state only.
pub fn locomotor_moving_now(w: &World, id: ObjectId) -> bool {
    let Some(o) = w.obj(id) else { return false };
    // spec: S-0102 claim 22a (Moving now: the locomotor's own answer, read after the locomotion advance)
    if o.hover.is_some() {
        crate::hover::moving_now(w, id)
    } else if crate::jump::is_jumpjet(w, id) {
        crate::jump::moving_now(w, id)
    } else if o.drive.is_some() {
        crate::drive::moving_now(w, id)
    } else {
        // design: a locomotor claim 22a names no answer for (walking, teleporting, tunnelling) keeps S-0107's is moving now
        moving_on_tick(w, id)
    }
}

/// Whether a unit counts as moving in the sense of S-0212 claim 27: it has a
/// destination, is turning, or its locomotor reports it moving.
pub fn counts_as_moving(w: &World, id: ObjectId) -> bool {
    w.obj(id).is_some_and(|o| counts_as_moving_obj(w, o))
}

#[inline]
fn counts_as_moving_obj(w: &World, o: &Object) -> bool {
    if o.kind == Kind::Building {
        // spec: S-0212 claim 27 (a building never counts as moving)
        return false;
    }
    o.dest.is_some() || o.body.turning(w.tick) || in_progress_obj(w, o)
}

/// The two named weapons at the current rank (S-0209 Terms), independent
/// of the selected turret. An absent name is `None`, an unresolved name
/// is `Some(None)` and still counts in the armed test and the primary rows.
// spec: S-0209 Terms (primary and secondary)
fn named_weapons(o: &Object, unit: Option<&UnitRules>) -> [Option<Option<WeaponId>>; 2] {
    let Some(u) = unit else { return [None, None] };
    let [primary, secondary, elite_primary, elite_secondary] = u.combat.named_slots;
    // spec: S-0209 Terms (even an unknown elite name overrides its ordinary slot)
    if (elite_primary.is_some() || elite_secondary.is_some())
        && crate::combat::veterancy::rank_of(o.combat.experience)
            == crate::combat::veterancy::Rank::Elite
    {
        [elite_primary.or(primary), elite_secondary.or(secondary)]
    } else {
        [primary, secondary]
    }
}

/// The mean damage armed test of a walker (S-0209 Terms, *armed*).
fn walker_armed(w: &World, o: &Object, unit: Option<&UnitRules>) -> bool {
    let combat = &w.rules().combat;
    let (mut sum, mut n) = (0i64, 0i64);
    for entry in named_weapons(o, unit).into_iter().flatten() {
        if let Some(wid) = entry {
            let wr = combat.weapon(wid);
            sum += i64::from(wr.damage) + i64::from(wr.ambient);
        }
        n += 1;
    }
    if n == 0 {
        return false;
    }
    // spec: S-0209 Terms (mean damage = trunc(Σ (d + a) / n); armed when positive)
    sum / n > 0
}

/// Whether `mover` is a crusher (S-0210 claim 1).
pub fn is_crusher(w: &World, mover: ObjectId) -> bool {
    let Some(o) = w.obj(mover) else { return false };
    let Some(u) = w.rules().unit(o.kind, o.type_index) else {
        return false;
    };
    // spec: S-0210 claim 1 (the crusher flag or the crusher veterancy ability; with quirks.omnicrusher_needs_crusher off the omni flag too)
    u.crusher
        || crate::combat::veterancy::has_ability(w, mover, crate::combat::data::Ability::Crusher)
        || (!w.rules().quirks.omnicrusher_needs_crusher && u.omni_crusher)
}

/// Whether `obj` can be crushed by `crusher` (S-0210 claim 2).
pub fn crushable_by(w: &World, crusher: ObjectId, obj: ObjectId) -> bool {
    let (Some(c), Some(o)) = (w.obj(crusher), w.obj(obj)) else {
        return false;
    };
    if o.kind == Kind::Terrain {
        return false;
    }
    // spec: S-0210 claim 2 (not allied, from the crusher's side)
    if w.allied(c.owner, o.owner) {
        return false;
    }
    let r = w.rules();
    let omni = r.unit(c.kind, c.type_index).is_some_and(|u| u.omni_crusher);
    crushable_by_non_allied(w, r, omni, o)
}

/// Fast path of [`crushable_by`] when `o` is already fetched, `o.kind != Terrain`,
/// and `!w.allied(crusher.owner, o.owner)` is already known.
#[inline]
fn crushable_by_non_allied(w: &World, r: &crate::rules::SimRules, omni: bool, o: &Object) -> bool {
    // spec: S-0210 claim 2 (not invulnerable; S-0513 claim 27)
    if o.sw.protection.is_some() && crate::superweapons::protected(w, o.id) {
        return false;
    }
    let (crushable, resistant, deployed_uncrushable) = match o.kind {
        Kind::Building => (
            r.buildings[o.type_index as usize]
                .raw
                .crushable
                .unwrap_or(false),
            false,
            false,
        ),
        _ => {
            let u = r.unit(o.kind, o.type_index);
            let deployed = o
                .infantry
                .as_ref()
                .and_then(|s| s.seq)
                .is_some_and(|q| q == crate::infantry::Seq::Deployed);
            (
                u.is_some_and(|u| u.crushable),
                u.is_some_and(|u| u.omni_crush_resistant),
                deployed && u.is_some_and(|u| !u.deployed_crushable),
            )
        }
    };
    // spec: S-0210 claim 2 (omni-crusher on a non-building that is not resistant, or the crushable flag)
    (omni && o.kind != Kind::Building && !resistant) || (crushable && !deployed_uncrushable)
}

/// A unit's mission target (S-0209 Terms): the current behaviour's, a
/// queued one's only while none is current (S-0215 claim 1). *Guard*, *area
/// guard* and *patrol* give an infantry unit of an engineer type its
/// destination (S-0208 claim 26, r75). With
/// `quirks.walker_search_ignores_queued_enter` off, a walker whose current
/// behaviour gives none reads a queued *enter*'s.
pub fn mission_target(w: &World, mover: ObjectId) -> Option<Target> {
    let o = w.obj(mover)?;
    if reads_queued_enter(w, mover) {
        // spec: S-0208 Edge cases (r75, quirks.walker_search_ignores_queued_enter off: while the walker's queued behaviour is enter and its current behaviour has no mission target, enter's mission target is read, in its searches and in its asks)
        return behaviour_target(w, o, Some(Behaviour::Enter));
    }
    // spec: S-0208 claim 26 (r75: the current behaviour's mission target, a queued behaviour's only while no behaviour is current, S-0215 claim 1)
    behaviour_target(w, o, o.beh.seen())
}

/// The mission target that behaviour `b` gives object `o` (S-0209 Terms).
fn behaviour_target(w: &World, o: &Object, b: Option<Behaviour>) -> Option<Target> {
    match b {
        // spec: S-0209 Terms (mission target: the destination or target while in a behaviour with one)
        Some(Behaviour::Enter | Behaviour::Capture | Behaviour::Sabotage | Behaviour::Eaten) => {
            o.dest.or(o.target)
        }
        // spec: S-0208 claim 26 (r75: guard, area guard and patrolling have the walker's destination as their mission target only for a type with the engineer flag, Terms *Engineer type* and Import mapping Engineer, absent no; no other type flag gives it) and S-0209 claim 4 Open questions (engineer-like unit)
        Some(Behaviour::Guard | Behaviour::AreaGuard | Behaviour::Patrol)
            if o.kind == Kind::Infantry
                && w.rules()
                    .unit(o.kind, o.type_index)
                    .is_some_and(|u| u.engineer) =>
        {
            o.dest
        }
        _ => None,
    }
}

/// Whether the off form of `quirks.walker_search_ignores_queued_enter`
/// gives the walker its queued *enter*'s mission target (S-0208 Edge
/// cases): the switch is off, *enter* is queued behind a current behaviour,
/// and the behaviour that S-0215 claim 1 sees gives no mission target.
pub fn reads_queued_enter(w: &World, mover: ObjectId) -> bool {
    let Some(o) = w.obj(mover) else { return false };
    // spec: S-0208 Edge cases (r75, quirks.walker_search_ignores_queued_enter off: while the walker's queued behaviour is enter and its current behaviour has no mission target)
    !w.rules().quirks.walker_search_ignores_queued_enter
        && o.walk.is_some()
        && o.beh.current.is_some()
        && o.beh.queued == Some(Behaviour::Enter)
        && behaviour_target(w, o, o.beh.seen()).is_none()
}

/// What the entry outcomes read of their mover and not of the cell, read
/// once. A path search asks the outcome of thousands of cells for one
/// mover on a world that does not change meanwhile; reading these once
/// gives the same answers with less work (our tooling for speed, M8 C4
/// part 2).
pub struct Mover<'a> {
    /// The mover.
    pub id: ObjectId,
    /// Its object.
    pub o: &'a Object,
    /// Its unit type.
    unit: Option<&'a UnitRules>,
    /// [`is_crusher`].
    crusher: bool,
    /// For a walker: [`walker_armed`], [`mission_target`] and its master.
    walker: Option<(bool, Option<Target>, Option<ObjectId>)>,
    /// What the outcomes read of its primary weapon, read when first
    /// asked (a single outcome need not read it at all).
    primary: std::cell::OnceCell<Primary>,
    /// What its unit type alone decides of an entry.
    pub(crate) entry: UnitEntry,
    /// Precomputed `o.beh.seen()`.
    beh_seen: Option<Behaviour>,
    /// Precomputed `o.owner.is_some_and(|h| !w.houses[usize::from(h.0)].human)`.
    not_human: bool,
    /// Precomputed `eight_direction(o.body.value(w.tick))` for [`close_case_objs`].
    fm8: u8,
    /// Precomputed facing reversal turn (`32767` or `32768`) for [`close_case_objs`].
    close_turn: u16,
    /// Precomputed alliance bitmask for houses `0..32` (`w.allied(o.owner, Some(HouseId(h)))`).
    allied_mask: u32,
    /// Precomputed `w.allied(o.owner, None)`.
    allied_none: bool,
}

/// What the entry outcomes read of a mover's unit type and of nothing else
/// of it, worked out once ([`UnitEntry::of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnitEntry {
    /// Whether an empty non-deck non-wall ground cell can be decided solely
    /// by `enterable_land_mask` (true for infantry and non-naval unrestricted vehicles).
    pub(crate) fast_ground_ok: bool,
    /// Bitmask over land indices `0..16`: bit `l` is set iff a non-wall ground
    /// cell with `cell.land == l` passes `enterable_by_class`.
    enterable_land_mask: u16,
    /// Precomputed `!r.quirks.unchecked_unit_placement && crate::naval::water_only(u)`.
    water_only_checked: bool,
}

impl UnitEntry {
    /// The entry facts of an object of `kind` with the unit type `unit`.
    pub(crate) fn of(r: &crate::rules::SimRules, kind: Kind, unit: Option<&UnitRules>) -> Self {
        // The land types whose multiplier for `class` lets a unit in.
        let enterable = |class| {
            // nocite: 16-bit mask over land type indices 0..16
            (0u8..16)
                .filter(|&land| (r.multiplier(land, class).0 & 0x7fff_ffff) != 0)
                .fold(0u16, |m, land| m | (1u16 << land))
        };
        let (fast_ground_ok, enterable_land_mask) = match (kind, unit) {
            (Kind::Aircraft, _) => (true, u16::MAX),
            (Kind::Infantry, unit) => {
                let mask = match unit.and_then(|u| u.class) {
                    None | Some(glasnost_rules::sim::LocomotionClass::Winged) => u16::MAX,
                    Some(class) => enterable(class),
                };
                (true, mask)
            }
            (_, None) => (true, 0),
            (_, Some(u)) => {
                let ok = (r.quirks.unchecked_unit_placement || !crate::naval::water_only(u))
                    && u.restricted_to.is_none();
                let mask = match u.class {
                    None => 0,
                    Some(glasnost_rules::sim::LocomotionClass::Winged) => u16::MAX,
                    Some(class) => enterable(class),
                };
                (ok, mask)
            }
        };
        Self {
            fast_ground_ok,
            enterable_land_mask,
            water_only_checked: !r.quirks.unchecked_unit_placement
                && unit.is_some_and(crate::naval::water_only),
        }
    }

    fn allows_land(self, land: u8) -> bool {
        (self.enterable_land_mask >> land) & 1 != 0
    }
}

/// A sufficient condition for play-time placement before a reinforcement
/// has an object ID. Callers must use the catalog's walking or driving types.
pub(crate) fn clear_reinforcement(
    w: &World,
    owner: crate::world::HouseId,
    ty: crate::econ::TypeRef,
    c: CellXY,
) -> bool {
    let Some(i) = w.cells.idx(c) else {
        return false;
    };
    let cell = &w.cells.grid.cells()[i];
    // nocite: design #632 requires empty ground, including reservations on
    // either layer. The land mask has one bit per supported land index.
    if !w.cells.usable(c)
        || cell.overlay != NO_OVERLAY
        || w.cells.deck[i]
        || w.cells.bridge_body[i]
        || !w.cells.lists[i].iter().all(Vec::is_empty)
        || !w.cells.occ[i].iter().all(crate::cells::Occupancy::empty)
        || u32::from(cell.land) >= u16::BITS
    {
        return false;
    }
    // spec: S-0209 claim 4 WR2–3. An empty record can retain an enemy
    // infantry house. All standing positions must also be available, so
    // every possible row of S-0208 claim 3 succeeds without a trial draw.
    if ty.kind == Kind::Infantry
        && (no_position_by_flags(w, c, Layer::Ground)
            || w.cells.occ[i][0]
                .house
                .is_some_and(|h| !w.allied(Some(owner), Some(h))))
    {
        return false;
    }
    // spec: S-0216 claim 5, S-0209 claims 4–5, S-0211 claim 10.
    let entry = UnitEntry::of(w.rules(), ty.kind, w.rules().unit(ty.kind, ty.index));
    entry.fast_ground_ok && entry.allows_land(cell.land)
}

/// What the entry outcomes read of a mover's primary weapon (S-0209
/// claims 4 and 5): whether it has a primary weapon, its warhead's wall
/// and wood flags, and whether its projectile hits the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Primary {
    has: bool,
    wall: bool,
    wood: bool,
    ground: bool,
}

impl Primary {
    fn of(w: &World, mv: &Mover<'_>) -> Self {
        if mv.o.kind == Kind::Building {
            return Self {
                has: w.rules().buildings[mv.o.type_index as usize]
                    .raw
                    .primary
                    .is_some(),
                ..Self::default()
            };
        }
        // spec: S-0209 Terms (wall, wood and VR10 use the primary weapon at the current rank)
        let Some(entry) = named_weapons(mv.o, mv.unit)[0] else {
            return Self::default();
        };
        let combat = &w.rules().combat;
        let (wall, wood) = entry
            .and_then(|wid| combat.warhead_of(wid))
            .map_or((false, false), |h| (h.wall, h.wood));
        // spec: S-0214 Import mapping (projectile AG absent: yes)
        let ground = entry
            .and_then(|wid| combat.projectile_of(wid))
            .is_none_or(|p| p.ag);
        Self {
            has: true,
            wall,
            wood,
            ground,
        }
    }
}

impl<'a> Mover<'a> {
    /// The mover `id` of `w`; none when it does not exist.
    pub fn of(w: &'a World, id: ObjectId) -> Option<Self> {
        let o = w.obj(id)?;
        let r = w.rules();
        let unit = r.unit(o.kind, o.type_index);
        let entry = UnitEntry::of(r, o.kind, unit);
        let not_human = o.owner.is_some_and(|h| !w.houses[usize::from(h.0)].human);
        let fm8 = glasnost_num::geom::eight_direction(o.body.value(w.tick));
        // spec: S-0212 claim 27 (the occupant's facing turned by 32767, or 32768 with quirks.opposite_facing_reversal off)
        let close_turn: u16 = if r.quirks.opposite_facing_reversal {
            32767
        } else {
            32768
        };
        let mut allied_mask = 0u32;
        // nocite: 32-bit house alliance bitmask for houses 0..32
        let nh = w.houses.len().min(32);
        for hi in 0..nh {
            if w.allied(o.owner, Some(crate::world::HouseId(hi as u8))) {
                allied_mask |= 1u32 << hi;
            }
        }
        let allied_none = w.allied(o.owner, None);
        Some(Self {
            id,
            o,
            unit,
            crusher: is_crusher(w, id),
            walker: (o.kind == Kind::Infantry).then(|| {
                (
                    walker_armed(w, o, unit),
                    mission_target(w, id),
                    crate::econ::slaves::master_of(w, id),
                )
            }),
            primary: std::cell::OnceCell::new(),
            entry,
            beh_seen: o.beh.seen(),
            not_human,
            fm8,
            close_turn,
            allied_mask,
            allied_none,
        })
    }

    /// The same mover taken as one of the unit type `unit`.
    fn with_unit(self, w: &World, unit: &'a UnitRules) -> Self {
        Self {
            unit: Some(unit),
            entry: UnitEntry::of(w.rules(), self.o.kind, Some(unit)),
            primary: std::cell::OnceCell::new(),
            ..self
        }
    }

    #[inline]
    fn allied_to(&self, w: &World, other: Option<crate::world::HouseId>) -> bool {
        match other {
            None => self.allied_none,
            // nocite: 32-bit inline alliance bitmask width
            Some(h) if usize::from(h.0) < 32 => (self.allied_mask >> h.0) & 1 != 0,
            Some(_) => w.allied(self.o.owner, other),
        }
    }

    /// O(1) entry outcome for an empty, non-deck, non-wall/non-crate ground
    /// cell with `land < 16` when `self.entry.fast_ground_ok` is true.
    #[inline]
    pub(crate) fn fast_ground_outcome(&self, land: u8) -> Outcome {
        if self.entry.allows_land(land) {
            Outcome::Clear
        } else {
            Outcome::Blocked
        }
    }

    /// The mover's [`Primary`] in `w` (the world it was read from).
    fn primary(&self, w: &World) -> Primary {
        *self.primary.get_or_init(|| Primary::of(w, self))
    }
}

/// Whether a building occupant gives *none* by a row of S-0209 claim 4
/// (part 4c) that depends on the building alone: WP7, WP11 and WP10, in the
/// order of the walker's rows (a closed gate goes on to the gate rows).
pub fn building_gives_none(w: &World, b: ObjectId) -> bool {
    let Some(o) = w.obj(b) else { return false };
    let Some(t) = w.rules().buildings.get(o.type_index as usize) else {
        return false;
    };
    // spec: S-0209 claim 4 (row WP7: a building invisible in play gives none)
    t.invisible
        // spec: S-0209 claim 4 (row WP11: an open gate gives none; open or closed by S-0215 claim 35)
        || (t.gate && crate::process::gate_open(w, b))
        // spec: S-0209 claim 4 (row WP10: a firestorm wall whose owner's firestorm is off gives none; no event turns a firestorm on, S-0211 claim 11)
        || (!t.gate && t.raw.firestorm_wall.unwrap_or(false))
}

/// The value of rows WP13, WP24 and WP28 of S-0209 claim 4 for occupant
/// `oid`: *enemy obstacle*. These rows ask no firing check, so an occupant
/// the walker cannot fire at gives it too. With
/// `quirks.walker_attacks_unhittable_obstacle` off they give *blocked* when
/// the firing check without the range test, for the weapon the walker
/// would use against that occupant, answers *illegal*.
fn enemy_obstacle(w: &World, mover: ObjectId, oid: ObjectId) -> Outcome {
    // spec: S-0209 claim 4 (Armed walkers and the firing check, Q-2396: the rows ask no firing check)
    if w.rules().quirks.walker_attacks_unhittable_obstacle {
        return Outcome::EnemyObstacle;
    }
    let t = Some(Target::Object(oid));
    // spec: S-0209 Edge cases (switch off: the weapon it would use against the occupant, S-0308)
    let (slot, _) = crate::combat::weapon::would_use(w, mover, t);
    // spec: S-0209 Edge cases (switch off: blocked when the firing check without the range test answers illegal, as for an unarmed walker under row WP22)
    if crate::combat::check::check(w, mover, t, slot, false)
        == crate::combat::check::Answer::Illegal
    {
        Outcome::Blocked
    } else {
        Outcome::EnemyObstacle
    }
}

/// The entry outcome of an infantry mover for cell `c` (S-0209 claim 4).
pub fn infantry_outcome(w: &World, mover: ObjectId, c: CellXY, reference: i32) -> Outcome {
    Mover::of(w, mover).map_or(Outcome::Blocked, |m| {
        infantry_outcome_of(w, &m, c, reference)
    })
}

#[inline]
fn wall_allied_at(w: &World, m: &Object, c_idx: usize) -> bool {
    let owner = w.cells.wall_owner[c_idx];
    owner.is_some() && w.allied(m.owner, owner)
}

/// [`infantry_outcome`] for a mover read once.
pub fn infantry_outcome_of(w: &World, mv: &Mover<'_>, c: CellXY, reference: i32) -> Outcome {
    let Some(c_idx) = w.cells.idx(c) else {
        return Outcome::Blocked;
    };
    infantry_outcome_at(w, mv, c, c_idx, reference, None)
}

/// Fast-path [`infantry_outcome_of`] with pre-resolved dense cell index `c_idx`
/// and optional `plain_ground_land` (`Some(land)` when the cell is known to be
/// non-deck, non-wall, non-crate, and `land < 16`).
pub(crate) fn infantry_outcome_at(
    w: &World,
    mv: &Mover<'_>,
    c: CellXY,
    c_idx: usize,
    reference: i32,
    plain_ground_land: Option<u8>,
) -> Outcome {
    let (mover, m) = (mv.id, mv.o);
    let r = w.rules();
    let (obj_layer, rec_layer) = if plain_ground_land.is_some() {
        (Layer::Ground, Layer::Ground)
    } else {
        layers_for_idx(w, c_idx, reference)
    };
    let (armed, mission, master) = mv.walker.unwrap_or_else(|| {
        (
            walker_armed(w, m, mv.unit),
            mission_target(w, mover),
            crate::econ::slaves::master_of(w, mover),
        )
    });
    // 4b: overlays (ahead of every occupant).
    let mut overlay_value = None;
    let cell_opt = if plain_ground_land.is_some() {
        None
    } else {
        let cell = &w.cells.grid.cells()[c_idx];
        if cell.overlay != NO_OVERLAY
            && let Some(o) = r.overlays.get(usize::from(cell.overlay))
        {
            if o.crate_ && mv.not_human {
                // spec: S-0209 claim 4 (row WO1: a crate blocks a walker whose owner is not human-controlled; in our engine the neutral and special houses' walkers, an AI house counting as human-controlled)
                overlay_value = Some(Outcome::Blocked);
            } else if o.wall {
                // spec: S-0209 claim 4 (rows WO2 to WO4: walls by primary weapon and owner)
                overlay_value = Some(if !(mv.primary(w).has && mv.primary(w).wall) {
                    Outcome::Blocked
                } else if wall_allied_at(w, m, c_idx) {
                    // spec: S-0209 claim 4 (row WO3: a wall owned by an allied house)
                    Outcome::FriendlyObstacle
                } else {
                    // spec: S-0209 claim 4 (row WO4: a wall of another house, or without an owner)
                    Outcome::EnemyObstacle
                });
            }
        }
        Some(cell)
    };
    // 4c: occupants, listing order; overrides.
    let obj_li = usize::from(obj_layer == Layer::Deck);
    let list = &w.cells.lists[c_idx][obj_li];
    // spec: S-0209 claim 4 (row WP4: a building in the cell that is the walker's mission target, or has its reference point, S-0204 claim 4, in the mission-target cell)
    // Only checked against another occupant `oid != b`, so impossible when fewer than 2 occupants are listed.
    let wp4 = if list.len() >= 2 {
        mission.and_then(|mis| {
            list.iter().copied().find(|&b| {
                w.obj(b).is_some_and(|o| o.kind == Kind::Building)
                    && match mis {
                        Target::Object(t) => t == b,
                        Target::Cell(t) => w.reference_point(b).cell() == t,
                    }
            })
        })
    } else {
        None
    };
    let mut override_value: Option<Outcome> = None;
    let mut earlier_blocked = false;
    let mut later_blocked = false;
    let mut cval = overlay_value.unwrap_or(Outcome::Clear);
    let mut excused = false;
    for &oid in list {
        if oid == mover {
            continue;
        }
        let Some(o) = w.obj(oid) else { continue };
        let allied = mv.allied_to(w, o.owner);
        let in_cell_target = mission == Some(Target::Object(oid))
            || mission == Some(Target::Cell(c)) && o.pos.cell() == c;
        let wp2 = master == Some(oid) && crate::econ::slaves::unloading_cell(w, oid) == Some(c);
        let v: (bool, Option<Outcome>) = if wp2 {
            // spec: S-0209 claim 4 (row WP2: the walker's master at its unloading cell gives none, and the walker is excused from the vehicle-present flag)
            excused = true;
            (false, None)
        } else if in_cell_target && !crate::econ::power::being_erased(w, oid) {
            if crate::superweapons::protected(w, oid) {
                // spec: S-0209 claim 4 (row WP3: blocked when that occupant is invulnerable)
                (true, Some(Outcome::Blocked))
            } else {
                // spec: S-0209 claim 4 (row WP3: the mission target overrides: clear, unless that occupant is being erased)
                (true, Some(Outcome::Clear))
            }
        } else if wp4.is_some_and(|b| b != oid) && !crate::econ::power::being_erased(w, oid) {
            // spec: S-0209 claim 4 (row WP4: any other occupant of that building's cell gives none, unless it is being erased)
            (false, None)
        } else if o.kind == Kind::Building {
            let b = &r.buildings[o.type_index as usize];
            if building_gives_none(w, oid) {
                // spec: S-0209 claim 4 (rows WP7, WP11 and WP10 give none)
                (false, None)
            } else if b.gate && w.allied(o.owner, m.owner) {
                // spec: S-0209 claim 4 (row WP12: a closed gate allied with the walker, the gate owner's view)
                (false, Some(Outcome::ClosedFriendlyGate))
            } else if b.gate {
                // spec: S-0209 claim 4 (rows WP13 and WP14: any other closed gate: enemy obstacle with a primary weapon, else blocked; r55: WP13 tests the primary weapon, not *armed*)
                (
                    false,
                    Some(if mv.primary(w).has {
                        enemy_obstacle(w, mover, oid)
                    } else {
                        Outcome::Blocked
                    }),
                )
            } else if allied {
                // spec: S-0209 claim 4 (row WP19: allied building blocked)
                (false, Some(Outcome::Blocked))
            } else if o.cloak.state == crate::cloak::CloakState::Cloaked {
                // spec: S-0209 claim 4 (row WP21: cloaked enemy object, armed walker or not; the cloak state alone, Terms *cloaked*)
                (false, Some(Outcome::CloakedBlocker))
            } else if !armed {
                // spec: S-0209 claim 4 (row WP22: enemy object, unarmed walker)
                (false, Some(Outcome::Blocked))
            } else if b.raw.bridge_repair_hut.unwrap_or(false) {
                // spec: S-0209 claim 4 (row WP23: bridge repair hut blocked)
                (false, Some(Outcome::Blocked))
            } else {
                // spec: S-0209 claim 4 (row WP24: other enemy building, armed)
                (false, Some(enemy_obstacle(w, mover, oid)))
            }
        } else if o.kind == Kind::Terrain {
            // spec: S-0209 claim 4 (row WP27: a terrain object gives none; row WP22 excludes terrain objects)
            (false, None)
        } else if allied {
            match o.kind {
                Kind::Vehicle => {
                    let guarding = mv.beh_seen == Some(Behaviour::AreaGuard)
                        && m.guard_spot == Some(Target::Object(oid));
                    if guarding {
                        // spec: S-0209 claim 4 (row WP5: a vehicle the walker guards)
                        (false, Some(Outcome::Blocked))
                    } else if !moving_or_dest_obj(w, o) {
                        // spec: S-0209 claim 4 (row WP16: allied vehicle at rest)
                        (false, Some(Outcome::StationaryFriendly))
                    } else if crate::drive::between_steps_or_chain_obj(w, o) {
                        // spec: S-0209 claim 4 (row WP17: moving, between steps or at a chain point)
                        (false, Some(Outcome::MovingBlocker))
                    } else {
                        // spec: S-0209 claim 4 (row WP18: in the middle of a step)
                        (false, None)
                    }
                }
                // spec: S-0209 claim 4 (row WP19: allied aircraft blocked; WP20: allied infantry none)
                Kind::Aircraft => (false, Some(Outcome::Blocked)),
                _ => (false, None),
            }
        } else if o.cloak.state == crate::cloak::CloakState::Cloaked {
            // spec: S-0209 claim 4 (row WP21: cloaked enemy object, armed walker or not; the cloak state alone, Terms *cloaked*)
            (false, Some(Outcome::CloakedBlocker))
        } else if !armed {
            // spec: S-0209 claim 4 (row WP22)
            (false, Some(Outcome::Blocked))
        } else if o.kind == Kind::Infantry
            && o.cloak.disguise.is_some()
            && crate::cloak::appears_disguised(w, oid, m.owner)
        {
            // spec: S-0209 claim 4 (row WP25: enemy infantry that appears friendly to the walker's house through a disguise, armed walker) and S-0516 claim 35; a disguise with no disguise house is included)
            (false, Some(Outcome::StationaryFriendly))
        } else if o.kind == Kind::Infantry {
            // spec: S-0209 claim 4 (row WP26: other enemy infantry, armed: none)
            (false, None)
        } else {
            // spec: S-0209 claim 4 (row WP28: other enemy objects, armed)
            (false, Some(enemy_obstacle(w, mover, oid)))
        };
        if v.0 {
            if override_value.is_none() {
                override_value = Some(v.1.unwrap_or(Outcome::Clear));
            }
        } else if let Some(out) = v.1 {
            if out == Outcome::Blocked {
                if override_value.is_none() {
                    earlier_blocked = true;
                } else {
                    later_blocked = true;
                }
            }
            cval = cval.max(out);
        }
    }
    // spec: S-0209 claim 4 (4a: the zero walker speed check applies outside the listed cases, also when the mission-target override WP3 decides)
    if let Some(land) = plain_ground_land {
        if ((mv.entry.enterable_land_mask >> land) & 1) == 0 {
            return Outcome::Blocked;
        }
    } else if obj_layer == Layer::Ground
        && let Some(u) = mv.unit
        && let Some(class) = u.class
        && !passability::enterable_by_class_cell(
            r,
            cell_opt.expect("cell fetched when not plain ground"),
            Some(class),
            u.zone,
            false,
        )
    {
        return Outcome::Blocked;
    }
    if let Some(value) = override_value {
        // spec: S-0209 claim 4 (an override: blocked when an earlier value is blocked, else the override's value)
        let earlier = overlay_value == Some(Outcome::Blocked) || earlier_blocked;
        // spec: S-0209 Edge cases (`quirks.occupancy_override_hides_later_blockers` off: any blocked occupant decides)
        let later = !r.quirks.occupancy_override_hides_later_blockers && later_blocked;
        return if earlier || later {
            Outcome::Blocked
        } else {
            value
        };
    }
    let rec = &w.cells.occ[c_idx][usize::from(rec_layer == Layer::Deck)];
    // 4d: the record table.
    if rec.vehicle_present() && !excused && cval == Outcome::Clear {
        // spec: S-0209 claim 4 (row WR1)
        return Outcome::MovingBlocker;
    }
    if let Some(h) = rec.house {
        let allied = w.allied(m.owner, Some(h));
        if !allied {
            // spec: S-0209 claim 4 (rows WR2 and WR3)
            return if armed {
                cval.max(Outcome::EnemyObstacle)
            } else {
                Outcome::Blocked
            };
        }
        if rec.full() && matches!(cval, Outcome::Clear | Outcome::CloakedBlocker) {
            let still = list
                .iter()
                .filter(|&&id| {
                    w.obj(id).is_some_and(|o| {
                        o.kind == Kind::Infantry
                            && w.allied(m.owner, o.owner)
                            && !in_progress(w, id)
                    })
                })
                .count();
            // spec: S-0209 claim 4 (rows WR4 and WR5: exactly three still allies, quirks.stationary_friendly_exactly_three)
            let stationary = if r.quirks.stationary_friendly_exactly_three {
                still == 3
            } else {
                still >= 3
            };
            return if stationary {
                Outcome::StationaryFriendly
            } else {
                Outcome::MovingBlocker
            };
        }
    } else if rec.full() && cval == Outcome::Clear {
        // spec: S-0209 claim 4 (row WR6)
        return Outcome::Blocked;
    }
    // spec: S-0209 claim 4 (row WR7)
    cval
}

/// The entry outcome of a ground-vehicle mover for cell `c` (S-0209 claim
/// 5).
pub fn vehicle_outcome(w: &World, mover: ObjectId, c: CellXY, reference: i32) -> Outcome {
    Mover::of(w, mover).map_or(Outcome::Blocked, |m| {
        vehicle_outcome_of(w, &m, c, reference)
    })
}

/// Cursor query for a building that packs up (S-0214 GC9, S-0213 O15).
/// S-0209 leaves a building's own entry outcome open (Q-3492). Use the
/// vehicle's terrain restrictions with the building still on the map.
pub(crate) fn packing_outcome(
    w: &World,
    building: ObjectId,
    vehicle: &UnitRules,
    c: CellXY,
    reference: i32,
) -> Outcome {
    let Some(mover) = Mover::of(w, building) else {
        return Outcome::Blocked;
    };
    vehicle_outcome_of(w, &mover.with_unit(w, vehicle), c, reference)
}

/// [`vehicle_outcome`] for a mover read once.
pub fn vehicle_outcome_of(w: &World, mv: &Mover<'_>, c: CellXY, reference: i32) -> Outcome {
    let Some(c_idx) = w.cells.idx(c) else {
        return Outcome::Blocked;
    };
    vehicle_outcome_at(w, mv, c, c_idx, reference, None)
}

/// Fast-path [`vehicle_outcome_of`] with pre-resolved dense cell index `c_idx`
/// and optional `plain_ground_land` (`Some(land)` when the cell is known to be
/// non-deck, non-wall, non-crate, and `land < 16`).
pub(crate) fn vehicle_outcome_at(
    w: &World,
    mv: &Mover<'_>,
    c: CellXY,
    c_idx: usize,
    reference: i32,
    plain_ground_land: Option<u8>,
) -> Outcome {
    let (mover, m) = (mv.id, mv.o);
    let r = w.rules();
    let Some(u) = mv.unit else {
        return Outcome::Blocked;
    };
    let (obj_layer, rec_layer) = if plain_ground_land.is_some() {
        (Layer::Ground, Layer::Ground)
    } else {
        layers_for_idx(w, c_idx, reference)
    };
    // design: C7-P7 (S-0211 claims 10 and 12). A ship may use the
    // channel under a bridge, never the deck. Apply this before any
    // entry override, also for placement by a crate or a free unit.
    if mv.entry.water_only_checked && !crate::passability::suitable_surface(w, u, c, obj_layer) {
        return Outcome::Blocked;
    }
    let crusher = mv.crusher;
    // spec: S-0209 Terms (a ground vehicle is armed when it has a primary weapon at its current veterancy rank, or its type is a train)
    let armed = mv.primary(w).has || u.train;
    let mut overlay_value = None;
    let cell_opt = if plain_ground_land.is_some() {
        None
    } else {
        let cell = &w.cells.grid.cells()[c_idx];
        if cell.overlay != NO_OVERLAY
            && let Some(o) = r.overlays.get(usize::from(cell.overlay))
            && o.wall
        {
            let crushes_wall = (o.crushable && crusher) || u.zone == MovementZone::CrusherAll;
            let allied_wall = wall_allied_at(w, m, c_idx);
            overlay_value = if crushes_wall {
                if allied_wall {
                    // spec: S-0209 claim 5 (row VO2: a wall it crushes, allied owner: friendly obstacle)
                    Some(Outcome::FriendlyObstacle)
                } else {
                    // spec: S-0209 claim 5 (row VO3: a wall it crushes, other owner or none: none)
                    None
                }
            } else if !mv.primary(w).has {
                // spec: S-0209 claim 5 (row VO4: no primary weapon at the current veterancy rank)
                Some(Outcome::Blocked)
            } else if mv.primary(w).wall || (o.wood && mv.primary(w).wood) {
                // spec: S-0209 claim 5 (row VO5: friendly obstacle for an allied owner, enemy obstacle for another)
                Some(if allied_wall {
                    Outcome::FriendlyObstacle
                } else {
                    Outcome::EnemyObstacle
                })
            } else {
                // spec: S-0209 claim 5 (row VO6)
                Some(Outcome::Blocked)
            };
        }
        Some(cell)
    };
    let mut crushable_occupant = false;
    let mut self_listed = false;
    let mut override_value: Option<Outcome> = None;
    let mut earlier_blocked = false;
    let mut later_blocked = false;
    let mut cval = overlay_value.unwrap_or(Outcome::Clear);
    let obj_li = usize::from(obj_layer == Layer::Deck);
    let beh_seen = mv.beh_seen;
    let area_guard = beh_seen == Some(Behaviour::AreaGuard);
    for &oid in &w.cells.lists[c_idx][obj_li] {
        if oid == mover {
            // spec: S-0209 claim 5 (row VP1: itself; excused from the vehicle-present flag)
            self_listed = true;
            continue;
        }
        let Some(o) = w.obj(oid) else { continue };
        let allied = mv.allied_to(w, o.owner);
        let v: Option<Outcome>;
        let mut over = false;
        match o.kind {
            Kind::Building => {
                let b = &r.buildings[o.type_index as usize];
                if m.contact == Some(oid) && !blocking_cell(w, oid, c) {
                    // spec: S-0209 claim 5 (row VP3: a building the vehicle is in contact with, on a cell that is not one of its blocking cells: none; part 5d: the first matching row from the top, so VP3 comes before rows VP5 to VP7)
                    v = None;
                } else if b.absorb.vehicle
                    && beh_seen == Some(Behaviour::Enter)
                    && m.dest == Some(Target::Object(oid))
                    && !crate::econ::power::being_erased(w, oid)
                {
                    // spec: S-0209 claim 5 (row VP5: a building that absorbs units, the vehicle's behaviour enter and its destination that building, unless being erased: overrides, clear)
                    over = true;
                    v = Some(Outcome::Clear);
                } else if b.raw.grinding.unwrap_or(false)
                    && beh_seen == Some(Behaviour::Eaten)
                    && m.dest == Some(Target::Object(oid))
                    && !crate::econ::power::being_erased(w, oid)
                {
                    // spec: S-0209 claim 5 (row VP6: a building that grinds units, the vehicle's behaviour eaten and its destination that building, unless being erased: overrides, clear) and S-0603 claim 4
                    over = true;
                    v = Some(Outcome::Clear);
                } else if b.raw.grinding.unwrap_or(false)
                    && w.cells.list(m.pos.cell(), Layer::Ground).contains(&oid)
                {
                    // spec: S-0209 claim 5 (row VP7: a building that grinds units and is also listed in the cell the vehicle stands in: overrides, clear) and S-0603 claim 4
                    over = true;
                    v = Some(Outcome::Clear);
                } else if b.gate && crate::process::gate_open(w, oid) {
                    // spec: S-0209 claim 5 (row VP8: an open gate gives none; open or closed by S-0215 claim 35)
                    v = None;
                } else if b.gate && w.allied(o.owner, m.owner) {
                    // spec: S-0209 claim 5 (row VP9: a closed gate allied with the vehicle, the gate owner's view)
                    v = Some(Outcome::ClosedFriendlyGate);
                } else if b.gate {
                    // spec: S-0209 claim 5 (rows VP10 and VP11: any other closed gate: enemy obstacle with a primary weapon, else blocked)
                    v = Some(if armed {
                        Outcome::EnemyObstacle
                    } else {
                        Outcome::Blocked
                    });
                } else if b.invisible || b.raw.firestorm_wall.unwrap_or(false) {
                    // spec: S-0209 claim 5 (rows VP13, VP15: invisible, firestorm off: none)
                    v = None;
                } else if (b.raw.unit_repair.unwrap_or(false) || b.raw.bunker.unwrap_or(false))
                    && !blocking_cell(w, oid, c)
                {
                    // spec: S-0209 claim 5 (row VP12: repair or bunker building off its blocking cells)
                    v = None;
                } else if b.raw.bib.unwrap_or(false) && c.x - o.pos.cell().x == o.foundation.0 - 1 {
                    // spec: S-0209 claim 5 (row VP16: the last column along x of a building with a bib)
                    v = None;
                } else if allied {
                    // spec: S-0209 claim 5 (row VP19)
                    v = Some(Outcome::Blocked);
                } else if o.cloak.state == crate::cloak::CloakState::Cloaked {
                    // spec: S-0209 claim 5 (row VP24: cloaked enemy object; the cloak state alone, Terms *cloaked*)
                    v = Some(Outcome::CloakedBlocker);
                } else if crusher && crushable_by_non_allied(w, r, u.omni_crusher, o) {
                    crushable_occupant = true;
                    v = None;
                } else if !armed {
                    // spec: S-0209 claim 5 (row VP26)
                    v = Some(Outcome::Blocked);
                } else if b.raw.bridge_repair_hut.unwrap_or(false) {
                    // spec: S-0209 claim 5 (row VP27)
                    v = Some(Outcome::Blocked);
                } else {
                    // spec: S-0209 claim 5 (row VP28)
                    v = Some(Outcome::EnemyObstacle);
                }
            }
            Kind::Terrain => {
                // spec: S-0209 claim 5 (rows VP26 and VP29: unarmed blocked; the weapon against wood decides)
                v = Some(if !armed {
                    Outcome::Blocked
                } else if mv.primary(w).wood {
                    Outcome::EnemyObstacle
                } else {
                    Outcome::Blocked
                });
            }
            _ => {
                if beh_seen == Some(Behaviour::Enter)
                    && m.dest == Some(Target::Object(oid))
                    && o.kind == Kind::Vehicle
                {
                    // spec: S-0209 claim 5 (row VP17: the vehicle it enters)
                    over = true;
                    v = Some(Outcome::Clear);
                } else if area_guard && m.guard_spot == Some(Target::Object(oid)) {
                    // spec: S-0209 claim 5 (row VP18)
                    v = Some(Outcome::Blocked);
                } else if allied {
                    if !counts_as_moving_obj(w, o) {
                        // spec: S-0209 claim 5 (row VP20)
                        v = Some(Outcome::StationaryFriendly);
                    } else if close_case_mover(w, mv, o) {
                        // spec: S-0209 claim 5 (row VP21: the close case of S-0212 claim 27)
                        v = Some(Outcome::Blocked);
                    } else if (o.kind != Kind::Infantry
                        && crate::drive::between_steps_or_chain_obj(w, o))
                        || crate::drive::at_chain_point_obj(o)
                    {
                        // spec: S-0209 claim 5 (row VP22) and S-0212 claim 27 (a moving allied vehicle between steps, or any unit at a chain point: moving blocker)
                        v = Some(Outcome::MovingBlocker);
                    } else {
                        // spec: S-0209 claim 5 (row VP23) and S-0212 claim 27 (any other moving allied unit, moving infantry among them, gives no outcome of its own)
                        v = None;
                    }
                } else if o.cloak.state == crate::cloak::CloakState::Cloaked {
                    // spec: S-0209 claim 5 (row VP24: cloaked enemy object; the cloak state alone, Terms *cloaked*)
                    v = Some(Outcome::CloakedBlocker);
                } else if crusher && crushable_by_non_allied(w, r, u.omni_crusher, o) {
                    // spec: S-0209 claim 5 (row VP25: a crushable occupant)
                    crushable_occupant = true;
                    v = None;
                } else if !armed {
                    // spec: S-0209 claim 5 (row VP26)
                    v = Some(Outcome::Blocked);
                } else {
                    // spec: S-0209 claim 5 (row VP30)
                    v = Some(Outcome::EnemyObstacle);
                }
            }
        }
        if over && override_value.is_none() {
            override_value = Some(v.unwrap_or(Outcome::Clear));
            continue;
        }
        if let Some(out) = v {
            if out == Outcome::Blocked {
                if override_value.is_none() {
                    earlier_blocked = true;
                } else {
                    later_blocked = true;
                }
            }
            cval = cval.max(out);
        }
    }
    if let Some(value) = override_value {
        // spec: S-0209 claim 5 (the override rule as in claim 4)
        let earlier = overlay_value == Some(Outcome::Blocked) || earlier_blocked;
        // spec: S-0209 Edge cases (`quirks.occupancy_override_hides_later_blockers` off)
        let later = !r.quirks.occupancy_override_hides_later_blockers && later_blocked;
        return if earlier || later {
            Outcome::Blocked
        } else {
            value
        };
    }
    // spec: S-0209 claim 5 (5a: the zero speed check applies outside the listed cases)
    if let Some(land) = plain_ground_land {
        if ((mv.entry.enterable_land_mask >> land) & 1) == 0 {
            return Outcome::Blocked;
        }
    } else if obj_layer == Layer::Ground
        && !passability::enterable_by_class_cell(
            r,
            cell_opt.expect("cell fetched when not plain ground"),
            u.class,
            u.zone,
            false,
        )
    {
        return Outcome::Blocked;
    }
    if u.restricted_to.is_some()
        && !passability::restricted_allows_at(
            w,
            cell_opt.unwrap_or_else(|| &w.cells.grid.cells()[c_idx]),
            c_idx,
            u.restricted_to,
            obj_layer == Layer::Deck,
        )
    {
        return Outcome::Blocked;
    }
    let rec = &w.cells.occ[c_idx][usize::from(rec_layer == Layer::Deck)];
    let flag = rec.vehicle_present() && !self_listed;
    // 5e: the record table.
    if cval != Outcome::Clear {
        // spec: S-0209 claim 5 (row VR1)
        return cval;
    }
    if crushable_occupant && flag {
        // spec: S-0209 claim 5 (row VR2: the first vehicle of the ground layer decides, quirks.crusher_entry_ground_layer)
        let layer = if r.quirks.crusher_entry_ground_layer {
            Layer::Ground
        } else {
            obj_layer
        };
        let first = w
            .cells
            .list(c, layer)
            .iter()
            .copied()
            .find(|&id| w.obj(id).is_some_and(|o| o.kind == Kind::Vehicle));
        return match first {
            Some(v) if crushable_by(w, mover, v) => Outcome::Clear,
            _ => Outcome::MovingBlocker,
        };
    }
    if crushable_occupant {
        // spec: S-0209 claim 5 (row VR3)
        return Outcome::Clear;
    }
    let any_taken = rec.marks.iter().any(Option::is_some);
    if !any_taken && !flag {
        // spec: S-0209 claim 5 (row VR4)
        return Outcome::Clear;
    }
    if flag {
        // spec: S-0209 claim 5 (row VR5)
        return Outcome::MovingBlocker;
    }
    if rec.house.is_some_and(|h| w.allied(m.owner, Some(h))) {
        // spec: S-0209 claim 5 (row VR6)
        return Outcome::MovingBlocker;
    }
    if crusher {
        // spec: S-0209 claim 5 (row VR7)
        return Outcome::Clear;
    }
    if u.train {
        // spec: S-0209 claim 5 (row VR8)
        return Outcome::EnemyObstacle;
    }
    if !mv.primary(w).has {
        // spec: S-0209 claim 5 (row VR9: no primary weapon at the current veterancy rank)
        return Outcome::Blocked;
    }
    // spec: S-0209 claim 5 (row VR10)
    if mv.primary(w).ground {
        Outcome::EnemyObstacle
    } else {
        Outcome::Blocked
    }
}

/// Whether `c` is one of the building's blocking cells (S-0209 Terms).
pub fn blocking_cell(w: &World, b: ObjectId, c: CellXY) -> bool {
    let Some(o) = w.obj(b) else { return false };
    let rows = w.rules().buildings[o.type_index as usize]
        .raw
        .number_impassable_rows;
    let tl = o.pos.cell();
    // spec: S-0209 Terms and S-0606 claim 7 (a bunker type in which a unit sits: every foundation cell blocks)
    if crate::structures::bunker::is_bunker(w, b) && crate::structures::bunker::occupied(w, b) {
        return true;
    }
    match rows {
        // spec: S-0209 Terms (no impassable-rows value: every foundation cell blocks)
        None => true,
        // spec: S-0209 Terms (cells fewer than k cells along x from the top-left cell)
        Some(k) => c.x - tl.x < k,
    }
}

/// The close case of S-0212 claim 27.
pub fn close_case(w: &World, mover: ObjectId, occupant: ObjectId) -> bool {
    let (Some(m), Some(o)) = (w.obj(mover), w.obj(occupant)) else {
        return false;
    };
    close_case_objs(w, m, o)
}

/// Fast-path [`close_case`] for an already-constructed [`Mover`]: rejects
/// occupants farther than 520 leptons on x or y before computing the
/// occupant's interpolated facing (`o.body.value(w.tick)`).
#[inline]
fn close_case_mover(w: &World, mv: &Mover<'_>, o: &Object) -> bool {
    let m = mv.o;
    let dx = i64::from(o.pos.x - m.pos.x);
    let dy = i64::from(o.pos.y - m.pos.y);
    // nocite: safe upper bound (> 511 even under 14-bit table-root truncation)
    if dx.abs() > 520 || dy.abs() > 520 {
        return false;
    }
    let t = w.tick;
    let fo = o.body.value(t);
    if glasnost_num::geom::eight_direction(fo.wrapping_add(mv.close_turn)) != mv.fm8 {
        return false;
    }
    let dz = i64::from(o.pos.z - m.pos.z);
    let q = w.rules().quirks;
    // spec: S-0212 claim 27 (spatial distance of F6c at most 511 leptons)
    let d = glasnost_num::geom::root_floor(
        (dx * dx + dy * dy + dz * dz) as u64,
        q.table_root_distance,
        w.rules().mode,
    );
    // spec: S-0212 claim 27 (at most 511 leptons)
    if d > 511 {
        return false;
    }
    glasnost_num::geom::eight_direction(glasnost_num::geom::direction(dx, dy, q.table_direction))
        == mv.fm8
}

#[inline]
fn close_case_objs(w: &World, m: &Object, o: &Object) -> bool {
    let dx = i64::from(o.pos.x - m.pos.x);
    let dy = i64::from(o.pos.y - m.pos.y);
    // nocite: safe upper bound (> 511 even under 14-bit table-root truncation)
    if dx.abs() > 520 || dy.abs() > 520 {
        return false;
    }
    let t = w.tick;
    let q = w.rules().quirks;
    let fm = m.body.value(t);
    let fo = o.body.value(t);
    // spec: S-0212 claim 27 (the occupant's facing turned by 32767, or 32768 with quirks.opposite_facing_reversal off)
    let turn: u16 = if q.opposite_facing_reversal {
        32767
    } else {
        32768
    };
    let fm8 = glasnost_num::geom::eight_direction(fm);
    if glasnost_num::geom::eight_direction(fo.wrapping_add(turn)) != fm8 {
        return false;
    }
    let dz = i64::from(o.pos.z - m.pos.z);
    // spec: S-0212 claim 27 (spatial distance of F6c at most 511 leptons)
    let d = glasnost_num::geom::root_floor(
        (dx * dx + dy * dy + dz * dz) as u64,
        q.table_root_distance,
        w.rules().mode,
    );
    // spec: S-0212 claim 27 (at most 511 leptons)
    if d > 511 {
        return false;
    }
    glasnost_num::geom::eight_direction(glasnost_num::geom::direction(dx, dy, q.table_direction))
        == fm8
}

/// The free side positions of a cell layer's record, by S-0208's table O
/// row for a class (S-0208 claim 3).
pub fn first_free(w: &World, c: CellXY, l: Layer, row: &[u8]) -> Option<u8> {
    let rec = w.cells.occ(c, l)?;
    row.iter().copied().find(|&p| !rec.taken(p))
}

/// Whether a walker gets no standing position in a cell because of the
/// vehicle-present or object-present flag (S-0209 claim 3; S-0208 claim 3
/// first row).
pub fn no_position_by_flags(w: &World, c: CellXY, walker_layer: Layer) -> bool {
    let rec = w.cells.occ(c, walker_layer);
    let ground = w.cells.occ(c, Layer::Ground);
    // spec: S-0209 claim 3 (the object-present flag keeps walkers out unless an open gate stands in the cell)
    let open_gate = || {
        w.cells
            .list(c, Layer::Ground)
            .iter()
            .any(|&g| crate::process::gate_open(w, g))
    };
    rec.is_some_and(|r| r.vehicle_present())
        || (ground.is_some_and(|g| g.others > 0) && !open_gate())
}

/// The side positions (used by tests).
pub const SIDES: [u8; 3] = position::SIDES; // spec: S-0208 table P (the three side positions)

#[cfg(test)]
mod override_tests {
    use super::*;
    use crate::testkit;

    // spec: S-0209 claims 4, 5 and 13, scenario C18 and Edge cases (WP3 and VP17)
    #[test]
    fn enter_override_can_hide_only_a_later_blocker() {
        let mut r = testkit::combat_ruleset();
        r.sim.infantry.get_mut("WALKER").unwrap().primary = None;
        // nocite: synthetic map, seed, positions, houses and facings
        let cell = CellXY::new(16, 16);
        for hide_later in [false, true] {
            r.globals.quirks.occupancy_override_hides_later_blockers = hide_later;
            for blocker_first in [false, true] {
                let mut w = testkit::game_with(&r, 16, 7);
                let target = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
                let expected = if blocker_first {
                    // spec: S-0209 WP22 and VP26 (both movers are unarmed)
                    let enemy = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, cell, 0);
                    assert_eq!(w.cells.list(cell, Layer::Ground), &[enemy, target]);
                    Outcome::Blocked
                } else {
                    // spec: S-0209 WP19 and VP19 (ordinary allied building)
                    let building = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, cell, 0);
                    assert_eq!(w.cells.list(cell, Layer::Ground), &[target, building]);
                    if hide_later {
                        Outcome::Clear
                    } else {
                        Outcome::Blocked
                    }
                };
                let walker =
                    testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, CellXY::new(15, 16), 0);
                let vehicle =
                    testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, CellXY::new(16, 15), 0);
                for id in [walker, vehicle] {
                    let mover = w.obj_mut(id).unwrap();
                    mover.beh.current = Some(Behaviour::Enter);
                    mover.dest = Some(Target::Object(target));
                }
                assert_eq!(
                    infantry_outcome(&w, walker, cell, reference_level(&w, walker)),
                    expected,
                    "WP3 blocker_first={blocker_first}, hide_later={hide_later}"
                );
                assert_eq!(
                    vehicle_outcome(&w, vehicle, cell, reference_level(&w, vehicle)),
                    expected,
                    "VP17 blocker_first={blocker_first}, hide_later={hide_later}"
                );
            }
        }
    }
}

#[cfg(test)]
mod weapon_tests {
    use super::*;
    use crate::testkit;

    fn walker(r: &glasnost_rules::schema::Ruleset, elite: bool) -> (World, ObjectId) {
        let mut w = testkit::game_with(r, 16, 7);
        let id = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, CellXY::new(16, 16), 0);
        if elite {
            // spec: S-0311 claim 1 (elite at experience 2)
            let mode = w.rules().mode;
            w.obj_mut(id).unwrap().combat.experience =
                glasnost_num::F64::from_i64(2, mode).to_f32(mode);
        }
        (w, id)
    }

    // spec: S-0209 Terms (primary presence), S-0214 Import mapping (AG defaults to yes)
    #[test]
    fn unknown_primary_counts_as_named_but_an_absent_primary_does_not() {
        let mut r = testkit::combat_ruleset();
        for name in [None, Some(""), Some("Unknown")] {
            r.sim.infantry.get_mut("WALKER").unwrap().primary = name.map(String::from);
            let (w, id) = walker(&r, false);
            let mv = Mover::of(&w, id).unwrap();
            assert_eq!(named_weapons(mv.o, mv.unit)[0], name.map(|_| None));
            let primary = mv.primary(&w);
            assert_eq!(primary.has, name.is_some());
            assert_eq!(primary.ground, name.is_some());
            assert!(!primary.wall && !primary.wood && !mv.walker.unwrap().0);
        }
    }

    // spec: S-0209 Terms (mean damage truncates after counting all named slots)
    #[test]
    fn unknown_secondary_counts_in_the_walker_mean() {
        let mut r = testkit::combat_ruleset();
        r.sim.weapons.get_mut("Rifle").unwrap().damage = Some(1);
        for name in [None, Some(""), Some("Unknown")] {
            r.sim.infantry.get_mut("WALKER").unwrap().secondary = name.map(String::from);
            let (w, id) = walker(&r, false);
            let mv = Mover::of(&w, id).unwrap();
            assert_eq!(mv.walker.unwrap().0, name.is_none());
        }
    }

    // spec: S-0209 Terms and S-0311 claim 6 (an omitted elite slot falls back independently)
    #[test]
    fn an_unknown_elite_name_overrides_the_ordinary_slot() {
        let mut r = testkit::combat_ruleset();
        for name in [None, Some(""), Some("Unknown")] {
            r.sim.infantry.get_mut("WALKER").unwrap().elite_primary = name.map(String::from);
            let (w, id) = walker(&r, true);
            let mv = Mover::of(&w, id).unwrap();
            assert!(mv.primary(&w).has);
            assert_eq!(mv.walker.unwrap().0, name.is_none());
        }
    }

    // spec: S-0209 Terms (existing named-slot seam), S-0308 claim 1 (numbered combat slots)
    #[test]
    fn occupancy_still_reads_named_slots_on_a_numbered_type() {
        let mut r = testkit::combat_ruleset();
        let unit = r.sim.infantry.get_mut("WALKER").unwrap();
        unit.turret_count = Some(1);
        unit.weapon_count = Some(1);
        unit.combat.weapon_slots = Some(vec!["Gun".into()]);
        unit.combat.elite_weapon_slots = Some(vec!["Rifle".into()]);
        unit.elite_primary = Some("Gun".into());
        for elite in [false, true] {
            let (w, id) = walker(&r, elite);
            let mv = Mover::of(&w, id).unwrap();
            let ids = &w.rules().combat.weapon_index;
            let tc = crate::combat::veterancy::type_combat(&w, id).unwrap();
            let numbered = if elite {
                tc.elite_slots[0]
            } else {
                tc.slots[0]
            };
            assert_eq!(numbered, Some(ids[if elite { "Rifle" } else { "Gun" }]));
            assert_eq!(
                named_weapons(mv.o, mv.unit)[0],
                Some(Some(ids[if elite { "Gun" } else { "Rifle" }]))
            );
            assert_eq!(mv.primary(&w).wall, elite);
        }
    }

    // spec: S-0209 Terms and VR9/VR10, S-0308 claim 1 (numbered slots
    // ignore empty strings, named slots use the exact weapon name)
    #[test]
    fn numbered_vehicle_uses_independent_named_weapons_even_for_empty_names() {
        let mut r = testkit::combat_ruleset();
        let gun = r.sim.weapons["Gun"].clone();
        r.sim.weapons.insert(String::new(), gun);
        r.sim.projectiles.get_mut("Bullet").unwrap().ag = Some(false);
        for (primary, elite, expected) in [
            (None, None, None),
            (Some("Rifle"), None, Some("Rifle")),
            (Some("Gun"), Some("Unknown"), Some("Unknown")),
            (Some("Rifle"), Some(""), Some("")),
            (Some(""), None, Some("")),
        ] {
            let unit = r.sim.vehicles.get_mut("BUGGY").unwrap();
            unit.turret_count = Some(1);
            unit.weapon_count = Some(1);
            unit.combat.weapon_slots = Some(vec![primary.unwrap_or_default().into()]);
            unit.combat.elite_weapon_slots = Some(Vec::new());
            unit.primary = primary.map(String::from);
            unit.elite_primary = elite.map(String::from);
            let mut w = testkit::game_with(&r, 16, 7);
            let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, CellXY::new(16, 16), 0);
            let mode = w.rules().mode;
            // spec: S-0311 claim 1 (elite at experience 2)
            w.obj_mut(id).unwrap().combat.experience =
                glasnost_num::F64::from_i64(2, mode).to_f32(mode);
            let mv = Mover::of(&w, id).unwrap();
            let entry = expected.map(|n| w.rules().combat.weapon_index.get(n).copied());
            assert_eq!(named_weapons(mv.o, mv.unit)[0], entry);
            let p = mv.primary(&w);
            assert_eq!(p.has, expected.is_some());
            assert_eq!(p.wall, expected == Some(""));
            assert_eq!(p.ground, expected.is_some_and(|name| name != "Rifle"));
        }
    }

    // spec: S-0209 claims 4 and 5, S-0214 Import mapping (AG absent: yes)
    #[test]
    fn missing_projectile_and_warhead_keep_independent_defaults() {
        let mut r = testkit::combat_ruleset();
        r.sim.projectiles.get_mut("Bullet").unwrap().ag = Some(false);
        for missing_projectile in [false, true] {
            let weapon = r.sim.weapons.get_mut("Rifle").unwrap();
            weapon.projectile = Some(
                if missing_projectile {
                    "Unknown"
                } else {
                    "Bullet"
                }
                .into(),
            );
            weapon.warhead = Some(if missing_projectile { "HE" } else { "Unknown" }.into());
            let (w, id) = walker(&r, false);
            let mv = Mover::of(&w, id).unwrap();
            let p = mv.primary(&w);
            assert!(p.has && !p.wood);
            assert_eq!(p.wall, missing_projectile);
            assert_eq!(p.ground, missing_projectile);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::Locomotor;
    use crate::testkit;

    // design: C7-P7 (S-0211 claims 10 and 12): a building that packs up into
    // a water-only vehicle is asked with that vehicle's restrictions, not
    // with those of the building (which has no unit type). Its land class
    // alone would let it onto dry land.
    #[test]
    fn a_packed_ship_is_not_sent_onto_land() {
        for unchecked in [false, true] {
            let mut r = testkit::combat_ruleset();
            r.globals.quirks.unchecked_unit_placement = unchecked;
            let mut w = testkit::game_with(&r, 20, 7);
            let yard = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, CellXY::new(24, 24), 0);
            let car = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, CellXY::new(20, 20), 0);
            let to = CellXY::new(22, 22);
            let o = w.obj(car).unwrap();
            let driven = w.rules().unit(o.kind, o.type_index).unwrap().clone();
            let mut sailed = driven.clone();
            sailed.locomotor = Locomotor::Ship;
            let ask = |u: &UnitRules| packing_outcome(&w, yard, u, to, reference_level(&w, yard));
            assert_eq!(ask(&driven), Outcome::Clear, "unchecked {unchecked}");
            let want = if unchecked {
                Outcome::Clear
            } else {
                Outcome::Blocked
            };
            assert_eq!(ask(&sailed), want, "unchecked {unchecked}");
        }
    }
}
