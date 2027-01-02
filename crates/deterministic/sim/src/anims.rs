//! Ordinary animations in play (S-0109; S-0203 claim 2): every animation
//! that no specialised model plays (burning walkers, infantry-making,
//! domination, depot slot and virus-death animations, storm clouds) is an
//! object of the update order here. It is created at the event that makes
//! it and appended to the update order (S-0109 claim 29), takes its creation
//! draws and, with no loop delay, its start event at once (claims 13 and
//! 28; S-0202 claim 10), then plays the stage clock of
//! [`crate::anim_clock`] in its own turns with its draws from the scenario
//! stream (claim 28): the middle event when μ > 0 (claim 14), damage over
//! time (claim 17, F5), the start event at the end of a loop delay and at a
//! follow-up switch (claims 11, 13 and 15), and its removal at its end
//! (claim 16), a removal from the update order (S-0203 claim 10). An
//! attached animation follows its owner; at each event of claim 22's *End
//! with the owner* list ([`owner_ended`]) it leaves the drawn animations
//! for [`AnimWorld::ended`] and is deleted at its next update.
//!
//! An animation whose type is a bouncing type at its creation also carries
//! a flight (S-0319, [`crate::bounce`]): its creation places it, and each
//! of its turns takes the motion step first, ending it at a landing with
//! the landing's effects; otherwise the trailer of any type that names one
//! (S-0319 claim 12) and then the stage update follow. Only the mark of an
//! infantry-making animation comes before the motion step, at its point
//! from the step before (S-0611 claim 15).

use std::collections::BTreeMap;

use glasnost_num::F64;
use serde::{Deserialize, Serialize};

use crate::anim_clock::{AnimQuirks, Creation, Env, Playback, Player};
use crate::combat::area::{self, Detonation};
use crate::rules::{AnimRules, Kind};
use crate::world::{HouseId, ObjectId, Pos, World};

/// The ordinary animations in play.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimWorld {
    /// The animations, by number in the update order.
    pub anims: BTreeMap<ObjectId, Anim>,
    /// The attached animations that have ended with their owner (S-0109
    /// claim 22, *End with the owner*), with their roles: no longer drawn,
    /// still in the update order until their next turn deletes them.
    #[serde(default)]
    pub ended: BTreeMap<ObjectId, Role>,
    /// The animation taking its turn, while its playback runs (it is out of
    /// [`AnimWorld::anims`] then). Never set between turns.
    #[serde(skip)]
    current: Option<Current>,
    /// Number of animations temporarily removed from [`AnimWorld::anims`]
    /// while their turn runs (including trailer creation before `current` is
    /// set), so live-animation capacity checks count them accurately.
    #[serde(skip)]
    in_turn: usize,
    /// Each nuclear strike missile's warning marker, by the missile's
    /// number (S-0513 claim 11): the marker leaves play inside its
    /// missile's removal ([`missile_left`]). An entry whose marker has
    /// ended by its own playback stays until its missile leaves.
    #[serde(default)]
    pub markers: BTreeMap<ObjectId, ObjectId>,
}

impl AnimWorld {
    /// Total live ordinary animations, including any temporarily popped for `turn`.
    pub(crate) fn live_count(&self) -> usize {
        self.anims.len().saturating_add(self.in_turn)
    }
}

/// Ordinary and domination animations, infantry makers and burning walkers share one live ceiling.
pub(crate) fn live_animation_count(w: &World) -> usize {
    w.anims
        .live_count()
        .saturating_add(w.domination.live_count())
        .saturating_add(w.mutation.live_count())
        .saturating_add(w.walkers.len())
}

pub(crate) fn live_cap_reached(w: &World) -> bool {
    live_animation_count(w) >= crate::combat::projectile::MAX_SCRIPTED_PROJECTILES
}

/// The animation taking its turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Current {
    id: ObjectId,
    role: Role,
    /// Its owner, when attached.
    owner: Option<ObjectId>,
    /// Something removed it during that turn.
    gone: bool,
    /// Its owner met an event of S-0109 claim 22's *End with the owner*
    /// list during that turn.
    owner_ended: bool,
}

/// What an animation is to the rest of the game, beyond its playback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    /// An ordinary animation.
    #[default]
    Ordinary,
    /// A tile animation started before the second recalculation pass of
    /// map loading: none survives loading (S-0010 claim 19).
    FirstPassTile,
    /// A paratrooper's parachute (S-0522 claim 13): its end detaches it
    /// from the falling unit.
    Parachute,
    /// A house's teleport source marker (S-0513 claims 33 and 34).
    SourceMarker(HouseId),
    /// A drainer's drain animation (S-0608 claims 5 and 14).
    Drain(ObjectId),
    /// A grappling parasite's grab animation (S-0614 claim 25), with the
    /// house whose house-colour palette and the cell whose unscaled ground
    /// level the parasite last gave it.
    Grab {
        /// The grappling parasite.
        parasite: ObjectId,
        /// The parasite's house, for its palette.
        house: Option<HouseId>,
        /// The host's cell, for its brightness.
        cell: Option<glasnost_map::CellXY>,
    },
}

/// What ties a nuclear strike's warning marker to its missile (S-0513
/// claim 11): a link of lifetime only, so the marker leaves play inside
/// that missile's removal ([`missile_left`]). It is not attached in the
/// sense of S-0109 claim 22: it keeps its place at the target cell's
/// centre and has no owner object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarningMarker {
    /// The missile it is tied to (a projectile).
    pub missile: ObjectId,
    /// The launching house, which the marker's viewer test reads
    /// (presentation); `None` for a strike with no house.
    pub house: Option<HouseId>,
}

/// One ordinary animation in play.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anim {
    /// Its current type, by registration index (it changes at a follow-up
    /// switch); `None` for a follow-up name no type is registered under.
    pub anim: Option<u32>,
    /// Its stage clock.
    pub player: Player,
    /// Its position; `None` for a resource glint, whose position no spec
    /// gives (S-0202 claim 14).
    pub pos: Option<Pos>,
    /// The owner it is attached to and its displacement from the owner's
    /// position at attachment, height included (S-0109 claim 22).
    pub owner: Option<(ObjectId, Pos)>,
    /// The damage accumulator *A* of F5.
    pub acc: F64,
    /// What it is to the rest of the game.
    pub role: Role,
    /// Its flight, when its type was a bouncing type at its creation (S-0319
    /// claim 1): it moves by S-0319 for as long as it is in play, whatever
    /// type it switches to (claim 11).
    #[serde(default)]
    pub flight: Option<crate::bounce::Flight>,
    /// Made through a link on a loop of animation types: it makes nothing
    /// through such a link itself, whatever type it switches to (#224,
    /// #174; [`crate::loops`]).
    #[serde(default)]
    pub looped: bool,
    /// Its infantry-making state (S-0611 claims 8 to 11 and 15, #291): set
    /// at its creation when its type is infantry-making, whether it is
    /// fixed, attached to an owner or bouncing.
    #[serde(default)]
    pub making: Option<crate::mutation::Making>,
    /// The missile and launching house of a nuclear strike's warning marker
    /// (S-0513 claim 11, #441); `None` for every other animation.
    #[serde(default)]
    pub warning: Option<WarningMarker>,
}

/// What a creator gives a new ordinary animation besides its type and
/// place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spawn {
    /// Initial loop delay, repeat factor and reverse request (S-0109 claims
    /// 7, 8, 11 and 29).
    pub creation: Creation,
    /// The owner it is attached to and its displacement (S-0109 claim 22).
    pub owner: Option<(ObjectId, Pos)>,
    /// Its role.
    pub role: Role,
    /// Made by an animation through a link on a loop of animation types
    /// ([`Anim::looped`]).
    pub looped: bool,
    /// A warning marker's missile and house ([`Anim::warning`]).
    pub warning: Option<WarningMarker>,
}

/// A created animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spawned {
    /// Its number in the update order; `None` when the rules list no such
    /// type (S-0004 claim 3: no fields, no draw, nothing in play).
    pub id: Option<ObjectId>,
    /// The stage delay the creation's ranged draw gave (S-0109 claim 3),
    /// when one was taken.
    pub delay: Option<i32>,
}

/// The damage factor *c* of F5 for an animation attached to a terrain
/// object.
const TERRAIN_FACTOR: i64 = 5; // spec: S-0109 claim 17, F5 and Constants (5δ when attached to a terrain object)

/// Creates an ordinary animation of type `name` at `at` (S-0109 claim 29):
/// its creation draws (S-0202 claim 10), its start event when it has no
/// loop delay (claim 13), then it enters the update order at the end
/// (S-0203 claims 3 and 4).
pub fn spawn(w: &mut World, name: &str, at: Option<Pos>, s: Spawn) -> Spawned {
    let index = anim_index(w, name.as_bytes());
    spawn_index(w, index, at, s)
}

/// [`spawn`] for the type with registration index `index` (`None`: no
/// such type), already looked up by name.
pub fn spawn_index(w: &mut World, index: Option<u32>, at: Option<Pos>, s: Spawn) -> Spawned {
    if w.object_cap_active() && live_cap_reached(w) {
        return Spawned::default();
    }
    let rules = w.rules_arc();
    let Some(index) = index else {
        return Spawned::default();
    };
    let Some(a) = rules.animations.get(index as usize) else {
        return Spawned::default();
    };
    // spec: S-0109 claim 29 and S-0202 claim 10 (the creation draws are taken at the creation)
    let (drawn, raws) = crate::load::creation_draws(w, a);
    // spec: S-0319 claims 1 to 3 (a bouncing type at creation: the first velocity from the three raw values; a falling animation is placed at its creation point, a meteor animation at its start position)
    let (at, flight) = match (raws, at) {
        (Some(r), Some(p)) => {
            let (placed, f) = crate::bounce::create(w, a, r, p);
            (Some(placed), Some(f))
        }
        // An animation whose position is not carried (a resource glint) has no point to fly from.
        _ => (at, None),
    };
    if s.creation.loop_delay <= 0 {
        // spec: S-0109 claim 13 and State and ordering (created with no loop delay: the start event in the same tick)
        crate::load::start_event(w, a, at.map(|p| (p.x, p.y, p.z)), true);
    }
    // A creator's loop delay defers the start event to the delay's end (claim 11).
    let play = crate::mutation::playback(w, a);
    let aq = AnimQuirks::from(&w.rules().quirks);
    let t = w.tick;
    let mut env = AnimEnv {
        w: &mut *w,
        pos: at,
        anim: Some(index),
        acc: F64::ZERO,
        factor: 1,
    };
    let player = Player::create(a.name.as_bytes(), play, t, drawn, s.creation, &mut env, &aq);
    let mode = rules.mode;
    // spec: S-0109 claim 17 and F5 (A₀ = 1.0; quirks.anim_damage_starts_at_one off: 0.0)
    let acc = if rules.quirks.anim_damage_starts_at_one {
        F64::from_i64(1, mode)
    } else {
        F64::ZERO
    };
    if w.object_cap_active() && live_cap_reached(w) {
        return Spawned {
            id: None,
            delay: drawn,
        };
    }
    let Some(id) = w.try_new_id() else {
        return Spawned {
            id: None,
            delay: drawn,
        };
    };
    // spec: S-0319 claim 11 and Edge cases (a bouncing animation whose placement point is exactly (0, 0, 0) is not placed: its creation draws are taken, but it never takes a turn, never moves, lands or ends by itself and is never drawn; design rule, no switch)
    // design: as for a debris piece at that point (`pieces::create`), its start event is still made at its creation when it has no loop delay (a deferred one never comes: it takes no turn) and its number is still its own; no record of it is kept, as nothing reads it again.
    if flight.is_some() && at == Some(Pos::new(0, 0, 0)) {
        return Spawned {
            id: Some(id),
            delay: drawn,
        };
    }
    // spec: S-0611 claim 9 (the rules for every infantry-making animation, whatever its creator, S-0611 Terms: infantry-making at some type of its follow-up chain)
    // spec: S-0611 claim 15 (an animation that moves, bouncing or attached to an owner, is one too; claim 9: no owner from its creator)
    let making = (at.is_some() && crate::mutation::makes_infantry(w, index))
        .then(crate::mutation::Making::default);
    w.anims.anims.insert(
        id,
        Anim {
            anim: Some(index),
            player,
            pos: at,
            owner: s.owner,
            acc,
            role: s.role,
            flight,
            looped: s.looped,
            making,
            warning: s.warning,
        },
    );
    // spec: S-0109 claim 29 and S-0203 claims 3 and 4 (appended; eligible for its first update later in the same pass)
    w.update.enter_new(id);
    Spawned {
        id: Some(id),
        delay: drawn,
    }
}

/// The registration index of animation type `name` (a byte-wise,
/// case-insensitive match, as the rules' lookup).
/// What an animation of type `from` (by registration index), marked when
/// `marked`, gives an animation of type `name` it makes: `None` when it
/// makes none, else the new one's mark ([`crate::loops::Loops::link`]).
pub(crate) fn link(w: &World, from: Option<u32>, marked: bool, name: &str) -> Option<bool> {
    let to = anim_index(w, name.as_bytes()).map(|i| i as usize);
    // spec: S-0319 r30 claim 15 (a looped animation makes nothing through a link on a loop of animation types)
    w.rules()
        .loops
        .anims
        .link(from.map(|i| i as usize), marked, to)
}

fn anim_index(w: &World, name: &[u8]) -> Option<u32> {
    w.rules().anim_index(name)
}

/// Removes animation `id` from play now (a removal from the update order,
/// S-0203 claim 10), when another rule ends it: a drain link's end, a new
/// source pick or a warp launch, the end of loading for a first-pass tile
/// animation.
pub fn remove(w: &mut World, id: ObjectId) {
    let removed = w.anims.anims.remove(&id);
    let present = removed.is_some();
    if let Some(m) = removed.and_then(|a| a.making) {
        // spec: S-0611 claim 15 (a removal by another rule makes no infantry; what it frees follows quirks.infantry_animation_stale_marks)
        crate::mutation::release(w, id, &m);
    }
    // spec: S-0109 claim 22 and S-0614 claim 25 (one that ended with its owner, not yet deleted: another rule's removal still takes it out of the update order at once; its end's effects were taken at the event)
    let ended = w.anims.ended.remove(&id).is_some();
    let current = match &mut w.anims.current {
        Some(c) if c.id == id => {
            c.gone = true;
            true
        }
        _ => false,
    };
    if present || ended || current {
        let skip = w.rules().quirks.update_order_removal_skip;
        w.update.leave(id, skip);
    }
}

/// Ties warning marker `marker` to `missile` of house `house` (S-0513
/// claim 11): the marker made just before the missile.
pub fn tie_warning(w: &mut World, marker: ObjectId, missile: ObjectId, house: Option<HouseId>) {
    let Some(a) = w.anims.anims.get_mut(&marker) else {
        return;
    };
    // spec: S-0513 claim 11 (r129, Q-3253: the tie is a link of lifetime only, not an attachment of S-0109 claim 22)
    a.warning = Some(WarningMarker { missile, house });
    w.anims.markers.insert(missile, marker);
}

/// Projectile `missile` has just left play: the warning marker tied to
/// it, if any, leaves play at once, inside that removal (S-0513 claim 11).
pub fn missile_left(w: &mut World, missile: ObjectId) {
    let Some(m) = w.anims.markers.remove(&missile) else {
        return;
    };
    // spec: S-0513 claim 11 (r129, Q-3253: the marker leaves play at once, inside the removal of its missile, and takes no turn after it; its leaving is a removal under S-0203 claim 10, so with the marker before its missile both removals count when the missile leaves in its own turn, and quirks.update_order_removal_skip governs both) and S-0203 claim 10 (S-0513's change for its list of causes)
    remove(w, m);
}

/// The animations of role `role` in play, in update-order number order,
/// the one taking its turn included (a drain link that its own damage ends
/// removes it, S-0608 claim 14), and those that ended with their owner and
/// wait for their deleting turn, which another rule's removal takes out at
/// once (S-0109 claim 22).
pub fn with_role(w: &World, role: Role) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = w
        .anims
        .anims
        .iter()
        .filter(|(_, a)| a.role == role)
        .map(|(&id, _)| id)
        .chain(
            w.anims
                .ended
                .iter()
                .filter(|&(_, &r)| r == role)
                .map(|(&id, _)| id),
        )
        .collect();
    if let Some(c) = w.anims.current
        && !c.gone
        && c.role == role
    {
        ids.push(c.id);
    }
    ids.sort_unstable();
    ids
}

/// Whether `id` is an ordinary animation that takes a turn: one playing,
/// or one that ended with its owner and waits for its deleting turn
/// (S-0109 claim 22).
pub fn takes_turn(w: &World, id: ObjectId) -> bool {
    w.anims.anims.contains_key(&id) || w.anims.ended.contains_key(&id)
}

/// Owner `owner` meets an event of S-0109 claim 22's *End with the owner*
/// list (destroyed at the killing hit, starts to sink or crash, goes off
/// the map other than at a superweapon warp's departure or is removed,
/// starts to cloak or becomes fully cloaked unless it is a building, a
/// vehicle thief's or a vehicle-like building's takeover): each animation
/// attached to it disappears at once and is deleted at its next turn,
/// which does nothing else.
pub fn owner_ended(w: &mut World, owner: ObjectId) {
    let ids: Vec<ObjectId> = w
        .anims
        .anims
        .iter()
        .filter(|(_, a)| a.owner.is_some_and(|(o, _)| o == owner))
        .map(|(&id, _)| id)
        .collect();
    for id in ids {
        let Some(a) = w.anims.anims.remove(&id) else {
            continue;
        };
        // spec: S-0109 claim 22 (it disappears inside the action that causes it: not drawn after it; deleted at its next update)
        w.anims.ended.insert(id, a.role);
        finish(w, id, &a);
    }
    if let Some(c) = w.anims.current.as_mut()
        && c.owner == Some(owner)
        && !c.gone
    {
        // spec: S-0109 claim 22 (the event in the animation's own turn: it ends when its playback returns)
        c.owner_ended = true;
    }
}

/// The effects of an attached animation's end with its owner, at the
/// event: what S-0611 claim 15 frees for an infantry-making one, and what
/// its end tells the rest of the game.
fn finish(w: &mut World, id: ObjectId, a: &Anim) {
    if let Some(m) = &a.making {
        // spec: S-0611 claim 15 (Removal by another rule: the end of an attachment at an event of S-0109 claim 22's End with the owner list makes no infantry; what it frees follows quirks.infantry_animation_stale_marks)
        crate::mutation::release(w, id, m);
    }
    ended(w, id, a);
}

/// The warhead of a delivery of S-0109 claim 17 by an animation of current
/// type `a`: the demolition warhead for the built-in invisibility-animation
/// type, the game-wide flame warhead for every other type; `None` when the
/// chosen one is not given (the amount is still taken, no damage is done).
pub fn damage_warhead(
    rules: &crate::rules::SimRules,
    a: &AnimRules,
) -> Option<crate::combat::data::WarheadId> {
    if a.invisibility {
        // spec: S-0109 claim 17 and Import mapping (C4Warhead for the built-in invisibility-animation type, chosen on each delivery by the current type's name)
        rules.combat.general.c4_warhead
    } else {
        // spec: S-0109 claim 17 and Import mapping (FlameDamage2 for every other type, and always when no type has exactly that name)
        rules.combat.general.flame_damage2
    }
}

/// Removes every first-pass tile animation (S-0010 claim 19: none that the
/// first recalculation pass started survives loading).
pub fn drop_first_pass_tiles(w: &mut World) {
    for id in with_role(w, Role::FirstPassTile) {
        // spec: S-0010 claim 19 (none that the first pass started survives loading)
        remove(w, id);
    }
}

/// A paratrooper `trooper` has landed (S-0522 claim 13): a parachute still
/// attached to it makes its current pass its last.
pub fn parachute_landed(w: &mut World, trooper: ObjectId) {
    for a in w.anims.anims.values_mut() {
        if a.role == Role::Parachute && a.owner.is_some_and(|(o, _)| o == trooper) {
            // spec: S-0522 claim 13 (still present on landing: its remaining passes become 0, making the current pass its last)
            a.player.last_pass();
        }
    }
}

/// The parachute attached to `trooper`, if one still plays.
pub fn parachute_of(w: &World, trooper: ObjectId) -> Option<ObjectId> {
    w.anims
        .anims
        .iter()
        .find(|(_, a)| a.role == Role::Parachute && a.owner.is_some_and(|(o, _)| o == trooper))
        .map(|(&id, _)| id)
}

/// The stage clock's surroundings for an ordinary animation: follow-up
/// types from the rules, draws from the scenario stream (S-0109 claim 28),
/// damage over time (claim 17) and the middle and start events of the
/// current type (claims 13 and 14).
struct AnimEnv<'a> {
    w: &'a mut World,
    pos: Option<Pos>,
    anim: Option<u32>,
    acc: F64,
    /// The factor *c* of F5.
    factor: i64,
}

impl AnimEnv<'_> {
    fn current(&self) -> Option<std::sync::Arc<crate::rules::SimRules>> {
        self.anim.map(|_| self.w.rules_arc())
    }

    /// The damage of one advance (claim 17, F5).
    fn damage(&mut self, a: &AnimRules) {
        // spec: S-0109 claim 17 (a type with δ > 0 that is not bouncing delivers on every advance)
        if a.bouncing || !a.damage.gt(F64::ZERO) {
            return;
        }
        let rules = self.w.rules_arc();
        let mode = rules.mode;
        let one = F64::from_i64(1, mode);
        // spec: S-0109 F5 (B = A + cδ, c = 1 unattached, 5 attached to a terrain object; binary64 toward zero)
        let add = if self.factor == 1 {
            a.damage
        } else {
            F64::from_i64(self.factor, mode).mul(a.damage, mode)
        };
        let b = self.acc.add(add, mode);
        if !b.ge(one) {
            // spec: S-0109 F5 (B < 1.0: nothing delivered, A = B)
            self.acc = b;
            return;
        }
        // spec: S-0109 F5 (n = trunc(B) delivered, A = B − n)
        let n = b.to_i32_common();
        self.acc = b.sub(F64::from_i64(i64::from(n), mode), mode);
        let Some(point) = self.pos else {
            self.w.note("S-0109 claim 17: an animation whose position is not carried (a resource glint) takes its damage from the accumulator but delivers none");
            return;
        };
        // spec: S-0109 claim 17 and Import mapping (one of two game-wide warheads by the current type's name; absent: the amount is taken, no damage)
        let warhead = damage_warhead(&rules, a);
        // spec: S-0109 claim 17 and S-0302 claim 1 (an area detonation with resource reduction allowed, no attacker and no attacking house)
        area::detonate(
            self.w,
            Detonation {
                point,
                damage: n,
                warhead,
                source: None,
                house: None,
                resources: true,
            },
        );
    }
}

impl Env for AnimEnv<'_> {
    fn follow_up(&mut self, name: &[u8]) -> Playback {
        self.anim = anim_index(self.w, name);
        let rules = self.w.rules_arc();
        match self.anim.and_then(|i| rules.animations.get(i as usize)) {
            Some(a) => crate::mutation::playback(self.w, a),
            // spec: S-0109 Edge cases (a name that names no type: absent-key defaults with no sprite)
            None => Playback::missing(),
        }
    }

    fn draw(&mut self, lo: i32, hi: i32) -> i32 {
        let half = self.w.rules().quirks.ranged_draw_half_span;
        // spec: S-0109 claim 28 (playback draws come from the scenario stream)
        self.w.rng.ranged(lo, hi, half)
    }

    fn speed(&self) -> u8 {
        self.w.game_speed
    }

    fn normalise(&self) -> bool {
        self.w.rules().quirks.speed_normalised_delays
    }

    fn advanced(&mut self, p: &Playback, k: i32) {
        let Some(rules) = self.current() else { return };
        let Some(a) = self.anim.and_then(|i| rules.animations.get(i as usize)) else {
            return;
        };
        // spec: S-0109 claim 17 and State and ordering (Q-1716: the damage due on the advance first, its whole detonation, draws and kills included, the ending advance and the advance before a follow-up switch too)
        self.damage(a);
        if self.left_play() {
            // spec: S-0109 State and ordering (an animation that leaves play in its own detonation: nothing more of its update, no middle event, pass end, follow-up switch or end; our engine's rule)
            return;
        }
        // spec: S-0109 claim 14 and State and ordering (then the middle event, on every advance after which a + k = μ, μ ≠ 0; not for a bouncing type; also on an ending advance, before the end or a follow-up switch)
        if !a.bouncing && a.mu.is_some_and(|m| m != 0 && p.start.wrapping_add(k) == m) {
            let at = self.pos.map(|q| (q.x, q.y, q.z));
            crate::load::middle_event(self.w, a, at);
        }
    }

    fn left_play(&self) -> bool {
        self.w.anims.current.is_some_and(|c| c.gone)
    }

    fn switched(&mut self, _name: &[u8]) {
        // spec: S-0109 claim 15 and F5 (the accumulator restarts at 0.0 after a follow-up switch)
        self.acc = F64::ZERO;
        let Some(rules) = self.current() else { return };
        if let Some(a) = self.anim.and_then(|i| rules.animations.get(i as usize)) {
            // spec: S-0109 claims 13, 15 and 28 (the new type's start event after its delay choice)
            let at = self.pos.map(|q| (q.x, q.y, q.z));
            crate::load::start_event(self.w, a, at, true);
        }
    }

    fn delay_ended(&mut self, _p: &Playback) {
        let Some(rules) = self.current() else { return };
        if let Some(a) = self.anim.and_then(|i| rules.animations.get(i as usize)) {
            // spec: S-0109 claims 11 and 13 (the start event on the update that brings a loop delay to 0)
            let at = self.pos.map(|q| (q.x, q.y, q.z));
            crate::load::start_event(self.w, a, at, true);
        }
    }
}

// spec: S-0109 claim 22 and S-0205 claim 1 (undo the wrapping displacement
// at attachment, including when a muzzle crossed the coordinate boundary)
fn attached_position(owner: Pos, offset: Pos) -> Pos {
    Pos::new(
        owner.x.wrapping_add(offset.x),
        owner.y.wrapping_add(offset.y),
        owner.z.wrapping_add(offset.z),
    )
}

/// An ordinary animation's turn (S-0109 claims 5, 11 and 13 to 22; the
/// state table).
pub fn turn(w: &mut World, id: ObjectId) {
    let skip = w.rules().quirks.update_order_removal_skip;
    if !w.anims.ended.is_empty() && w.anims.ended.remove(&id).is_some() {
        // spec: S-0109 claim 22 (ended with its owner: deleted at its next update, which does nothing else: no advance, damage, event, loop-delay count, follow-up switch or infantry); S-0203 claim 10 (a removal from the update order)
        w.update.leave(id, skip);
        return;
    }
    // Fast path: advance ordinary non-bouncing, non-infantry-making animations
    // in-place without removing and re-inserting into `w.anims.anims` when no
    // `World`-mutating event (damage, middle event, trailer, follow-up, end, or
    // RNG draw) is due on this tick.
    if let Some(a) = w.anims.anims.get_mut(&id)
        && a.flight.is_none()
        && a.making.is_none()
    {
        let owner_pos = match a.owner {
            None => Some(None),
            Some((owner, d)) => w
                .objects
                .get(&owner)
                .map(|o| Some(attached_position(o.pos, d))),
        };
        if let Some(new_pos) = owner_pos
            && let Some(r) = w.rules.as_deref()
        {
            let t = w.tick;
            let current = a.anim.and_then(|i| r.animations.get(i as usize));
            let has_trailer = (new_pos.or(a.pos)).is_some()
                && current.is_some_and(|c| crate::bounce::trailer_due(c, t).is_some());
            if !has_trailer {
                let aq = AnimQuirks::from(&r.quirks);
                let has_damage = current.is_some_and(|c| !c.bouncing && c.damage.gt(F64::ZERO));
                let mu = current.and_then(|c| (!c.bouncing).then_some(c.mu).flatten());
                if let Some(p) = new_pos {
                    a.pos = Some(p);
                }
                if a.player.try_tick_pure(t, &aq, has_damage, mu) {
                    return;
                }
            }
        }
    }
    let Some(a) = w.anims.anims.remove(&id) else {
        return;
    };
    w.anims.in_turn += 1;
    turn_body(w, id, a, skip);
    w.anims.in_turn -= 1;
}

fn turn_body(w: &mut World, id: ObjectId, mut a: Anim, skip: bool) {
    // spec: S-0611 claim 15 (a bouncing animation's point is its position in play from its last motion step, attached to an owner or not)
    let flown = a.pos;
    let mut factor = 1;
    if let Some((owner, d)) = a.owner {
        let Some(o) = w.obj(owner) else {
            if let Some(m) = &a.making {
                // spec: S-0611 claim 15 and S-0109 claim 22 (the owner's removal makes no infantry; what it frees follows quirks.infantry_animation_stale_marks)
                crate::mutation::release(w, id, m);
            }
            // spec: S-0109 claim 22 (an owner removed from the game: deleted at its next update, which does nothing else)
            ended(w, id, &a);
            w.update.leave(id, skip);
            return;
        };
        // spec: S-0109 claim 22 (its position is the owner's plus its displacement at attachment, height included)
        // spec: S-0109 Open questions (an owner its own detonation removes: the update goes on at the owner's last position; our engine's design)
        a.pos = Some(attached_position(o.pos, d));
        if o.kind == Kind::Terrain {
            // spec: S-0109 claim 17 and F5 (c = 5 when attached to a terrain object)
            factor = TERRAIN_FACTOR;
        }
    }
    let rules = w.rules_arc();
    let missing;
    // spec: S-0319 claim 11 (claims 4 and 7 to 10 read the type the animation has now; a follow-up name no type is registered under has absent-key defaults)
    let current = match a.anim.and_then(|i| rules.animations.get(i as usize)) {
        Some(t) => t,
        None => {
            missing = AnimRules::default();
            &missing
        }
    };
    let bouncing = a.flight.is_some();
    let follows = a.owner.is_some() && !bouncing;
    if let Some(m) = a.making.as_mut()
        && current.make_infantry != -1
        && let Some(p) = if bouncing { flown } else { a.pos }
    {
        // spec: S-0611 claims 8 and 15 (in each of its updates, while its current type makes infantry, the standing position of its point is marked taken; a bouncing animation's before that update's motion step)
        crate::mutation::update(w, id, m, p, follows);
    }
    if let (Some(f), Some(p)) = (a.flight.as_mut(), a.pos.as_mut()) {
        // spec: S-0319 claim 4 and State and ordering (the motion step first, in every turn, the first update and a loop delay's included)
        if let Some(landing) = crate::bounce::step(w, f, p, current) {
            let at = *p;
            // spec: S-0319 claims 7 and 8 (the landing's effects at the landing point, then the end in the same turn: no stage advance, trailer or follow-up switch)
            crate::bounce::land(w, current, at, landing, (a.anim, a.looped));
            if let Some(m) = &a.making {
                // spec: S-0611 claim 15 (a landing is not an end attempt: no creation, no infantry; what it frees follows quirks.infantry_animation_stale_marks)
                crate::mutation::release(w, id, m);
            }
            ended(w, id, &a);
            // spec: S-0319 State and ordering and S-0203 claim 10 (it leaves play: a removal from the update order)
            w.update.leave(id, skip);
            return;
        }
    }
    if let Some(p) = a.pos
        && let Some(name) = crate::bounce::trailer_due(current, w.tick)
        // spec: S-0319 r30 claim 15 (a looped animation makes no trailer through a link on a loop of animation types, so the pass ends)
        && let Some(looped) = link(w, a.anim, a.looped, &name)
    {
        // spec: S-0319 claim 12 (every animation whose type names a trailer, after its motion step and before its stage update, at its position in play, with S-0109 claim 29's trailer settings)
        crate::combat::effects::trailer_marked(w, &name, p, looped);
    }
    w.anims.current = Some(Current {
        id,
        role: a.role,
        owner: a.owner.map(|(o, _)| o),
        gone: false,
        owner_ended: false,
    });
    let aq = AnimQuirks::from(&w.rules().quirks);
    let t = w.tick;
    let mut env = AnimEnv {
        w: &mut *w,
        pos: a.pos,
        anim: a.anim,
        acc: a.acc,
        factor,
    };
    let playing = a.player.update(t, &mut env, &aq);
    a.anim = env.anim;
    a.acc = env.acc;
    let cur = w.anims.current.take();
    let gone = cur.is_some_and(|c| c.gone);
    let owner_ended = cur.is_some_and(|c| c.owner_ended);
    if owner_ended && !gone && playing {
        // spec: S-0109 claim 22 (its owner's event came inside its own turn: it is not drawn from then on and is deleted at its next update)
        // spec: S-0109 Open questions (an own detonation that removes or destroys the owner: our engine ends the attachment there as at any other event of the list)
        w.anims.ended.insert(id, a.role);
        finish(w, id, &a);
        return;
    }
    if gone {
        // Removed by another rule during its own turn (a drain link ended by its damage, say): its
        // playback stopped there (S-0109 State and ordering).
        if let Some(m) = &a.making {
            // spec: S-0611 claim 15 (a removal by another rule makes no infantry; what it frees follows quirks.infantry_animation_stale_marks)
            crate::mutation::release(w, id, m);
        }
        ended(w, id, &a);
        return;
    }
    if playing {
        w.anims.anims.insert(id, a);
        return;
    }
    if let Some(mut m) = a.making {
        // spec: S-0611 claims 8 and 15 (each end attempt frees before its placement; a bouncing animation's at its point after this update's motion step)
        let pos = a.pos.unwrap_or_default();
        crate::mutation::free_for_attempt(w, id, &mut m, pos);
        let made = crate::mutation::try_make(w, a.anim, pos, &mut m.owner, &mut |_, _| {});
        a.making = Some(m);
        if matches!(made, crate::mutation::Attempt::Refused) {
            // spec: S-0611 claim 11 (the placement refused: the animation stays, steps back one frame and tries again when that frame is next due)
            a.player.step_back();
            w.anims.anims.insert(id, a);
            return;
        }
    }
    ended(w, id, &a);
    // spec: S-0109 claim 16 (the last pass ends with no follow-up type: removed in that update); S-0203 claim 10 (a removal from the update order)
    w.update.leave(id, skip);
}

/// What an animation's end tells the rest of the game.
fn ended(w: &mut World, _id: ObjectId, a: &Anim) {
    if a.role == Role::Parachute
        && let Some((owner, _)) = a.owner
        && let Some(o) = w.obj_mut(owner)
    {
        // spec: S-0522 claim 13 (a parachute whose playback ends before landing is no longer attached: the no-parachute recurrence of S-0511 F3 from then on)
        o.fall.chute = false;
    }
}

/// The drawn state of animation `id`: its type name, image frame and
/// position (presentation).
pub fn shown(w: &World, id: ObjectId) -> Option<(&[u8], i32, Option<Pos>)> {
    let a = w.anims.anims.get(&id)?;
    Some((&a.player.name, a.player.frame(), a.pos))
}
