//! Multi-step construction animations for the player-buildable buildings of
//! the free pack.
//!
//! Each building is constructed through the same geometry functions as its
//! finished model using [`Build`]: when complete (`progress == None`), every
//! primitive is emitted unchanged so finished sprites stay bit-for-bit
//! identical; when staged (`progress == Some(t)`), sub-assemblies appear in
//! logical architectural order with tailored physical motions, faction-specific
//! temporary scaffolding, and an end-of-build power-up sequence.

use std::ops::Range;

use crate::buildings::{HAZARD, Role, Style, build_role, limb, paint_stencil, ring};
use crate::solid::{Mat, Model, V, glow, mat, soft};

/// Number of body frames (and matching shadow frames) in every `{ID}MK.SHP`.
/// Kept at 20 so `buildup_frames = 40` preserves simulation build/sell timing.
pub const FRAMES: usize = 20;

/// How a construction step enters or moves into its resting position as its
/// local progress `u` runs from `0.0` to `1.0`.
#[derive(Clone, Copy, Debug)]
pub enum Motion {
    /// Builds upward from the part group's own base `z_min` (keeping
    /// world-space brick/panel courses anchored instead of sliding up).
    Rise,
    /// Expands radially outward from the part group's base centre.
    Expand,
    /// Uniformly scales in from the part group's base centre.
    Pop,
    /// Lowers vertically into place from `dz` above, scaling in cleanly first.
    Drop(f32),
    /// Slides into place from `offset` (at `u = 0`) to `V(0, 0, 0)` (at `u = 1`).
    Slide(V),
    /// Hinges / unfolds from `from_angle` (radians) around `(pivot, axis)` to `0`.
    Swing {
        /// Point on the hinge axis.
        pivot: V,
        /// Direction of the hinge axis.
        axis: V,
        /// Angle in radians away from resting pose at `u = 0`.
        from_angle: f32,
    },
    /// Reveals primitives within the group sequentially (ideal for rings,
    /// pipes, truss girders, crystal clusters, and rows of stores).
    Trace,
    /// Extrudes horizontally along `+X` from the group's minimum `x`.
    GrowX,
    /// Extrudes horizontally along `+Y` from the group's minimum `y`.
    GrowY,
    /// Places primitives as-is (for custom parametric steps using [`Build::phase`]).
    Snap,
}

/// Smooth cubic ease-out for crisp mechanical seating.
#[inline]
pub fn ease_out(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

/// Smooth Hermite S-curve for gentler sweeps and unfolds.
#[inline]
pub fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// A staged model builder.
///
/// When created with [`Build::complete`], every [`Build::step`], [`Build::seq`],
/// and [`Build::sub`] runs directly against the underlying [`Model`] with zero
/// transformation. When created with [`Build::staged`], each step activates
/// only within its `[t0, t1]` window and animates via its [`Motion`].
pub struct Build<'a> {
    /// Underlying model receiving primitives.
    pub m: &'a mut Model,
    progress: Option<f32>,
}

impl<'a> Build<'a> {
    /// Constructs the finished model with no staging or transforms.
    pub fn complete(m: &'a mut Model) -> Self {
        Self { m, progress: None }
    }

    /// Constructs a single buildup frame at normalized progress `t` in `(0, 1]`.
    pub fn staged(m: &'a mut Model, t: f32) -> Self {
        Self {
            m,
            progress: Some(t.clamp(0.0, 1.0)),
        }
    }

    /// Whether this builder is generating an intermediate buildup frame.
    pub fn is_staged(&self) -> bool {
        self.progress.is_some()
    }

    /// Current progress (`1.0` when complete).
    pub fn progress(&self) -> f32 {
        self.progress.unwrap_or(1.0)
    }

    /// Local eased progress within `[t0, t1]`, or `None` if this window has
    /// not started yet. Always `Some(1.0)` when complete or when `t >= t1`.
    pub fn phase(&self, t0: f32, t1: f32) -> Option<f32> {
        let Some(t) = self.progress else {
            return Some(1.0);
        };
        if t <= t0 {
            return None;
        }
        if t >= t1 || t1 <= t0 {
            return Some(1.0);
        }
        Some(ease_out((t - t0) / (t1 - t0)))
    }

    /// Adds a construction step active over `[t0, t1]` with the given [`Motion`].
    pub fn step(&mut self, t0: f32, t1: f32, motion: Motion, f: impl FnOnce(&mut Model)) {
        self.step_inner(t0, t1, None, motion, f);
    }

    /// Like [`Build::step`], but uses an explicit `origin` anchor for
    /// `Rise`, `Expand`, and `Pop`.
    pub fn step_at(
        &mut self,
        t0: f32,
        t1: f32,
        origin: V,
        motion: Motion,
        f: impl FnOnce(&mut Model),
    ) {
        self.step_inner(t0, t1, Some(origin), motion, f);
    }

    fn step_inner(
        &mut self,
        t0: f32,
        t1: f32,
        origin: Option<V>,
        motion: Motion,
        f: impl FnOnce(&mut Model),
    ) {
        let Some(t) = self.progress else {
            f(self.m);
            return;
        };
        if t <= t0 {
            return;
        }
        if t >= t1 || t1 <= t0 {
            f(self.m);
            return;
        }
        let raw = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
        let u = ease_out(raw);
        let start = self.m.len();
        f(self.m);
        let end = self.m.len();
        if end > start {
            apply_motion(self.m, start..end, origin, motion, u, raw);
        }
    }

    /// Runs `count` repeated items sequentially across `[t0, t1]` with smooth
    /// overlap between consecutive items.
    pub fn seq(
        &mut self,
        t0: f32,
        t1: f32,
        count: usize,
        motion: Motion,
        mut f: impl FnMut(&mut Model, usize),
    ) {
        if self.progress.is_none() || count <= 1 {
            if count == 1 {
                self.step(t0, t1, motion, |m| f(m, 0));
            } else {
                for i in 0..count {
                    f(self.m, i);
                }
            }
            return;
        }
        let span = (t1 - t0).max(1e-4);
        // Overlap adjacent items by ~45% so assembly feels fluid rather than choppy.
        let step_stride = 0.55;
        let width = span / (1.0 + step_stride * (count - 1) as f32);
        let stride = width * step_stride;
        for i in 0..count {
            let a = t0 + stride * i as f32;
            let b = (a + width).min(t1);
            self.step(a, b, motion, |m| f(m, i));
        }
    }

    /// Maps a nested sub-assembly (authored on its own local `[0.0, 1.0]`
    /// timeline) into `[t0, t1]` of the parent build.
    pub fn sub(&mut self, t0: f32, t1: f32, f: impl FnOnce(&mut Build<'_>)) {
        let Some(t) = self.progress else {
            f(self);
            return;
        };
        if t <= t0 {
            return;
        }
        if t >= t1 || t1 <= t0 {
            let mut done = Build::complete(self.m);
            f(&mut done);
            return;
        }
        let local_t = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
        let mut child = Build::staged(self.m, local_t);
        f(&mut child);
    }
}

fn apply_motion(
    m: &mut Model,
    range: Range<usize>,
    explicit_origin: Option<V>,
    motion: Motion,
    u: f32,
    raw: f32,
) {
    let Some((lo, hi)) = m.parts_bounds(range.clone()) else {
        return;
    };
    let mid_xy = V(0.5 * (lo.0 + hi.0), 0.5 * (lo.1 + hi.1), lo.2.max(0.0));
    let origin = explicit_origin.unwrap_or(mid_xy);
    match motion {
        Motion::Rise => {
            let z_anchor = explicit_origin.map_or(lo.2.max(0.0), |o| o.2);
            let anchor = V(origin.0, origin.1, z_anchor);
            let sz = 0.04 + 0.96 * u;
            m.scale_parts_about(range, anchor, V(1.0, 1.0, sz));
        }
        Motion::Expand => {
            let sxy = 0.08 + 0.92 * u;
            let sz = 0.30 + 0.70 * u;
            m.scale_parts_about(range, origin, V(sxy, sxy, sz));
        }
        Motion::Pop => {
            let s = 0.06 + 0.94 * u;
            m.scale_parts_about(range, origin, V(s, s, s));
        }
        Motion::Drop(dz) => {
            // Scale cleanly into view during the first 28% while descending into seat.
            let appear = (raw / 0.28).clamp(0.0, 1.0);
            if appear < 1.0 {
                let s = 0.25 + 0.75 * ease_out(appear);
                let centre = V(
                    0.5 * (lo.0 + hi.0),
                    0.5 * (lo.1 + hi.1),
                    0.5 * (lo.2 + hi.2),
                );
                m.scale_parts_about(range.clone(), centre, V(s, s, s));
            }
            m.shift_parts(range, V(0.0, 0.0, dz * (1.0 - u)));
        }
        Motion::Slide(offset) => {
            let appear = (raw / 0.25).clamp(0.0, 1.0);
            if appear < 1.0 {
                let s = 0.30 + 0.70 * ease_out(appear);
                let centre = V(
                    0.5 * (lo.0 + hi.0),
                    0.5 * (lo.1 + hi.1),
                    0.5 * (lo.2 + hi.2),
                );
                m.scale_parts_about(range.clone(), centre, V(s, s, s));
            }
            m.shift_parts(range, offset.times(1.0 - u));
        }
        Motion::Swing {
            pivot,
            axis,
            from_angle,
        } => {
            let appear = (raw / 0.20).clamp(0.0, 1.0);
            if appear < 1.0 {
                let s = 0.25 + 0.75 * ease_out(appear);
                m.scale_parts_about(range.clone(), pivot, V(s, s, s));
            }
            let angle = from_angle * (1.0 - smoothstep(raw));
            if angle.abs() > 1e-4 {
                m.rotate_parts_about(range, pivot, axis, angle);
            }
        }
        Motion::Trace => {
            let count = range.len();
            if count <= 1 {
                let s = 0.08 + 0.92 * u;
                m.scale_parts_about(range, origin, V(s, s, s));
                return;
            }
            let f_count = raw * count as f32;
            let whole = (f_count.floor() as usize).min(count);
            let frac = (f_count - whole as f32).clamp(0.0, 1.0);
            let keep = (whole + usize::from(frac > 0.02)).clamp(1, count);
            m.truncate_parts(range.start + keep);
            if keep <= count && whole < count {
                let active = (range.start + keep - 1)..(range.start + keep);
                if let Some((alo, ahi)) = m.parts_bounds(active.clone()) {
                    let mid = V(
                        0.5 * (alo.0 + ahi.0),
                        0.5 * (alo.1 + ahi.1),
                        0.5 * (alo.2 + ahi.2),
                    );
                    let s = 0.15 + 0.85 * ease_out(frac.max(0.05));
                    m.scale_parts_about(active, mid, V(s, s, s));
                }
            }
        }
        Motion::GrowX => {
            let anchor = V(lo.0, 0.5 * (lo.1 + hi.1), lo.2.max(0.0));
            let sx = 0.05 + 0.95 * u;
            m.scale_parts_about(range, anchor, V(sx, 1.0, 1.0));
        }
        Motion::GrowY => {
            let anchor = V(0.5 * (lo.0 + hi.0), lo.1, lo.2.max(0.0));
            let sy = 0.05 + 0.95 * u;
            m.scale_parts_about(range, anchor, V(1.0, sy, 1.0));
        }
        Motion::Snap => {}
    }
}

/// Unlit material used when a building's own lamps/furnaces/vats are still
/// powered off during construction.
fn unlit_mat(style: Style) -> Mat {
    match style {
        Style::Meridian => mat(0.06, 0.09, 0.12).metal(0.7),
        Style::Kiln => soft(0.08, 0.07, 0.07),
        Style::Choir => mat(0.05, 0.10, 0.08).metal(0.8),
    }
}

/// Temporary faction-specific construction scaffolding / assembly framework.
///
/// Appears quickly at the start (`t: 0.02..0.16`), remains active during the
/// main structural stages, and retracts cleanly over `t: 0.72..0.86` so the
/// final power-up frames are completely unobstructed.
fn add_scaffold(m: &mut Model, style: Style, role: Role, t: f32, peak: f32) {
    if t >= 0.86 {
        return;
    }
    let rise = ease_out(((t - 0.01) / 0.15).clamp(0.0, 1.0));
    let strike = if t <= 0.72 {
        1.0
    } else {
        1.0 - smoothstep((t - 0.72) / 0.14)
    };
    let presence = rise * strike;
    if presence <= 0.02 {
        return;
    }

    let (wi, hi) = role.size();
    let (w, h) = (wi as f32, hi as f32);
    let (cx, cy) = (0.5 * w, 0.5 * h);
    let small = wi * hi == 1;
    let water = role == Role::Dock;
    let base_z = if water { -0.05 } else { 0.0 };
    let cap_h = match role {
        Role::Pad | Role::Depot => 0.56,
        Role::Gun | Role::Flak => 0.48,
        Role::Heavy => 0.92,
        _ => (peak * 0.80).clamp(0.62, 1.38),
    };
    let cur_h = (cap_h * presence).max(0.06);

    match style {
        Style::Meridian => {
            let pylon = mat(0.62, 0.65, 0.67).metal(0.6);
            let trim = mat(0.34, 0.37, 0.41);
            let beacon = glow(0.35, 1.0, 0.95);
            let r = if small { 0.44 } else { cx.min(cy) - 0.06 };
            let r_post = if small { 0.020 } else { 0.032 };
            let angles: &[f32] = if water {
                &[2.35, 3.14, 3.93, 4.71, 5.50]
            } else {
                &[0.785, 2.356, 3.927, 5.498]
            };
            for (i, &a) in angles.iter().enumerate() {
                let p = V(cx + r * a.cos(), cy + r * a.sin(), base_z);
                // Keep the front-most (+x,+y) pylon shorter so the isometric view stays open.
                let front = !water && i == 0 && !small;
                let ph = if front { cur_h * 0.45 } else { cur_h };
                m.rod(p, p + V(0.0, 0.0, ph), r_post, pylon);
                m.rod(
                    p,
                    p + V(0.0, 0.0, (0.07 * presence).max(0.02)),
                    r_post * 1.7,
                    trim,
                );
                if presence > 0.35 {
                    let b = r_post * 1.25 * presence;
                    m.ball(p + V(0.0, 0.0, ph + b * 0.6), V(b, b, b), beacon);
                }
            }
            // Precision fabrication scan ring sweeping upward as the building assembles.
            if !water && t > 0.10 && t < 0.80 {
                let sweep = ((t - 0.10) / 0.62).clamp(0.0, 1.0);
                let ring_z = 0.10 + (cap_h * 0.92 - 0.10) * smoothstep(sweep);
                let ring_r = r * (0.94 - 0.08 * sweep) * strike.max(0.2);
                let k = if small { 0.012 } else { 0.018 } * presence;
                ring(
                    m,
                    V(cx, cy, ring_z.min(cur_h)),
                    (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                    ring_r,
                    k,
                    beacon,
                );
            }
        }
        Style::Kiln => {
            let iron = mat(0.22, 0.22, 0.23).metal(0.5);
            let lamp = glow(1.0, 0.56, 0.12);
            let pad = if small { 0.06 } else { 0.08 };
            let r_post = if small { 0.018 } else { 0.028 };
            let r_bar = r_post * 0.65;
            let corners = [
                (pad, pad, 1.0),
                (w - pad, pad, 1.0),
                (pad, h - pad, 1.0),
                // Keep the front-facing corner post low so the player sees the building clearly.
                (w - pad, h - pad, if small || water { 0.0 } else { 0.40 }),
            ];
            for &(x, y, factor) in &corners {
                if factor <= 0.0 {
                    continue;
                }
                let ph = cur_h * factor;
                if !water {
                    m.slab(
                        V(x - 0.05, y - 0.05, 0.0),
                        V(0.10, 0.10, 0.06 * presence),
                        HAZARD,
                    );
                }
                m.rod(V(x, y, base_z), V(x, y, ph), r_post, iron);
                if presence > 0.40 && factor > 0.5 {
                    let b = r_post * 1.15;
                    m.ball(V(x, y, ph + b * 0.5), V(b, b, b), lamp);
                }
            }
            // Cross-braced steel scaffolding along the two rear edges (x = pad and y = pad).
            let tiers = if cap_h > 0.90 { 2 } else { 1 };
            for tier in 0..tiers {
                let z0 = (tier as f32 / tiers as f32) * cur_h;
                let z1 = ((tier + 1) as f32 / tiers as f32) * cur_h;
                if z1 - z0 < 0.10 {
                    continue;
                }
                // Back-north edge (y = pad)
                m.rod(V(pad, pad, z1), V(w - pad, pad, z1), r_bar, iron);
                if !small {
                    m.rod(V(pad, pad, z0), V(w - pad, pad, z1), r_bar * 0.85, iron);
                    m.rod(V(w - pad, pad, z0), V(pad, pad, z1), r_bar * 0.85, iron);
                }
                // Back-west edge (x = pad)
                m.rod(V(pad, pad, z1), V(pad, h - pad, z1), r_bar, iron);
                if !small {
                    m.rod(V(pad, pad, z0), V(pad, h - pad, z1), r_bar * 0.85, iron);
                    m.rod(V(pad, h - pad, z0), V(pad, pad, z1), r_bar * 0.85, iron);
                }
            }
        }
        Style::Choir => {
            let brass = mat(0.56, 0.43, 0.21).metal(0.9);
            let copper = mat(0.46, 0.25, 0.14).metal(0.8);
            let lantern = glow(0.45, 1.0, 0.30);
            let r = if small { 0.44 } else { cx.min(cy) * 0.95 };
            let r_rib = if small { 0.020 } else { 0.032 };
            let stations: &[f32] = if water {
                &[2.35, 3.14, 3.93, 4.71, 5.50]
            } else {
                &[2.356, 3.927, 5.498, 0.785]
            };
            for (i, &a) in stations.iter().enumerate() {
                let front = !water && i == 3 && !small;
                let ph = if front { cur_h * 0.42 } else { cur_h };
                let dir = V(a.cos(), a.sin(), 0.0);
                let foot = V(cx, cy, base_z) + dir.times(r);
                let knee = V(cx, cy, ph * 0.58) + dir.times(r * 1.04);
                let tip = V(cx, cy, ph) + dir.times(r * (0.86 + 0.14 * (1.0 - strike)));
                limb(m, &[foot, knee, tip], r_rib, r_rib * 0.7, brass);
                m.ball(knee, V(r_rib * 1.4, r_rib * 1.4, r_rib * 1.4), copper);
                if presence > 0.35 && !front {
                    let b = r_rib * 1.15;
                    m.ball(tip + V(0.0, 0.0, b * 0.7), V(b, b, b), lantern);
                }
            }
            // Copper assembly collar linking the ribs on 2x2 / 3x3 land structures.
            if !water && !small && presence > 0.30 {
                let collar_z = (0.35 + 0.45 * smoothstep(t / 0.75)) * cur_h;
                ring(
                    m,
                    V(cx, cy, collar_z),
                    (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                    r * 0.94,
                    0.016 * presence,
                    copper,
                );
            }
        }
    }
}

/// Builds a single frame of `role`'s construction animation in `style` at
/// progress `t` in `(0.0, 1.0]`.
///
/// At `t >= 1.0`, returns `role.model(style, 0.0)` directly so the final frame
/// of `{ID}MK.SHP` matches the finished idle building bit-for-bit.
pub fn frame(style: Style, role: Role, t: f32) -> Model {
    if t >= 1.0 {
        return role.model(style, 0.0);
    }
    let finished = role.model(style, 0.0);
    let peak = finished.bounds().map_or(1.0, |b| b.1.2);

    let mut m = Model::new();
    {
        let mut b = Build::staged(&mut m, t);
        build_role(&mut b, style, role, 0.0);
    }
    // Building's own lamps, fires, and acid vats power up near completion.
    let power = ((t - 0.80) / 0.16).clamp(0.0, 1.0);
    let seed = (style as i32) * 37 + (role as i32) * 11 + 5;
    m.power_glows(power, unlit_mat(style), seed);

    // Temporary scaffolding added after power_glows so construction work-lamps
    // stay visible while the building itself is still dark.
    add_scaffold(&mut m, style, role, t, peak);

    // Stamp the faction emblem once the structure is nearly complete.
    if t >= 0.90 {
        paint_stencil(&mut m, style, role);
    }
    m
}

/// Builds all [`FRAMES`] construction models for a player-buildable building.
pub fn frames(style: Style, role: Role) -> Vec<Model> {
    (0..FRAMES)
        .map(|i| {
            let t = (i + 1) as f32 / FRAMES as f32;
            frame(style, role, t)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{ROLES, SIDES};
    use crate::solid::Lens;

    #[test]
    fn part_transforms_preserve_geometry_and_bounds() {
        let mut m = Model::new();
        m.slab(V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0), mat(0.5, 0.5, 0.5));
        m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 1.0), 0.2, mat(0.4, 0.4, 0.4));
        m.ball(V(0.5, 0.5, 0.5), V(0.2, 0.2, 0.2), mat(0.3, 0.3, 0.3));

        // Scale Z by 0.5 about base z = 0: height halves while XY stay unchanged.
        m.scale_parts_about(0..3, V(0.5, 0.5, 0.0), V(1.0, 1.0, 0.5));
        let (lo, hi) = m.parts_bounds(0..3).unwrap();
        assert!((lo.2 - 0.0).abs() < 1e-3);
        assert!((hi.2 - 0.5).abs() < 1e-3);
        assert!((lo.0 - 0.0).abs() < 1e-3 && (hi.0 - 1.0).abs() < 1e-3);

        // Rotate 90 degrees about (0, 0, 0) around Z: X=[0,1], Y=[0,1] -> X=[-1,0], Y=[0,1].
        m.rotate_parts_about(
            0..3,
            V(0.0, 0.0, 0.0),
            V(0.0, 0.0, 1.0),
            std::f32::consts::FRAC_PI_2,
        );
        let (rlo, rhi) = m.parts_bounds(0..3).unwrap();
        assert!((rlo.0 - (-1.0)).abs() < 1e-2 && rhi.0.abs() < 1e-2);
        assert!(rlo.1.abs() < 1e-2 && (rhi.1 - 1.0).abs() < 1e-2);
    }

    #[test]
    fn all_48_side_buildings_build_in_logical_steps_and_match_at_rest() {
        let small = Lens {
            w: 96,
            h: 96,
            ox: 48.0,
            oy: 48.0,
            zoom: 0.45,
            samples: 1,
            ..Lens::centred(96, 96)
        };
        for &(_, _, style, _) in &SIDES {
            for &(role, suffix) in &ROLES {
                let seq = frames(style, role);
                assert_eq!(seq.len(), FRAMES, "{style:?} {suffix} frame count");
                let at_rest = role.model(style, 0.0);
                let rest_parts = at_rest.len();
                let rest_bounds = at_rest.bounds().unwrap();

                // Every frame must contain visible geometry.
                for (i, m) in seq.iter().enumerate() {
                    assert!(!m.is_empty(), "{style:?} {suffix} frame {i} is empty");
                    assert!(
                        m.bounds().is_some(),
                        "{style:?} {suffix} frame {i} has no bounds"
                    );
                }

                // Multi-step assembly: early construction does not contain the full
                // finished part count (unlike a rigid vertical shift of `at_rest`).
                let mut staged_early = Model::new();
                {
                    let mut b = Build::staged(&mut staged_early, 0.10);
                    build_role(&mut b, style, role, 0.0);
                }
                let mut staged_mid = Model::new();
                {
                    let mut b = Build::staged(&mut staged_mid, 0.50);
                    build_role(&mut b, style, role, 0.0);
                }
                assert!(
                    staged_early.len() < rest_parts,
                    "{style:?} {suffix} early frame should have fewer parts than finished ({} vs {rest_parts})",
                    staged_early.len()
                );
                assert!(
                    staged_mid.len() > staged_early.len(),
                    "{style:?} {suffix} mid frame should add parts over early ({} vs {})",
                    staged_mid.len(),
                    staged_early.len()
                );
                assert!(
                    staged_mid.len() < rest_parts,
                    "{style:?} {suffix} mid frame should still have unfinished parts ({} vs {rest_parts})",
                    staged_mid.len()
                );

                // Final frame must match `at_rest` seamlessly (body and shadow).
                let last = &seq[FRAMES - 1];
                assert_eq!(
                    last.len(),
                    rest_parts,
                    "{style:?} {suffix} final part count"
                );
                assert_eq!(
                    last.bounds().unwrap(),
                    rest_bounds,
                    "{style:?} {suffix} final bounds"
                );
                assert_eq!(
                    small.body(last).px,
                    small.body(&at_rest).px,
                    "{style:?} {suffix} final body differs from at_rest"
                );
                assert_eq!(
                    small.shadow(last).px,
                    small.shadow(&at_rest).px,
                    "{style:?} {suffix} final shadow differs from at_rest"
                );
            }
        }
    }
}
