//! Invulnerability and the force shield (S-0513 claims 22 to 32).
//!
//! Protection itself is the [`super::Protection`] timer on each object;
//! its consumers read [`super::protected`] and [`super::protection_kind`]:
//! the hit table (`combat::damage`, S-0302 claim 8), the nullified small
//! detonation (`combat::area`, S-0303 claim 15), the firing answers
//! (`combat::check`, claims 27 and 28), crushing and the mission-target
//! occupancy row (`occupancy`, S-0210 claim 2, S-0209 row WP3), and the
//! warp (claims 34, 37 and 38). The refusals of other specs read the same
//! test there: mind control (S-0601, `crate::mind::can_take` and
//! `crate::mind::dominate`, which the psychic domination's sweep uses,
//! S-0612), locomotor seizing (S-0607, `crate::lift::seize_hit`), and
//! those not built yet (erasure S-0514, flinging, charge planting S-0519).

use glasnost_map::CellXY;
use glasnost_num::geom::root_floor;

use super::{ProtectKind, Protection, SwEvent, Tint};
use crate::rules::Kind;
use crate::world::{HouseId, ObjectId, Pos, World};

/// The invoke animations' lift above the cell point (Constants).
// spec: S-0513 Constants (invoke animation lift 5 leptons; claims 22, 31, 33 and 34)
pub const INVOKE_LIFT: i32 = 5;

/// The length of the envelope's Initial rise (claim 29).
// spec: S-0513 claim 29 (Initial rise: 6 ticks, starting at q)
pub const TINT_RISE: i32 = 6;

/// The length of the envelope's Bright hold (claim 29).
// spec: S-0513 claim 29 (Bright hold: 4 ticks)
pub const TINT_HOLD: i32 = 4;

/// The base length of the envelope's Initial dimming, before its draw is
/// added (claim 29).
// spec: S-0513 claim 29 (Initial dimming: 20 + R(−5, 5) ticks)
pub const TINT_DIMMING: i32 = 20;

/// The length of the envelope's Pulse rise (claim 29).
// spec: S-0513 claim 29 (Pulse rise: 8 ticks)
pub const TINT_PULSE_RISE: i32 = 8;

/// The length of the envelope's Pulse fall (claim 29).
// spec: S-0513 claim 29 (Pulse fall: 16 ticks)
pub const TINT_PULSE_FALL: i32 = 16;

/// Pulse fall leads to Low hold when the remaining protection is below
/// this many ticks (claim 29).
// spec: S-0513 claim 29 (Low hold if P < 54 ticks, otherwise Pulse rise)
pub const TINT_LOW_ENTRY: i32 = 54;

/// Low hold ends at a turn that finds the remaining protection below this
/// many ticks (claim 29).
// spec: S-0513 claim 29 (Low hold until a turn finds P < 31 ticks)
pub const TINT_LOW_EXIT: i32 = 31;

/// The length of the envelope's Final rise (claim 29).
// spec: S-0513 claim 29 (Final rise: 6 ticks)
pub const TINT_FINAL_RISE: i32 = 6;

/// The length of the envelope's Final bright hold (claim 29).
// spec: S-0513 claim 29 (Final bright hold: 4 ticks)
pub const TINT_FINAL_HOLD: i32 = 4;

/// The length of the envelope's Return to ordinary (claim 29).
// spec: S-0513 claim 29 (Return to ordinary: 20 ticks)
pub const TINT_RETURN: i32 = 20;

/// The tint draw's range (Constants).
// spec: S-0513 Constants (tint draw range −5 … 5 ticks)
const TINT_DRAW: (i32, i32) = (-5, 5);

/// Places an invoke animation at a cell's centre, `INVOKE_LIFT` above its
/// surface (with the bridge lift when `lift`), if the type is named.
pub fn invoke_anim(w: &mut World, name: Option<String>, cell: CellXY, lift: bool) {
    let Some(name) = name else {
        // spec: S-0513 Edge cases (a missing invoke animation type: no animation; the importer warns)
        return;
    };
    let mut p = super::cell_point(w, cell, lift);
    p.z += INVOKE_LIFT;
    // spec: S-0202 claim 10 (an animation's creation draws)
    crate::combat::effects::anim(w, &name, p);
}

/// Starts protection of `kind` for `duration` ticks on an object (claim 25).
pub fn start(w: &mut World, id: ObjectId, kind: ProtectKind, duration: i32) {
    let t = w.tick;
    let Some(o) = w.obj(id) else { return };
    let okind = o.kind;
    let replaces = w.rules().quirks.protection_restart_replaces;
    let old = o.sw.protection;
    let in_force = super::protection_kind(w, id).is_some();
    let new = Protection {
        start: t,
        duration,
        kind,
        // spec: S-0513 claim 29 (reapplication restarts the envelope, even with another kind)
        tint: Tint::BeforeFirstTurn,
    };
    let keep_old = !replaces
        && in_force
        && old.is_some_and(|p| {
            // spec: S-0513 claim 25 (quirk off: the longer remaining time is kept, with the kind of the effect that gave it)
            // in force: start ≤ t and t − start < duration, so neither step overflows
            p.duration - (t - p.start) >= duration
        });
    if !keep_old && let Some(ob) = w.obj_mut(id) {
        // spec: S-0513 claim 25 (quirks.protection_restart_replaces: the new timer and kind replace the old ones)
        ob.sw.protection = Some(new);
    }
    match okind {
        Kind::Vehicle | Kind::Aircraft => {
            // spec: S-0513 claim 25 (a vehicle or aircraft: releases a parasite inside it with 50 ticks of suppression set just before the exit, and ends a paralysis; S-0614 claim 12)
            crate::parasite::host_curtain_started(w, id);
        }
        Kind::Building => {
            if let Some(ob) = w.obj_mut(id)
                && ob.combat.delay_kill_until.is_some()
            {
                // spec: S-0513 claim 25 (a building: cancels a pending delayed-kill countdown, S-0302 claim 16; no charge planter is ever recorded in our engine)
                ob.combat.delay_kill_until = None;
                // The countdown's kill mark goes with it: the building, still at
                // its health, is alive again for every later rule.
                ob.combat.killed = false;
            }
        }
        _ => {}
    }
}

/// The curtain (claims 22 to 25). `h` is the launching house (none for the
/// waypoint trigger action); `waypoint` selects the trigger action's rules
/// (ground layer only, no leaving-stage skip).
pub fn curtain(w: &mut World, h: Option<HouseId>, cell: CellXY, waypoint: bool) {
    let anim = w.rules().superweapons.curtain_anim.clone();
    // spec: S-0513 claim 22 (the curtain invoke animation at the target cell's centre, 5 leptons above its surface plus the bridge lift; the waypoint action: the terrain surface plus 5 leptons, no bridge lift)
    invoke_anim(w, anim, cell, !waypoint);
    let duration = w.rules().superweapons.curtain_duration;
    let organic_defended = w.rules().quirks.curtain_organic_vehicle_defended;
    for (_, c) in super::block(w, cell) {
        let layers = if waypoint {
            // spec: S-0513 claim 22 (the waypoint action: the ground layer, whatever the bridge)
            vec![crate::world::Layer::Ground]
        } else {
            super::swept_layers(w, c)
        };
        for l in layers {
            super::walk_list(w, c, l, &mut |w, id| {
                let Some(o) = w.obj(id) else { return };
                let kind = o.kind;
                if kind.is_mobile() && !waypoint && super::warp_pending_or_leaving(w, id) {
                    // spec: S-0513 claim 22 (a unit in the leaving stage of a warp, or with that warp pending, is skipped)
                    return;
                }
                match kind {
                    Kind::Infantry => {
                        // spec: S-0513 claim 23 (infantry: whole strength, demolition warhead, ignoring defences, the launching house; never protected)
                        super::demolish(w, id, true, h);
                    }
                    Kind::Vehicle | Kind::Aircraft => {
                        let organic =
                            crate::combat::veterancy::type_combat(w, id).is_some_and(|t| t.organic);
                        if organic && organic_defended {
                            // spec: S-0513 claim 24 (an organic vehicle or aircraft: a hit that does not ignore defences, no attacking house; quirks.curtain_organic_vehicle_defended)
                            super::demolish(w, id, false, None);
                        } else if organic {
                            // spec: S-0513 claim 24 (quirk off: ignoring defences, crediting the launching house)
                            super::demolish(w, id, true, h);
                        } else {
                            // spec: S-0513 claim 25 (every other reached vehicle and aircraft: curtain kind for the curtain duration)
                            start(w, id, ProtectKind::Curtain, duration);
                        }
                    }
                    Kind::Building => {
                        // spec: S-0513 claim 25 (a reached building: curtain kind for the curtain duration; once per listing, claim 4)
                        start(w, id, ProtectKind::Curtain, duration);
                    }
                    // spec: S-0513 claim 22 (a non-mobile object other than a building is unaffected)
                    _ => {}
                }
            });
        }
    }
}

/// The force shield (claims 30 to 32).
pub fn force_shield(w: &mut World, h: HouseId, i: u32, cell: CellXY) {
    let (blackout, anim, radius, duration, fade) = {
        let s = &w.rules().superweapons;
        (
            s.shield_blackout,
            s.shield_anim.clone(),
            s.shield_radius,
            s.shield_duration,
            s.shield_fade,
        )
    };
    // spec: S-0513 claim 30 (a timed blackout of the launching house first, S-0405 claim 6)
    crate::econ::power::start_blackout(w, h, blackout);
    // spec: S-0513 claim 31 (the force-shield invoke animation at the target cell's centre; Constants: 5 leptons lift)
    invoke_anim(w, anim, cell, true);
    // spec: S-0513 claim 32 (the type's start sound at the target when it has one)
    if w.rules().superweapons.types[i as usize]
        .start_sound
        .is_some()
    {
        let p = super::cell_point(w, cell, false);
        super::event(w, SwEvent::ShieldStart, Some(h), Some(i), Some(p));
    }
    let centre = Pos::centre(cell, 0);
    // spec: S-0513 F3 (the target cell centre (256x + 128, 256y + 128) at the terrain surface height, no bridge lift)
    let z = w.surface_at(centre.x, centre.y);
    let table = w.rules().quirks.table_root_distance;
    let mode = w.rules().mode;
    let ids: Vec<ObjectId> = w.objects.keys().copied().collect();
    for id in ids {
        let Some(o) = w.obj(id) else { continue };
        if o.kind != Kind::Building {
            // spec: S-0513 claim 31 (infantry, vehicles and aircraft are not protected)
            continue;
        }
        // spec: S-0513 claim 31 (the building's owner counts the launching house as allied, itself included)
        if !w.allied(o.owner, Some(h)) {
            continue;
        }
        // spec: S-0513 claim 31 (the reference point, S-0204 claim 4)
        let p = w.reference_point(id);
        let (dx, dy, dz) = (
            i64::from(p.x) - i64::from(centre.x),
            i64::from(p.y) - i64::from(centre.y),
            i64::from(p.z) - i64::from(z),
        );
        let n = (dx * dx + dy * dy + dz * dz) as u64;
        // spec: S-0513 F3 (the table square root truncated, strictly below 256 × R)
        let d = root_floor(n, table, mode) as i64;
        let limit = 256 * i64::from(radius); // spec: S-0513 F3 (256 leptons per cell of the radius R)
        if d < limit {
            // spec: S-0513 claim 31 (force-shield kind for the force-shield duration, with claim 25's effects)
            start(w, id, ProtectKind::ForceShield, duration);
        }
    }
    let lead = if w.object_cap_active() {
        i64::from(duration) - i64::from(fade)
    } else {
        i64::from(duration.wrapping_sub(fade))
    };
    let p = super::cell_point(w, cell, false);
    let hs = super::house_mut(w, h);
    hs.fade = if lead < 0 {
        // spec: S-0513 claim 32 (never when D − P is negative; a second launch replaces the pending sound)
        None
    } else {
        // spec: S-0513 claim 32 (the house update D − P house updates after the launch, the next one when D − P = 0)
        let wait = i32::try_from(lead).unwrap_or(i32::MAX).max(1);
        Some((wait, p, i))
    };
}

/// The fading sound's countdown in the house update (claim 32).
pub fn fade_update(w: &mut World, h: HouseId) {
    let Some(hs) = w.sw.houses.get_mut(usize::from(h.0)) else {
        return;
    };
    let Some((left, p, i)) = hs.fade else { return };
    if left > 1 {
        hs.fade = Some((left - 1, p, i));
        return;
    }
    hs.fade = None;
    if w.rules().superweapons.types[i as usize]
        .special_sound
        .is_some()
    {
        // spec: S-0513 claim 32 (the type's special sound at the target; presentation)
        super::event(w, SwEvent::ShieldFade, Some(h), Some(i), Some(p));
    }
}

/// The protection envelope's phases, in the object's own turn (claim 29).
pub fn tint_turn(w: &mut World, id: ObjectId) {
    let t = w.tick;
    let Some(p) = w.obj(id).and_then(|o| o.sw.protection) else {
        return;
    };
    if !super::protected(w, id) {
        // spec: S-0513 claim 29 (expiry before Initial dimming prevents the draw; no turns while unprotected advance the envelope)
        return;
    }
    // spec: S-0513 claim 29 (P, the remaining protection in integer ticks; protected: start ≤ t and t − start < duration, so neither step overflows)
    let remaining = p.duration - (t - p.start);
    // spec: S-0513 claim 29 (at most one phase transition per turn, when t − s ≥ L; the next phase is entered in that turn's tick)
    let next = match p.tint {
        // spec: S-0513 claim 29 (Initial rise starts at q, the first turn while this application protects the object)
        Tint::BeforeFirstTurn => Tint::Rise(t),
        Tint::Rise(s) if t - s >= TINT_RISE => Tint::BrightHold(t),
        Tint::BrightHold(s) if t - s >= TINT_HOLD => {
            let half = w.rules().quirks.ranged_draw_half_span;
            // spec: S-0513 claim 29 (exactly one ranged draw R(−5, 5) from the scenario stream on entering Initial dimming; it gives the phase its length 20 + the draw)
            let d = w.rng.ranged(TINT_DRAW.0, TINT_DRAW.1, half);
            Tint::Dimming {
                since: t,
                length: TINT_DIMMING + d,
            }
        }
        Tint::Dimming { since, length } if t - since >= length => Tint::PulseRise(t),
        Tint::PulseRise(s) if t - s >= TINT_PULSE_RISE => Tint::PulseFall(t),
        // spec: S-0513 claim 29 (the remaining-time test happens only at the transition)
        Tint::PulseFall(s) if t - s >= TINT_PULSE_FALL && remaining < TINT_LOW_ENTRY => {
            Tint::LowHold(t)
        }
        Tint::PulseFall(s) if t - s >= TINT_PULSE_FALL => Tint::PulseRise(t),
        // spec: S-0513 claim 29 (Low hold occupies at least its entry turn; a later turn that finds P < 31 starts Final rise)
        Tint::LowHold(s) if t > s && remaining < TINT_LOW_EXIT => Tint::FinalRise(t),
        Tint::FinalRise(s) if t - s >= TINT_FINAL_RISE => Tint::FinalHold(t),
        Tint::FinalHold(s) if t - s >= TINT_FINAL_HOLD => Tint::Return(t),
        Tint::Return(s) if t - s >= TINT_RETURN => Tint::Ordinary,
        _ => return,
    };
    if let Some(p) = w.obj_mut(id).and_then(|o| o.sw.protection.as_mut()) {
        p.tint = next;
    }
}

/// The protection an object's drawing shows in tick `t` (claim 29, F7):
/// its kind and the envelope's phase factor *m* ([`factor`]), while it is
/// protected in `t`; `None` otherwise, which removes the whole appearance.
pub fn appearance(p: &Protection, t: i32) -> Option<(ProtectKind, Option<i32>)> {
    // spec: S-0513 F7 (protected exactly when t ≥ t₀, t − t₀ < D and D > 0); claim 29 (expiry immediately removes the appearance)
    if !(t >= p.start && t - p.start < p.duration && p.duration > 0) {
        return None;
    }
    Some((p.kind, factor(p.tint, t)))
}

/// The envelope's dimensionless phase factor *m* in tick `t` (claim 29's
/// phase table); `None` before the first protected turn and in Ordinary,
/// where F9 leaves the brightness unchanged.
pub fn factor(tint: Tint, t: i32) -> Option<i32> {
    // spec: S-0513 claim 29 (a phase of length L entered in tick s has r = max(0, L − (t − s)) in tick t)
    let r = |s: i32, l: i32| (l - (t - s)).max(0);
    // spec: S-0513 claim 29 (the phase table; integer arithmetic, divisions truncated toward zero)
    let m = match tint {
        // spec: S-0513 claim 29 (before the first protected turn: 256); F9 (brightness unchanged, not newly capped)
        Tint::BeforeFirstTurn => return None,
        // spec: S-0513 claim 29 (Initial rise: trunc((12 − r) × 256 / 6))
        Tint::Rise(s) => (12 - r(s, TINT_RISE)) * 256 / 6,
        // spec: S-0513 claim 29 (Bright hold: 512)
        Tint::BrightHold(_) => 512,
        // spec: S-0513 claim 29 (Initial dimming: trunc((461 × r + 1020) / 20))
        Tint::Dimming { since, length } => (461 * r(since, length) + 1020) / 20,
        // spec: S-0513 claim 29 (Pulse rise: trunc((1024 − 77 × r) / 8))
        Tint::PulseRise(s) => (1024 - 77 * r(s, TINT_PULSE_RISE)) / 8,
        // spec: S-0513 claim 29 (Pulse fall: trunc((77 × r + 816) / 16))
        Tint::PulseFall(s) => (77 * r(s, TINT_PULSE_FALL) + 816) / 16,
        // spec: S-0513 claim 29 (Low hold: 51)
        Tint::LowHold(_) => 51,
        // spec: S-0513 claim 29 (Final rise: trunc((3072 − 461 × r) / 6))
        Tint::FinalRise(s) => (3072 - 461 * r(s, TINT_FINAL_RISE)) / 6,
        // spec: S-0513 claim 29 (Final bright hold: 512)
        Tint::FinalHold(_) => 512,
        // spec: S-0513 claim 29 (Return to ordinary: trunc((r + 20) × 256 / 20))
        Tint::Return(s) => (r(s, TINT_RETURN) + 20) * 256 / 20,
        // spec: S-0513 claim 29 (Ordinary: 256); F9 (brightness unchanged, not newly capped)
        Tint::Ordinary => return None,
    };
    Some(m)
}

/// The protection-adjusted brightness *b*′ of ordinary brightness `b` ‰
/// under phase factor `m` (F9); no factor (before the first protected
/// turn, in Ordinary, without protection) leaves `b` unchanged.
pub fn brightness(b: i32, m: Option<i32>) -> i32 {
    let Some(m) = m else {
        // spec: S-0513 F9 (before the first protected turn, after Ordinary begins and without protection, brightness is unchanged, not newly capped)
        return b;
    };
    // spec: S-0513 F9 (b′ = min(2000, ⌊b × m / 256⌋) ‰, integer multiplication, division truncated toward zero)
    let v = i64::from(b) * i64::from(m) / 256;
    v.min(2000) as i32 // spec: S-0513 F9 (the 2000 ‰ cap)
}
