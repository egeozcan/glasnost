//! The buildings: three building styles, one per side, and the shapes of
//! every role in each, plus the unaligned buildings of the maps.
//!
//! Models stand on a foundation whose top corner is the origin (S-0108
//! claim 8), x along its width and y along its height, in cells.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::solid::{HOUSE as PAINT, Mat, Model, Pattern, V, eye, glow, mat, soft};
use crate::stencil::{self, Mark, Place};

/// A side's building style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// The Meridian Compact: naval grey drums, radomes and lenses.
    Meridian,
    /// The Kiln Combine: riveted iron, brick, chimneys and furnaces.
    Kiln,
    /// The Verdant Choir: green copper boilers, brass pipes and acid.
    Choir,
}

/// What a building is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Construction yard.
    Yard,
    /// Power plant.
    Power,
    /// Ore refinery.
    Refinery,
    /// Infantry factory.
    Barracks,
    /// Vehicle factory.
    Factory,
    /// Radar.
    Radar,
    /// Technology centre.
    Lab,
    /// Aircraft pad.
    Pad,
    /// Shipyard.
    Dock,
    /// Repair depot.
    Depot,
    /// Base defence against ground units (the turret is a voxel model).
    Gun,
    /// Base defence against aircraft (the turret is a voxel model).
    Flak,
    /// Heavy base defence.
    Heavy,
    /// The building of the striking superweapon.
    Strike,
    /// The building of the supporting superweapon.
    Support,
    /// Economy building.
    Mint,
}

/// A side's materials.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Main walls.
    pub wall: Mat,
    /// Roofs.
    pub roof: Mat,
    /// Machinery and trim.
    pub trim: Mat,
    /// Paving.
    pub floor: Mat,
    /// Lights.
    pub light: Mat,
    /// Dark openings.
    pub dark: Mat,
}

impl Style {
    /// Its materials.
    pub fn look(self) -> Look {
        match self {
            Style::Meridian => Look {
                wall: mat(0.52, 0.55, 0.57).with(Pattern::Hull(0.27)),
                roof: mat(0.35, 0.41, 0.47).metal(0.8).with(Pattern::Hull(0.24)),
                trim: mat(0.34, 0.37, 0.41),
                floor: soft(0.37, 0.42, 0.47).with(Pattern::Panels(0.33)),
                light: glow(0.35, 1.0, 0.95),
                dark: soft(0.05, 0.06, 0.08),
            },
            Style::Kiln => Look {
                wall: soft(0.50, 0.30, 0.21).with(Pattern::Bricks(0.085)),
                roof: mat(0.36, 0.35, 0.34).with(Pattern::Ribs(0.12)),
                trim: mat(0.27, 0.27, 0.29),
                floor: soft(0.38, 0.35, 0.31).with(Pattern::Panels(0.34)),
                light: glow(1.0, 0.38, 0.08),
                dark: soft(0.05, 0.04, 0.04),
            },
            Style::Choir => Look {
                wall: mat(0.18, 0.31, 0.28).with(Pattern::Hull(0.24)),
                roof: mat(0.46, 0.25, 0.14).metal(0.8),
                trim: mat(0.24, 0.27, 0.26).with(Pattern::Ribs(0.09)),
                floor: soft(0.19, 0.22, 0.20).with(Pattern::Panels(0.26)),
                light: glow(0.45, 1.0, 0.30),
                dark: soft(0.03, 0.05, 0.04),
            },
        }
    }
}

/// A cluster of ore crystals.
pub fn crystals(m: &mut Model, at: V, s: f32, tone: Mat, seed: i32) {
    for i in 0..5 {
        let n = |k: i32| crate::solid::noise(i, k, seed);
        let foot = at + V((n(1) - 0.5) * s, (n(2) - 0.5) * s, 0.0);
        let lean = V(
            (n(3) - 0.5) * 0.5 * s,
            (n(4) - 0.5) * 0.5 * s,
            s * (0.45 + 0.6 * n(5)),
        );
        m.cone(foot, foot + lean, s * 0.17, s * 0.02, tone);
    }
}

/// A ring of radius `r` and thickness `k` about `c`, in the plane of the
/// unit vectors `u` and `v`.
pub fn ring(m: &mut Model, c: V, (u, v): (V, V), r: f32, k: f32, tone: Mat) {
    let n = 20;
    let p = |i: i32| {
        let a = i as f32 * std::f32::consts::TAU / n as f32;
        c + u.times(r * a.cos()) + v.times(r * a.sin())
    };
    for i in 0..n {
        m.rod(p(i), p(i + 1), k, tone);
        m.ball(p(i), V(k, k, k), tone);
    }
}

const X: V = V(1.0, 0.0, 0.0);
const Y: V = V(0.0, 1.0, 0.0);
const Z: V = V(0.0, 0.0, 1.0);

/// A tapering limb through `points`.
pub fn limb(m: &mut Model, points: &[V], r0: f32, r1: f32, tone: Mat) {
    let n = points.len().max(2) - 1;
    let r = |i: usize| r0 + (r1 - r0) * i as f32 / n as f32;
    for i in 0..n {
        m.cone(points[i], points[i + 1], r(i), r(i + 1), tone);
        let k = r(i + 1);
        m.ball(points[i + 1], V(k, k, k), tone);
    }
}

/// A pile of loose stuff.
fn heap(m: &mut Model, at: V, r: f32, h: f32, tone: Mat) {
    m.cone(
        at,
        at + V(0.0, 0.0, h),
        r,
        r * 0.15,
        tone.with(Pattern::Mottle(0.05)),
    );
    m.cone(
        at + V(r * 0.6, r * 0.25, 0.0),
        at + V(r * 0.6, r * 0.25, h * 0.6),
        r * 0.6,
        r * 0.08,
        tone.with(Pattern::Mottle(0.06)),
    );
}

/// Raw ore.
pub const ORE: Mat = soft(0.70, 0.52, 0.20);
const GLASS: Mat = mat(0.08, 0.16, 0.23).metal(1.0);
/// Yellow and black warning paint.
pub const HAZARD: Mat = mat(0.68, 0.50, 0.13).with(Pattern::Hazard(0.14));
/// Paint in the owner's colour, in riveted plates.
pub const HOUSE: Mat = PAINT.with(Pattern::Hull(0.21));
const COAL: Mat = soft(0.13, 0.12, 0.13);

/// The Meridian Compact: round plans, grey drums under radomes, hoops and
/// lenses; nothing is crooked and nothing smokes.
/// What stands about at a service pad: drums, crates and gas bottles in a
/// loose row from `at` along `d`, each `s` large.
fn stores(m: &mut Model, at: V, d: V, n: i32, s: f32, [drum, chest]: [Mat; 2], seed: i32) {
    let dark = soft(0.10, 0.10, 0.11);
    for i in 0..n {
        let q = |k: i32| crate::solid::noise(i, k, seed);
        let p = at + d.times(i as f32 * s * 1.25) + V(0.3 * s * q(1), 0.3 * s * q(2), 0.0);
        match (q(3) * 3.0) as i32 {
            0 => {
                m.rod(p, p + V(0.0, 0.0, 1.25 * s), 0.46 * s, drum);
                for z in [0.35, 0.85] {
                    m.rod(
                        p + V(0.0, 0.0, z * s),
                        p + V(0.0, 0.0, (z + 0.10) * s),
                        0.51 * s,
                        dark,
                    );
                }
            }
            1 => {
                m.slab(
                    p - V(0.45 * s, 0.45 * s, 0.0),
                    V(0.9 * s, 0.9 * s, 0.8 * s),
                    chest,
                );
                m.slab(
                    p + V(-0.48 * s, -0.10 * s, 0.0),
                    V(0.96 * s, 0.2 * s, 0.83 * s),
                    dark,
                );
                if q(4) > 0.4 {
                    m.slab(
                        p + V(-0.35 * s, -0.30 * s, 0.8 * s),
                        V(0.6 * s, 0.6 * s, 0.55 * s),
                        HOUSE,
                    );
                }
            }
            _ => {
                for j in [-0.25, 0.25] {
                    let b = p + V(j * s, -j * s, 0.0);
                    m.rod(b, b + V(0.0, 0.0, 1.5 * s), 0.24 * s, drum);
                    m.ball(b + V(0.0, 0.0, 1.5 * s), V(0.24, 0.24, 0.22).times(s), drum);
                    m.rod(
                        b + V(0.0, 0.0, 1.6 * s),
                        b + V(0.0, 0.0, 1.85 * s),
                        0.08 * s,
                        dark,
                    );
                }
            }
        }
    }
}

fn meridian(m: &mut Model, role: Role, turn: f32) {
    let k = Style::Meridian.look();
    let white = mat(0.62, 0.65, 0.67).with(Pattern::Hull(0.24)).metal(0.6);
    let plate = |m: &mut Model, x: f32, y: f32, r: f32| {
        m.cone(V(x, y, 0.0), V(x, y, 0.07), r, r - 0.05, k.floor);
        m.rod(V(x, y, 0.045), V(x, y, 0.075), r - 0.10, HOUSE);
        m.rod(V(x, y, 0.05), V(x, y, 0.085), r - 0.15, k.floor);
        m.rod(V(x, y, 0.05), V(x, y, 0.088), r - 0.30, k.trim);
        m.rod(V(x, y, 0.05), V(x, y, 0.092), r - 0.33, k.floor);
        // Warning stripes where craft pass.
        for a in [0.05f32, 1.35] {
            let c = V(x, y, 0.0) + V(r - 0.20, 0.0, 0.0).yaw(a);
            let side = V(0.0, 1.0, 0.0).yaw(a);
            m.block(
                (c, c + V(0.0, 0.0, 0.096)),
                (V(1.0, 0.0, 0.0).yaw(a), side),
                (0.055, 0.20),
                (0.055, 0.20),
                HAZARD,
            );
        }
        // Lamps let into the rim, and service hatches between them.
        let n = (r * 8.0) as i32;
        for i in 0..n {
            let a = i as f32 * std::f32::consts::TAU / n as f32 + 0.2;
            let c = V(x, y, 0.075);
            // Bollards, one in four of them lit.
            m.ball(
                c + V(r - 0.06, 0.0, 0.0).yaw(a),
                V(0.03, 0.03, 0.03),
                if i % 4 == 0 { k.light } else { white },
            );
            if i % 3 == 1 {
                let p = c + V(r - 0.22, 0.0, 0.0).yaw(a + 0.25);
                m.slab(p - V(0.05, 0.05, 0.0), V(0.10, 0.10, 0.05), white);
                m.slab(p - V(0.03, 0.03, 0.0), V(0.06, 0.06, 0.06), k.trim);
            }
        }
    };
    // A white drum under a dark glass dome: buttresses, a window band, a seam
    // of light, a belt in the owner's colour, ribs over the glass.
    let drum = |m: &mut Model, x: f32, y: f32, r: f32, h: f32| {
        m.cone(V(x, y, 0.0), V(x, y, h * 0.16), r + 0.07, r + 0.01, k.trim);
        m.rod(V(x, y, 0.0), V(x, y, h), r, k.wall);
        m.rod(
            V(x, y, h * 0.20),
            V(x, y, h * 0.20 + 0.035),
            r + 0.018,
            k.trim,
        );
        m.rod(
            V(x, y, h * 0.36),
            V(x, y, h * 0.36 + 0.16 * h),
            r + 0.008,
            GLASS.with(Pattern::Windows(0.11)),
        );
        m.rod(
            V(x, y, h * 0.62),
            V(x, y, h * 0.62 + 0.10 + 0.10 * h),
            r + 0.015,
            HOUSE,
        );
        m.rod(V(x, y, h), V(x, y, h + 0.05), r + 0.04, white);
        let n = (r * 9.0) as i32 + 3;
        for i in 0..n {
            let a = i as f32 * std::f32::consts::TAU / n as f32 + 0.35;
            let c = V(x, y, 0.0);
            limb(
                m,
                &[
                    c + V(r + 0.07, 0.0, 0.0).yaw(a),
                    c + V(r + 0.045, 0.0, h * 0.62).yaw(a),
                    c + V(r + 0.02, 0.0, h + 0.02).yaw(a),
                ],
                0.035,
                0.028,
                white,
            );
        }
        let top = V(x, y, h + 0.04);
        // The lesser domes are painted all over.
        let skin = if r < 0.45 { HOUSE } else { k.roof };
        m.ball(top, V(r * 0.93, r * 0.93, r * 0.66), skin);
        for i in 0..3 {
            let u = V(1.0, 0.0, 0.0).yaw(i as f32 * 1.0472 + 0.35);
            let arc: Vec<V> = (0..9)
                .map(|j| {
                    let b = j as f32 * std::f32::consts::PI / 8.0;
                    top + u.times(r * 0.94 * b.cos()) + V(0.0, 0.0, r * 0.67 * b.sin())
                })
                .collect();
            limb(m, &arc, 0.018, 0.018, white);
        }
        m.rod(
            top + V(0.0, 0.0, r * 0.62),
            top + V(0.0, 0.0, r * 0.62 + 0.07),
            r * 0.20,
            white,
        );
        m.ball(
            top + V(0.0, 0.0, r * 0.62 + 0.08),
            V(0.04, 0.04, 0.03),
            k.light,
        );
    };
    let needle = |m: &mut Model, x: f32, y: f32, z: f32, h: f32| {
        // A mast in red and white with whips and a cross arm.
        for i in 0..5 {
            let t = |k: i32| V(x, y, z + h * k as f32 / 5.0);
            let tone = if i % 2 == 0 {
                soft(0.62, 0.10, 0.08)
            } else {
                soft(0.82, 0.82, 0.78)
            };
            m.rod(t(i), t(i + 1), 0.040 - 0.005 * i as f32, tone);
        }
        for (up, l) in [(0.55, 0.16), (0.78, 0.10)] {
            let c = V(x, y, z + h * up);
            let d = V(0.7071, -0.7071, 0.0).times(l);
            m.rod(c - d, c + d, 0.016, k.trim);
        }
        m.ball(V(x, y, z + h), V(0.045, 0.045, 0.045), k.light);
    };
    match role {
        Role::Yard => {
            plate(m, 1.5, 1.5, 1.45);
            drum(m, 1.25, 1.15, 0.86, 0.80);
            needle(m, 1.25, 1.15, 1.35, 0.7);
            drum(m, 0.62, 2.1, 0.36, 0.55);
            drum(m, 2.25, 0.72, 0.36, 0.55);
            // A printing gantry: a half ring gliding over the south pad.
            m.rod(V(2.05, 2.05, 0.08), V(2.05, 2.05, 0.11), 0.52, k.trim);
            let s = 0.22 * turn.sin();
            ring(
                m,
                V(2.05 + s, 2.05 - s, 0.15),
                (V(0.7071, 0.7071, 0.0), Z),
                0.56,
                0.05,
                white,
            );
            m.ball(V(2.05 + s, 2.05 - s, 0.68), V(0.09, 0.09, 0.09), k.light);
            m.taper(V(1.88, 1.88, 0.10), V(0.34, 0.34, 0.2), [0.05; 4], HOUSE);
        }
        Role::Power => {
            plate(m, 1.0, 1.0, 0.95);
            m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 0.32), 0.66, 0.45, k.wall);
            m.rod(V(1.0, 1.0, 0.12), V(1.0, 1.0, 0.16), 0.63, k.trim);
            // Conduits to four transformer posts.
            for i in 0..4 {
                let a = i as f32 * 1.5708 + 0.785;
                let c = V(1.0, 1.0, 0.0);
                let p = c + V(0.76, 0.0, 0.0).yaw(a);
                m.rod(p, p + V(0.0, 0.0, 0.34), 0.075, white);
                m.rod(p + V(0.0, 0.0, 0.18), p + V(0.0, 0.0, 0.24), 0.09, k.trim);
                m.ball(p + V(0.0, 0.0, 0.36), V(0.06, 0.06, 0.06), k.light);
                m.rod(
                    p + V(0.0, 0.0, 0.28),
                    c + V(0.45, 0.0, 0.30).yaw(a),
                    0.028,
                    k.trim,
                );
            }
            m.rod(V(1.0, 1.0, 0.30), V(1.0, 1.0, 0.36), 0.49, white);
            m.ball(
                V(1.0, 1.0, 0.95),
                V(0.40, 0.40, 0.40),
                GLASS.with(Pattern::Panels(0.14)),
            );
            m.ball(V(1.16, 1.16, 1.06), V(0.20, 0.20, 0.20), k.light);
            let a = 0.35 * turn.sin();
            ring(
                m,
                V(1.0, 1.0, 0.95),
                (X, V(0.0, a.cos(), a.sin())),
                0.68,
                0.055,
                white,
            );
            ring(
                m,
                V(1.0, 1.0, 0.95),
                (V(0.7071, -0.7071, 0.0), Z),
                0.58,
                0.045,
                HOUSE,
            );
        }
        Role::Refinery => {
            plate(m, 1.45, 1.45, 1.42);
            // A flat tank in a ring of standpipes.
            let up = |z: f32| V(0.85, 0.85, z);
            m.cone(up(0.05), up(0.16), 0.70, 0.63, k.trim);
            m.rod(up(0.05), up(1.02), 0.60, k.wall);
            m.rod(up(0.44), up(0.48), 0.615, k.trim);
            m.rod(up(0.62), up(0.82), 0.612, HOUSE);
            m.cone(up(1.02), up(1.12), 0.64, 0.56, white);
            m.rod(up(1.12), up(1.14), 0.50, k.roof);
            m.cone(up(1.14), up(1.34), 0.20, 0.13, k.trim);
            m.rod(up(1.34), up(1.36), 0.09, k.light);
            for i in 0..8 {
                let q = |r: f32, z: f32| up(z) + V(r, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.2);
                limb(
                    m,
                    &[q(0.68, 0.05), q(0.68, 1.12), q(0.60, 1.24), q(0.16, 1.24)],
                    0.036,
                    0.030,
                    if i % 2 == 0 { white } else { k.trim },
                );
            }
            m.vent(V(0.85, 0.85, 1.36), 0.8);
            for (x, y) in [(0.62, 2.05), (1.35, 2.15)] {
                // A cradle of four legs under each globe.
                for i in 0..4 {
                    let q = V(0.30, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.4);
                    m.rod(
                        V(x, y, 0.05) + q,
                        V(x, y, 0.42) + q.times(1.1),
                        0.03,
                        k.trim,
                    );
                }
                m.rod(V(x, y, 0.84), V(x, y, 0.92), 0.10, k.trim);
                m.rod(V(x, y, 0.05), V(x, y, 0.20), 0.18, k.trim);
                m.ball(
                    V(x, y, 0.52),
                    V(0.36, 0.36, 0.36),
                    white.with(Pattern::Hull(0.20)),
                );
                m.rod(V(x, y, 0.49), V(x, y, 0.55), 0.375, HOUSE);
            }
            limb(
                m,
                &[V(0.62, 2.05, 0.85), V(0.9, 1.6, 1.0), V(1.35, 2.15, 0.85)],
                0.045,
                0.045,
                k.trim,
            );
            // The ore pad with a lifting beam.
            m.rod(V(2.25, 1.5, 0.05), V(2.25, 1.5, 0.12), 0.56, k.trim);
            m.rod(V(2.25, 1.5, 0.10), V(2.25, 1.5, 0.125), 0.46, HAZARD);
            m.rod(V(2.25, 1.5, 0.11), V(2.25, 1.5, 0.13), 0.38, k.floor);
            limb(
                m,
                &[V(1.55, 1.0, 0.0), V(1.75, 1.15, 1.0), V(2.2, 1.45, 1.1)],
                0.10,
                0.05,
                white,
            );
            crystals(m, V(2.2, 0.62, 0.05), 0.4, ORE, 5);
        }
        Role::Barracks => {
            plate(m, 1.0, 1.0, 0.95);
            // A crescent of barrack rooms about a drill circle, between two
            // round gate towers.
            let on = |a: f32, r: f32, z: f32| V(1.12 - r * a.cos(), 1.12 - r * a.sin(), z);
            let arc = |r: f32, z: f32| -> Vec<V> {
                (0..=14)
                    .map(|i| on(-0.98 + 0.254 * i as f32, r, z))
                    .collect()
            };
            limb(m, &arc(0.66, 0.16), 0.215, 0.215, k.trim);
            limb(m, &arc(0.66, 0.36), 0.205, 0.205, k.roof);
            limb(m, &arc(0.66, 0.545), 0.060, 0.060, HOUSE);
            for i in 0..=14 {
                let a = -0.98 + 0.254 * i as f32;
                if i % 2 == 0 {
                    let rib: Vec<V> = (0..=6)
                        .map(|j| {
                            let b = j as f32 * std::f32::consts::PI / 6.0;
                            on(a, 0.66 + 0.225 * b.cos(), 0.34 + 0.225 * b.sin())
                        })
                        .collect();
                    limb(m, &rib, 0.024, 0.024, white);
                } else {
                    m.rod(
                        on(a, 0.40, 0.26),
                        on(a, 0.47, 0.26),
                        0.055,
                        glow(1.0, 0.80, 0.42),
                    );
                }
            }
            for a in [-0.98, -0.98 + 0.254 * 14.0] {
                let p = on(a, 0.66, 0.0);
                let up = |z: f32| p + V(0.0, 0.0, z);
                m.cone(p, up(0.12), 0.32, 0.27, k.trim);
                m.rod(p, up(0.78), 0.25, k.wall);
                m.rod(up(0.30), up(0.36), 0.262, k.trim);
                m.rod(up(0.48), up(0.62), 0.262, HOUSE);
                m.rod(up(0.78), up(0.86), 0.29, white);
                m.cone(up(0.86), up(0.93), 0.22, 0.16, k.trim);
                m.ball(up(0.97), V(0.075, 0.075, 0.09), k.light);
            }
            // The drill circle and its standard of light.
            m.rod(V(1.16, 1.16, 0.08), V(1.16, 1.16, 0.10), 0.36, k.trim);
            m.rod(V(1.16, 1.16, 0.09), V(1.16, 1.16, 0.105), 0.29, HAZARD);
            m.rod(V(1.16, 1.16, 0.09), V(1.16, 1.16, 0.110), 0.23, k.floor);
            m.rod(V(1.16, 1.16, 0.10), V(1.16, 1.16, 0.16), 0.10, white);
            m.cone(V(1.16, 1.16, 0.2), V(1.16, 1.16, 0.56), 0.08, 0.03, k.light);
            m.ball(V(1.16, 1.16, 0.64), V(0.065, 0.065, 0.065), k.light);
        }
        Role::Factory => {
            plate(m, 1.45, 1.5, 1.44);
            // A long vault with ribs.
            m.vent(V(0.55, 1.5, 1.12), 0.7);
            m.rod(V(0.25, 1.5, 0.30), V(2.42, 1.5, 0.30), 0.80, k.roof);
            m.slab(V(0.25, 0.70, 0.0), V(2.17, 1.60, 0.34), k.wall);
            for x in [0.25, 0.97, 1.70, 2.40] {
                ring(
                    m,
                    V(x, 1.5, 0.30),
                    (Y, Z),
                    0.82,
                    0.055,
                    if x > 2.0 { HOUSE } else { white },
                );
            }
            // Roof units along the ridge and a pipe down each flank.
            for x in [0.61, 1.34] {
                let c = V(x, 1.5, 1.13);
                m.rod(c - V(0.0, 0.0, 0.14), c, 0.25, k.trim);
                m.rod(c, c + V(0.0, 0.0, 0.012), 0.21, k.dark);
                ring(m, c + V(0.0, 0.0, 0.02), (X, Y), 0.235, 0.040, HOUSE);
                for i in 0..3 {
                    let d = V(0.20, 0.0, 0.0).yaw(i as f32 * 1.0472 + 2.0 * turn);
                    m.rod(
                        c - d + V(0.0, 0.0, 0.02),
                        c + d + V(0.0, 0.0, 0.02),
                        0.020,
                        white,
                    );
                }
            }
            m.slab(V(0.30, 2.29, 0.12), V(2.05, 0.05, 0.05), k.trim);
            for i in 0..5 {
                let x = 0.42 + i as f32 * 0.40;
                m.slab(V(x, 2.28, 0.18), V(0.22, 0.05, 0.12), GLASS);
            }
            // A square portal stands before it, its lintel in the owner's
            // paint and a strip of light under that.
            for y in [0.66, 2.10] {
                m.taper(
                    V(2.18, y, 0.0),
                    V(0.36, 0.24, 1.02),
                    [0.10, 0.02, 0.02, 0.02],
                    white,
                );
            }
            m.slab(V(2.22, 0.66, 0.80), V(0.32, 1.68, 0.24), HOUSE);
            m.slab(V(2.26, 0.88, 1.04), V(0.22, 1.24, 0.07), k.trim);
            m.slab(V(2.40, 0.90, 0.0), V(0.05, 1.20, 0.80), k.dark);
            m.slab(V(2.42, 0.92, 0.755), V(0.10, 1.16, 0.045), k.light);
            // The lit bay behind: ribs of light down its walls, a work lamp at
            // its back and rails on the floor.
            for y in [0.96, 2.00] {
                m.slab(V(2.445, y, 0.10), V(0.015, 0.05, 0.38), k.light);
            }
            m.slab(V(2.445, 1.22, 0.06), V(0.012, 0.56, 0.30), k.roof);
            m.slab(V(2.45, 1.28, 0.24), V(0.015, 0.44, 0.07), HOUSE);
            for y in [1.30, 1.66] {
                m.ball(
                    V(2.46, y, 0.17),
                    V(0.02, 0.045, 0.045),
                    glow(1.0, 0.97, 0.55),
                );
            }
            for i in 0..4 {
                // The door, drawn half up.
                m.slab(
                    V(2.445, 0.92, 0.50 + 0.063 * i as f32),
                    V(0.02, 1.16, 0.045),
                    k.trim,
                );
            }
            m.slab(V(2.45, 1.05, 0.07), V(0.45, 0.05, 0.02), k.light);
            m.slab(V(2.45, 1.90, 0.07), V(0.45, 0.05, 0.02), k.light);
            drum(m, 0.7, 0.42, 0.28, 0.9);
        }
        Role::Radar => {
            plate(m, 1.0, 1.0, 0.95);
            m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 1.15), 0.42, 0.14, k.wall);
            m.rod(V(1.0, 1.0, 0.30), V(1.0, 1.0, 0.37), 0.37, HOUSE);
            // A white bowl with a glowing focus.
            let d = V(0.65, 0.45, 0.5).yaw(turn).unit();
            let c = V(1.0, 1.0, 1.30);
            m.cone(c, c + d.times(0.30), 0.16, 0.66, white);
            m.cone(
                c + d.times(0.24),
                c + d.times(0.315),
                0.40,
                0.58,
                white.dim(0.80),
            );
            // It hollows toward the middle.
            for (r, l, dim) in [(0.42, 0.325, 0.62), (0.26, 0.335, 0.42)] {
                m.cone(c + d.times(0.28), c + d.times(l), r, r, white.dim(dim));
            }
            m.rod(c, c + d.times(0.72), 0.03, white);
            m.ball(c + d.times(0.72), V(0.08, 0.08, 0.08), k.light);
            m.rod(V(1.0, 1.0, 0.62), V(1.0, 1.0, 0.645), 0.29, k.light);
            m.rod(V(1.0, 1.0, 0.88), V(1.0, 1.0, 0.96), 0.27, k.trim);
            for i in 0..4 {
                let a = i as f32 * 1.5708 + 0.3;
                let c = V(1.0, 1.0, 0.0);
                limb(
                    m,
                    &[c + V(0.62, 0.0, 0.0).yaw(a), c + V(0.22, 0.0, 0.80).yaw(a)],
                    0.05,
                    0.03,
                    white,
                );
            }
            for i in 0..3 {
                // Stays from the rim to the focus.
                let side = d.cross(Z).unit();
                let up = side.cross(d).unit();
                let a = i as f32 * 2.0944 + 1.57;
                let rim = c + d.times(0.30) + side.times(0.64 * a.cos()) + up.times(0.64 * a.sin());
                m.rod(rim, c + d.times(0.72), 0.018, k.trim);
            }
            for (x, y) in [(0.42, 1.35), (1.55, 0.6), (1.40, 1.55)] {
                m.ball(V(x + 0.07, y + 0.07, 0.09), V(0.14, 0.14, 0.15), k.roof);
                m.ball(V(x, y, 0.05), V(0.2, 0.2, 0.22), k.wall);
            }
        }
        Role::Lab => {
            plate(m, 1.0, 1.0, 0.95);
            // A drum of lit floors carries a great telescope in a fork.
            let up = |z: f32| V(1.0, 1.0, z);
            m.cone(up(0.05), up(0.18), 0.74, 0.66, k.trim);
            m.rod(up(0.10), up(0.52), 0.62, k.wall);
            m.rod(
                up(0.24),
                up(0.40),
                0.628,
                GLASS.with(Pattern::Windows(0.14)),
            );
            m.rod(up(0.52), up(0.62), 0.68, HOUSE);
            m.cone(up(0.62), up(0.70), 0.62, 0.50, white);
            m.rod(up(0.70), up(0.78), 0.44, k.trim);
            let side = V(0.45, 0.893, 0.0);
            let d = V(0.70, -0.353, 0.72).unit();
            let c = up(1.22);
            for t in [-1.0, 1.0] {
                limb(
                    m,
                    &[
                        up(0.74) + side.times(0.40 * t),
                        up(1.00) + side.times(0.47 * t),
                        c + side.times(0.42 * t),
                    ],
                    0.095,
                    0.075,
                    white,
                );
                m.rod(
                    c + side.times(0.28 * t),
                    c + side.times(0.52 * t),
                    0.105,
                    k.trim,
                );
            }
            // It nods a little as it follows its star.
            let d = (d + V(0.05, -0.025, 0.0).times(turn.sin())).unit();
            let p = |t: f32| c + d.times(t);
            m.cone(p(-0.52), p(-0.40), 0.16, 0.27, k.trim);
            m.rod(p(-0.42), p(0.10), 0.29, k.roof);
            m.rod(p(-0.10), p(0.04), 0.31, HOUSE);
            m.rod(p(0.10), p(0.62), 0.245, k.wall);
            m.rod(p(0.30), p(0.35), 0.262, k.trim);
            m.cone(p(0.58), p(0.74), 0.265, 0.315, white);
            m.rod(p(0.735), p(0.75), 0.27, k.dark);
            m.rod(p(0.74), p(0.758), 0.20, k.light);
            // The finder rides on its back.
            let b = d.cross(side).unit();
            let b = if b.2 < 0.0 { b.times(-1.0) } else { b };
            m.rod(
                p(-0.05) + b.times(0.36),
                p(0.42) + b.times(0.33),
                0.055,
                k.trim,
            );
        }
        Role::Pad => {
            plate(m, 1.0, 1.0, 0.97);
            m.rod(V(1.0, 1.0, 0.08), V(1.0, 1.0, 0.16), 0.70, white);
            m.rod(V(1.0, 1.0, 0.15), V(1.0, 1.0, 0.165), 0.57, HAZARD);
            m.rod(V(1.0, 1.0, 0.15), V(1.0, 1.0, 0.17), 0.51, k.trim);
            m.slab(V(0.72, 0.95, 0.165), V(0.56, 0.1, 0.01), white);
            m.slab(V(0.72, 0.75, 0.165), V(0.1, 0.5, 0.01), white);
            m.slab(V(1.18, 0.75, 0.165), V(0.1, 0.5, 0.01), white);
            for i in 0..8 {
                let a = i as f32 * 0.7854 + 0.39;
                let p = V(1.0, 1.0, 0.08) + V(0.78, 0.0, 0.0).yaw(a);
                m.taper(
                    p - V(0.05, 0.05, 0.0),
                    V(0.10, 0.10, 0.10),
                    [0.02; 4],
                    if i % 2 == 0 { HOUSE } else { white },
                );
            }
            // A fuel arm, its tank and a service locker.
            m.ball(V(1.72, 0.30, 0.22), V(0.17, 0.17, 0.20), white);
            m.rod(V(1.72, 0.30, 0.18), V(1.72, 0.30, 0.24), 0.18, HOUSE);
            limb(
                m,
                &[
                    V(1.72, 0.30, 0.40),
                    V(1.62, 0.46, 0.56),
                    V(1.42, 0.62, 0.44),
                ],
                0.04,
                0.03,
                k.trim,
            );
            let kit = [mat(0.62, 0.50, 0.18), mat(0.30, 0.34, 0.38)];
            stores(
                m,
                V(0.52, 1.72, 0.08),
                V(0.95, 0.20, 0.0).unit(),
                3,
                0.13,
                kit,
                3,
            );
            stores(
                m,
                V(1.72, 1.30, 0.08),
                V(0.10, -0.95, 0.0).unit(),
                3,
                0.13,
                kit,
                6,
            );
            m.slab(V(0.22, 1.60, 0.05), V(0.20, 0.24, 0.24), white);
            m.slab(V(0.42, 1.64, 0.10), V(0.015, 0.16, 0.12), k.light);
            m.cone(V(0.28, 0.28, 0.0), V(0.28, 0.28, 0.85), 0.13, 0.08, k.wall);
            m.ball(V(0.28, 0.28, 0.98), V(0.24, 0.24, 0.16), GLASS);
            m.rod(V(0.28, 0.28, 0.93), V(0.28, 0.28, 0.99), 0.25, HOUSE);
        }
        Role::Dock => {
            // A horseshoe pier around the slip.
            for i in 0..11 {
                let a = 1.7 + i as f32 * 0.42;
                let p = V(1.5 + 1.12 * a.cos(), 1.5 + 1.12 * a.sin(), 0.0);
                m.rod(p + V(0.0, 0.0, -0.1), p + V(0.0, 0.0, 0.13), 0.33, k.trim);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.15), 0.338, HOUSE);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.18), 0.31, k.floor);
            }
            // Struts hold the ring; lamps mark the mouth of the slip.
            for (x, y) in [(2.40, 0.90), (0.90, 2.40)] {
                let foot = V(x, y, 0.18);
                let to = V(1.5 + (x - 1.5) * 0.74, 1.5 + (y - 1.5) * 0.74, 0.62);
                m.rod(foot, to, 0.075, k.trim);
                m.ball(foot + V(0.0, 0.0, 0.24), V(0.06, 0.06, 0.06), k.light);
            }
            ring(
                m,
                V(1.5, 1.5, 0.95),
                (V(0.7071, -0.7071, 0.0), Z),
                1.02,
                0.07,
                white,
            );
            m.ball(V(1.5, 1.5, 1.96), V(0.13, 0.13, 0.10), HOUSE);
            drum(m, 0.72, 0.72, 0.42, 0.72);
            m.ball(V(2.40, 0.90, 0.18), V(0.22, 0.22, 0.22), HOUSE);
            m.ball(V(0.90, 2.40, 0.18), V(0.22, 0.22, 0.22), HOUSE);
        }
        Role::Depot => {
            plate(m, 1.5, 1.5, 1.42);
            m.rod(V(1.5, 1.5, 0.08), V(1.5, 1.5, 0.12), 0.85, k.trim);
            m.rod(V(1.5, 1.5, 0.10), V(1.5, 1.5, 0.125), 0.70, HAZARD);
            m.rod(V(1.5, 1.5, 0.11), V(1.5, 1.5, 0.13), 0.62, k.floor);
            for i in 0..12 {
                let p = V(1.5, 1.5, 0.12) + V(0.92, 0.0, 0.0).yaw(i as f32 * 0.5236);
                m.slab(
                    p - V(0.05, 0.05, 0.0),
                    V(0.10, 0.10, 0.035),
                    if i % 3 == 0 { HOUSE } else { white },
                );
            }
            // A control pod and a rack of spare plates.
            drum(m, 0.52, 0.62, 0.24, 0.40);
            let kit = [mat(0.62, 0.50, 0.18), mat(0.30, 0.34, 0.38)];
            stores(
                m,
                V(0.36, 2.05, 0.09),
                V(0.55, 0.60, 0.0).unit(),
                5,
                0.17,
                kit,
                5,
            );
            stores(m, V(2.35, 2.35, 0.09), V(0.6, -0.8, 0.0), 3, 0.17, kit, 8);
            for i in 0..4 {
                let x = 2.05 + 0.09 * i as f32;
                m.slab(
                    V(x, 0.45, 0.06),
                    V(0.045, 0.30, 0.34),
                    if i == 1 { HOUSE } else { white },
                );
            }
            // Three mending arms bowed over the pad.
            for i in 0..3 {
                let a = i as f32 * 2.0944 + 0.5;
                let b = a + 0.25 * turn.sin();
                let c = V(1.5, 1.5, 0.0);
                limb(
                    m,
                    &[
                        c + V(1.15, 0.0, 0.0).yaw(a),
                        c + V(1.10, 0.0, 0.85).yaw(a),
                        c + V(0.55, 0.0, 1.15).yaw(b),
                    ],
                    0.12,
                    0.05,
                    white,
                );
                m.ball(c + V(0.52, 0.0, 1.10).yaw(b), V(0.07, 0.07, 0.09), k.light);
                m.ball(c + V(1.15, 0.0, 0.05).yaw(a), V(0.2, 0.2, 0.16), HOUSE);
            }
        }
        Role::Gun | Role::Flak => {
            if role == Role::Gun {
                // A round plinth in petals.
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.12), 0.46, 0.40, k.floor);
                m.rod(V(0.5, 0.5, 0.10), V(0.5, 0.5, 0.17), 0.36, HOUSE);
                m.cone(V(0.5, 0.5, 0.12), V(0.5, 0.5, 0.40), 0.30, 0.20, white);
                m.rod(V(0.5, 0.5, 0.24), V(0.5, 0.5, 0.265), 0.27, k.light);
                for i in 0..6 {
                    let p = V(0.5, 0.5, 0.0) + V(0.36, 0.0, 0.08).yaw(i as f32 * 1.0472);
                    m.taper(
                        p - V(0.06, 0.06, 0.0),
                        V(0.12, 0.12, 0.13),
                        [0.03; 4],
                        white,
                    );
                }
            } else {
                // An open tripod with a magazine drum at each foot.
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.05), 0.30, 0.26, k.floor);
                for i in 0..3 {
                    let a = i as f32 * 2.0944 + 0.785;
                    let c = V(0.5, 0.5, 0.0);
                    let p = c + V(0.40, 0.0, 0.0).yaw(a);
                    m.rod(p, p + V(0.0, 0.0, 0.26), 0.115, white);
                    m.rod(p + V(0.0, 0.0, 0.13), p + V(0.0, 0.0, 0.19), 0.125, HOUSE);
                    m.ball(p + V(0.0, 0.0, 0.27), V(0.075, 0.075, 0.05), k.light);
                    limb(
                        m,
                        &[p + V(0.0, 0.0, 0.16), c + V(0.0, 0.0, 0.38)],
                        0.05,
                        0.05,
                        k.trim,
                    );
                }
                m.rod(V(0.5, 0.5, 0.32), V(0.5, 0.5, 0.41), 0.17, white);
            }
        }
        Role::Heavy => {
            m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.14), 0.46, 0.40, k.floor);
            m.cone(V(0.5, 0.5, 0.14), V(0.5, 0.5, 1.15), 0.20, 0.07, white);
            m.rod(V(0.5, 0.5, 0.40), V(0.5, 0.5, 0.48), 0.20, HOUSE);
            m.ball(V(0.5, 0.5, 1.40), V(0.17, 0.17, 0.26), k.light);
            ring(m, V(0.5, 0.5, 1.40), (X, Y), 0.32, 0.04, white);
            ring(m, V(0.5, 0.5, 1.22), (X, Y), 0.22, 0.03, HOUSE);
        }
        Role::Strike => {
            plate(m, 1.0, 1.0, 0.96);
            for i in 0..3 {
                let a = i as f32 * 2.0944 + 0.4;
                let c = V(1.0, 1.0, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.72, 0.0, 0.0).yaw(a),
                        c + V(0.78, 0.0, 0.9).yaw(a),
                        c + V(0.55, 0.0, 1.5).yaw(a),
                    ],
                    0.10,
                    0.06,
                    white,
                );
            }
            m.rod(V(1.0, 1.0, 1.48), V(1.0, 1.0, 1.56), 0.60, HOUSE);
            m.ball(V(1.0, 1.0, 1.56), V(0.50, 0.50, 0.20), GLASS);
            for i in 0..6 {
                let p = V(1.0, 1.0, 0.0) + V(0.52, 0.0, 0.0).yaw(i as f32 * 1.0472 + 0.9);
                m.taper(
                    p - V(0.07, 0.07, 0.0),
                    V(0.14, 0.14, 0.26),
                    [0.03; 4],
                    if i % 2 == 0 { k.trim } else { white },
                );
            }
            for i in 0..8 {
                let a = i as f32 * 0.7854;
                m.rod(
                    V(1.0, 1.0, 1.57) + V(0.12, 0.0, 0.18).yaw(a),
                    V(1.0, 1.0, 1.57) + V(0.55, 0.0, 0.0).yaw(a),
                    0.018,
                    white,
                );
            }
            m.cone(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.5), 0.34, 0.16, k.wall);
            m.cone(V(1.0, 1.0, 0.5), V(1.0, 1.0, 1.45), 0.05, 0.12, k.light);
        }
        Role::Support => {
            plate(m, 1.0, 1.0, 0.96);
            m.taper(V(0.45, 0.45, 0.05), V(1.1, 1.1, 0.22), [0.12; 4], k.wall);
            m.taper(V(0.58, 0.58, 0.27), V(0.84, 0.84, 0.10), [0.10; 4], k.trim);
            m.slab(V(0.43, 0.43, 0.10), V(1.14, 1.14, 0.03), HOUSE);
            for (x, y) in [(0.36, 1.0), (1.0, 0.36), (1.64, 1.0), (1.0, 1.64)] {
                m.taper(
                    V(x - 0.10, y - 0.10, 0.05),
                    V(0.20, 0.20, 0.30),
                    [0.05; 4],
                    white,
                );
                m.ball(V(x, y, 0.36), V(0.05, 0.05, 0.05), k.light);
            }
            ring(
                m,
                V(1.0, 1.0, 1.0),
                (V(0.7071, -0.7071, 0.0), Z),
                0.72,
                0.10,
                white,
            );
            ring(
                m,
                V(1.0, 1.0, 1.0),
                (V(0.7071, -0.7071, 0.0), Z),
                0.58,
                0.05,
                k.light,
            );
            for a in [0.8f32, 2.35, 3.95, 5.5] {
                let r = 0.72;
                let p = V(
                    1.0 + 0.7071 * r * a.cos(),
                    1.0 - 0.7071 * r * a.cos(),
                    1.0 + r * a.sin(),
                );
                m.ball(p, V(0.15, 0.15, 0.15), HOUSE);
            }
        }
        Role::Mint => {
            plate(m, 1.0, 1.0, 0.95);
            // A crystal grown under glass.
            m.rod(V(0.95, 0.95, 0.05), V(0.95, 0.95, 0.40), 0.55, k.wall);
            m.rod(V(0.95, 0.95, 0.28), V(0.95, 0.95, 0.35), 0.565, HOUSE);
            crystals(m, V(0.95, 0.95, 0.40), 0.62, ORE, 9);
            for i in 0..4 {
                let a = i as f32 * 1.5708 + 0.4;
                let c = V(0.95, 0.95, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.55, 0.0, 0.4).yaw(a),
                        c + V(0.5, 0.0, 1.0).yaw(a),
                        c + V(0.0, 0.0, 1.42),
                    ],
                    0.04,
                    0.03,
                    white,
                );
            }
            m.ball(V(0.95, 0.95, 1.45), V(0.08, 0.08, 0.08), k.light);
            m.rod(V(0.95, 0.95, 0.10), V(0.95, 0.95, 0.15), 0.60, k.trim);
            m.rod(V(0.95, 0.95, 0.40), V(0.95, 0.95, 0.44), 0.58, white);
            limb(
                m,
                &[
                    V(1.62, 1.05, 0.28),
                    V(1.42, 1.42, 0.34),
                    V(1.05, 1.62, 0.28),
                ],
                0.045,
                0.045,
                k.trim,
            );
            for (x, y) in [(1.62, 1.05), (1.05, 1.62)] {
                m.rod(V(x, y, 0.12), V(x, y, 0.16), 0.18, HOUSE);
                m.ball(V(x, y, 0.1), V(0.17, 0.17, 0.2), white);
            }
        }
    }
}

/// The Kiln Combine: square plots, brick, black iron, sawtooth roofs, a
/// chimney on everything and fire behind every opening.
fn kiln(m: &mut Model, role: Role, turn: f32) {
    let k = Style::Kiln.look();
    let (w, h) = role.size();
    let (w, h) = (w as f32, h as f32);
    let iron = mat(0.20, 0.20, 0.21).metal(0.6);
    let plot = |m: &mut Model| {
        m.slab(V(0.05, 0.05, 0.0), V(w - 0.1, h - 0.1, 0.05), k.floor);
        for (x, y) in [
            (0.05, 0.05),
            (w - 0.17, 0.05),
            (0.05, h - 0.17),
            (w - 0.17, h - 0.17),
        ] {
            m.slab(V(x, y, 0.0), V(0.12, 0.12, 0.16), iron);
        }
    };
    let panes = k.light.with(Pattern::Panels(0.17));
    let chimney = |m: &mut Model, x: f32, y: f32, r: f32, h: f32| {
        m.slab(
            V(x - r * 1.2, y - r * 1.2, 0.0),
            V(r * 2.4, r * 2.4, h * 0.24),
            k.wall,
        );
        m.cone(V(x, y, h * 0.2), V(x, y, h), r, r * 0.66, k.wall);
        m.rod(V(x, y, h * 0.60), V(x, y, h * 0.66), r * 0.90, iron);
        m.rod(V(x, y, h * 0.94), V(x, y, h * 1.01), r * 0.82, iron);
        m.rod(V(x, y, h * 1.0), V(x, y, h * 1.02), r * 0.55, k.dark);
        m.rod(V(x, y, h * 1.01), V(x, y, h * 1.025), r * 0.26, k.light);
        m.vent(V(x, y, h * 1.03), (r / 0.24).clamp(0.6, 1.1));
    };
    // A brick shed under a sawtooth roof, its glazing glowing.
    let shed = |m: &mut Model, at: V, s: V, teeth: i32, painted: bool| {
        m.slab(at, s, k.wall);
        let n = (s.0 / 0.5) as i32;
        for i in 0..=n {
            let u = at.0 + (s.0 - 0.07) * i as f32 / n.max(1) as f32;
            m.slab(V(u, at.1 + s.1, at.2), V(0.07, 0.05, s.2), iron);
        }
        let d = s.0 / teeth as f32;
        for i in 0..teeth {
            let p = V(at.0 + i as f32 * d, at.1 - 0.03, at.2 + s.2);
            m.taper(
                p,
                V(d, s.1 + 0.06, 0.34),
                [d * 0.95, 0.0, 0.0, 0.0],
                if painted && i == 0 { HOUSE } else { k.roof },
            );
            m.slab(
                V(p.0 + d - 0.012, p.1 + 0.08, p.2 + 0.08),
                V(0.02, s.1 - 0.10, 0.15),
                panes,
            );
            // Panes in iron bars, one in four broken or boarded up.
            let bars = (s.1 / 0.17) as i32;
            for j in 0..=bars {
                let y = p.1 + 0.08 + (s.1 - 0.10) * j as f32 / bars as f32;
                m.slab(
                    V(p.0 + d - 0.02, y - 0.016, p.2 + 0.06),
                    V(0.05, 0.032, 0.20),
                    iron,
                );
                if j < bars && crate::solid::noise(i, j / 2, 31) < 0.34 {
                    m.slab(
                        V(p.0 + d - 0.018, y, p.2 + 0.08),
                        V(0.035, 0.17, 0.15),
                        k.dark,
                    );
                }
            }
        }
    };
    let furnace = |m: &mut Model, x: f32, y: f32, w: f32, h: f32| {
        m.slab(V(x - 0.05, y - 0.03, 0.0), V(w + 0.1, 0.08, h + 0.08), iron);
        // Iron doors stand a hand's breadth open on the fire.
        m.slab(V(x, y, 0.05), V(w, 0.06, h - 0.05), k.dark);
        m.slab(
            V(x + w * 0.42, y + 0.02, 0.05),
            V(w * 0.16, 0.05, h * 0.72),
            k.light,
        );
        m.slab(V(x, y + 0.02, h * 0.80), V(w, 0.05, h * 0.12), panes);
        for i in 1..3 {
            m.slab(
                V(x + w * i as f32 / 3.0 - 0.015, y + 0.03, 0.05),
                V(0.03, 0.04, h - 0.05),
                iron,
            );
        }
    };
    let girder = |m: &mut Model, a: V, b: V| {
        m.rod(a, b, 0.045, iron);
        let up = V(0.0, 0.0, 0.15);
        m.rod(a + up, b + up, 0.03, iron);
        for i in 0..6 {
            let p = |t: f32| a + (b - a).times(t / 6.0);
            m.rod(p(i as f32), p(i as f32 + 0.5) + up, 0.02, iron);
            m.rod(p(i as f32 + 0.5) + up, p(i as f32 + 1.0), 0.02, iron);
        }
    };
    match role {
        Role::Yard => {
            plot(m);
            shed(m, V(0.2, 0.2, 0.05), V(1.7, 1.45, 0.85), 3, true);
            chimney(m, 2.35, 0.5, 0.26, 2.05);
            // A travelling crane on trestles over the works.
            for (x, y) in [(0.25, 2.75), (2.75, 2.75), (0.25, 1.95), (2.75, 1.95)] {
                m.rod(
                    V(x, y, 0.0),
                    V(x, if y > 2.0 { y - 0.35 } else { y + 0.35 }, 1.2),
                    0.05,
                    iron,
                );
            }
            girder(m, V(0.2, 2.36, 1.2), V(2.8, 2.36, 1.2));
            let x = 1.5 + 0.8 * turn.sin();
            m.slab(V(x - 0.17, 2.2, 1.12), V(0.34, 0.32, 0.26), HOUSE);
            m.rod(V(x, 2.36, 0.55), V(x, 2.36, 1.12), 0.015, iron);
            m.slab(V(x - 0.2, 2.26, 0.42), V(0.4, 0.2, 0.14), k.roof);
            furnace(m, 0.75, 1.67, 0.5, 0.5);
            heap(m, V(2.4, 1.35, 0.05), 0.3, 0.3, COAL);
        }
        Role::Power => {
            plot(m);
            // Two great boilers lie on brick cradles over their fires.
            m.slab(V(0.2, 0.85, 0.05), V(1.55, 0.88, 0.34), k.wall);
            for (i, x) in [0.58, 1.36].into_iter().enumerate() {
                let q = |y: f32| V(x, y, 0.62);
                m.rod(q(0.78), q(1.72), 0.33, iron.with(Pattern::Hull(0.22)));
                for y in [0.86, 1.60] {
                    m.rod(q(y), q(y + 0.07), 0.35, k.roof);
                }
                if i == 0 {
                    m.rod(q(1.10), q(1.40), 0.345, HOUSE);
                } else {
                    m.rod(q(1.20), q(1.30), 0.345, HOUSE);
                }
                m.ball(q(1.72), V(0.31, 0.10, 0.31), iron);
                m.rod(q(1.78), q(1.83), 0.17, k.roof);
                m.rod(q(1.82), q(1.845), 0.11, k.light);
                m.rod(V(x, 1.0, 0.90), V(x, 1.0, 1.08), 0.075, k.trim);
                limb(
                    m,
                    &[V(x, 1.0, 1.06), V(x, 0.72, 1.16), V(x, 0.50, 1.05)],
                    0.060,
                    0.060,
                    k.trim,
                );
            }
            chimney(m, 0.5, 0.45, 0.27, 1.95);
            chimney(m, 1.35, 0.45, 0.27, 1.95);
            furnace(m, 0.41, 1.72, 0.34, 0.26);
            furnace(m, 1.19, 1.72, 0.34, 0.26);
        }
        Role::Refinery => {
            plot(m);
            // A blast furnace fed by an ore conveyor.
            m.cone(V(0.85, 0.85, 0.0), V(0.85, 0.85, 0.55), 0.62, 0.52, k.wall);
            m.cone(
                V(0.85, 0.85, 0.55),
                V(0.85, 0.85, 1.45),
                0.52,
                0.30,
                iron.with(Pattern::Ribs(0.14)),
            );
            m.rod(V(0.85, 0.85, 0.52), V(0.85, 0.85, 0.60), 0.56, HOUSE);
            m.rod(V(0.85, 0.85, 1.42), V(0.85, 0.85, 1.50), 0.34, iron);
            m.rod(V(0.85, 0.85, 1.50), V(0.85, 0.85, 1.51), 0.24, k.light);
            furnace(m, 0.65, 1.42, 0.36, 0.34);
            m.slab(V(1.75, 0.95, 0.05), V(1.15, 1.05, 0.05), HAZARD);
            m.slab(V(1.83, 1.03, 0.06), V(0.99, 0.89, 0.06), iron);
            girder(m, V(2.1, 0.9, 0.25), V(1.0, 0.85, 1.42));
            m.taper(
                V(1.95, 0.35, 0.05),
                V(0.75, 0.55, 0.4),
                [-0.1, -0.1, -0.1, -0.1],
                HOUSE,
            );
            heap(m, V(2.3, 0.62, 0.42), 0.26, 0.18, ORE);
            shed(m, V(0.2, 1.95, 0.05), V(1.35, 0.75, 0.55), 2, false);
            chimney(m, 1.9, 2.45, 0.2, 1.35);
        }
        Role::Barracks => {
            plot(m);
            // The shift house: a gabled brick hall with a furnace door, clocking
            // posts under an iron gate, and a drill yard of scorched plate.
            m.slab(V(0.18, 0.16, 0.05), V(1.62, 0.86, 0.62), k.wall);
            // A steep gable with a painted ridge and a bell turret.
            m.taper(
                V(0.13, 0.10, 0.67),
                V(1.72, 0.98, 0.50),
                [0.0, 0.0, 0.47, 0.47],
                k.roof.with(Pattern::Ribs(0.12)),
            );
            m.rod(V(0.11, 0.59, 1.17), V(1.87, 0.59, 1.17), 0.06, HOUSE);
            m.slab(V(1.30, 0.42, 0.90), V(0.34, 0.34, 0.46), k.wall);
            m.slab(V(1.36, 0.74, 1.12), V(0.22, 0.04, 0.18), panes);
            m.slab(V(1.62, 0.48, 1.12), V(0.04, 0.22, 0.18), panes);
            m.taper(
                V(1.25, 0.37, 1.36),
                V(0.44, 0.44, 0.34),
                [0.21, 0.21, 0.21, 0.21],
                HOUSE,
            );
            furnace(m, 0.72, 1.03, 0.52, 0.50);
            m.slab(V(0.28, 1.02, 0.26), V(0.26, 0.04, 0.18), panes);
            m.slab(V(1.42, 1.02, 0.26), V(0.26, 0.04, 0.18), panes);
            chimney(m, 0.34, 1.34, 0.15, 1.45);
            m.slab(
                V(0.62, 1.16, 0.05),
                V(1.14, 0.64, 0.03),
                iron.with(Pattern::Panels(0.16)),
            );
            m.slab(V(0.62, 1.16, 0.075), V(1.14, 0.06, 0.015), HAZARD);
            for x in [0.66, 1.72] {
                m.rod(V(x, 1.82, 0.0), V(x, 1.82, 0.74), 0.045, iron);
                m.ball(V(x, 1.82, 0.80), V(0.065, 0.065, 0.065), k.light);
            }
            m.slab(V(0.66, 1.79, 0.58), V(1.06, 0.06, 0.14), HOUSE);
            // Lockers and a stack of bunks.
            for i in 0..3 {
                m.slab(
                    V(1.56, 1.26 + 0.14 * i as f32, 0.07),
                    V(0.16, 0.12, 0.26),
                    k.roof,
                );
            }
        }
        Role::Factory => {
            plot(m);
            shed(m, V(0.15, 0.6, 0.05), V(2.35, 1.9, 0.95), 4, true);
            chimney(m, 0.5, 0.33, 0.21, 2.1);
            chimney(m, 1.2, 0.33, 0.21, 1.8);
            m.slab(V(2.46, 0.95, 0.0), V(0.10, 1.2, 0.85), iron);
            m.slab(V(2.52, 1.05, 0.0), V(0.06, 1.0, 0.70), k.dark);
            m.slab(V(2.53, 1.0, 0.72), V(0.07, 1.1, 0.10), HAZARD);
            // Fire deep in the hall, and iron columns black before it.
            m.slab(V(2.575, 1.12, 0.06), V(0.012, 0.86, 0.30), k.light);
            for y in [1.24, 1.50, 1.76] {
                m.slab(V(2.585, y, 0.0), V(0.02, 0.09, 0.72), iron);
            }
            m.slab(V(2.585, 1.10, 0.36), V(0.02, 0.90, 0.07), iron);
            m.slab(V(2.55, 1.10, 0.05), V(0.38, 0.06, 0.03), iron);
            m.slab(V(2.55, 1.94, 0.05), V(0.38, 0.06, 0.03), iron);
            furnace(m, 0.45, 2.52, 0.4, 0.42);
            furnace(m, 1.45, 2.52, 0.4, 0.42);
        }
        Role::Radar => {
            plot(m);
            shed(m, V(0.2, 0.95, 0.05), V(0.85, 0.75, 0.5), 1, false);
            // A lattice mast with a turning slotted array.
            for (x, y) in [(1.0, 0.35), (1.7, 0.35), (1.0, 1.05), (1.7, 1.05)] {
                m.rod(
                    V(x, y, 0.0),
                    V(1.35 + (x - 1.35) * 0.3, 0.7 + (y - 0.7) * 0.3, 1.45),
                    0.035,
                    iron,
                );
            }
            for i in 0..3 {
                let z = 0.35 + i as f32 * 0.38;
                let r = 0.33 - z * 0.15;
                m.slab(V(1.35 - r, 0.7 - r, z), V(r * 2.0, r * 2.0, 0.03), iron);
            }
            let c = V(1.35, 0.7, 1.62);
            m.rod(V(1.35, 0.7, 1.4), c, 0.08, iron);
            let u = V(0.78, 0.0, 0.0).yaw(turn);
            for z in [-0.12, 0.0, 0.12, 0.24] {
                m.rod(c - u + V(0.0, 0.0, z), c + u + V(0.0, 0.0, z), 0.035, HOUSE);
            }
            for t in [-1.0, -0.5, 0.0, 0.5, 1.0] {
                m.rod(
                    c + u.times(t) + V(0.0, 0.0, -0.14),
                    c + u.times(t) + V(0.0, 0.0, 0.26),
                    0.03,
                    iron,
                );
            }
            chimney(m, 0.45, 0.5, 0.15, 1.05);
            furnace(m, 0.45, 1.72, 0.34, 0.32);
        }
        Role::Lab => {
            plot(m);
            // A foundry hall with a crucible sunk in its roof.
            m.slab(V(0.2, 0.2, 0.05), V(1.6, 1.6, 0.5), k.wall);
            m.taper(V(0.2, 0.2, 0.55), V(1.6, 1.6, 0.45), [0.3; 4], k.roof);
            m.rod(V(1.0, 1.0, 0.9), V(1.0, 1.0, 1.16), 0.46, iron);
            m.rod(V(1.0, 1.0, 1.05), V(1.0, 1.0, 1.12), 0.48, HOUSE);
            m.rod(V(1.0, 1.0, 1.15), V(1.0, 1.0, 1.17), 0.37, k.light);
            // A draughtsman's dividers as tall as a house stand over it.
            let top = V(1.0, 1.0, 2.05);
            for s in [-1.0, 1.0] {
                let foot = V(1.0 + 0.78 * s, 1.0 - 0.78 * s, 0.10);
                let knee = top + (foot - top).times(0.62);
                m.cone(top, knee, 0.085, 0.105, k.trim);
                m.rod(
                    knee - (foot - top).times(0.05),
                    knee + (foot - top).times(0.03),
                    0.135,
                    HOUSE,
                );
                m.cone(knee, foot, 0.070, 0.022, mat(0.62, 0.62, 0.62).metal(0.9));
            }
            let across = V(1.0, -1.0, 0.0).times(0.36);
            let mid = V(1.0, 1.0, 1.16);
            m.rod(
                mid - across + V(0.0, 0.0, 0.10),
                mid + across + V(0.0, 0.0, 0.10),
                0.032,
                iron,
            );
            m.rod(
                top - V(0.13, 0.13, 0.0),
                top + V(0.13, 0.13, 0.0),
                0.185,
                HOUSE,
            );
            m.rod(
                top + V(0.12, 0.12, 0.0),
                top + V(0.16, 0.16, 0.0),
                0.095,
                k.trim,
            );
            m.rod(top, top + V(0.0, 0.0, 0.34), 0.055, k.trim);
            furnace(m, 0.8, 1.82, 0.4, 0.4);
        }
        Role::Pad => {
            plot(m);
            m.slab(
                V(0.35, 0.35, 0.05),
                V(1.55, 1.55, 0.14),
                iron.with(Pattern::Panels(0.22)),
            );
            m.slab(V(0.35, 0.35, 0.18), V(1.55, 1.55, 0.02), HAZARD);
            m.slab(
                V(0.46, 0.46, 0.18),
                V(1.33, 1.33, 0.03),
                iron.with(Pattern::Panels(0.22)),
            );
            for i in 0..3 {
                m.taper(
                    V(0.8 + i as f32 * 0.22, 0.85, 0.205),
                    V(0.2, 0.55, 0.012),
                    [0.0, 0.0, 0.0, 0.0],
                    HOUSE,
                );
            }
            // Fuel and bombs along the edges, and a stove-pipe by the cabin.
            let kit = [mat(0.46, 0.17, 0.10), soft(0.40, 0.28, 0.16)];
            stores(m, V(0.62, 0.20, 0.05), V(1.0, 0.0, 0.0), 6, 0.15, kit, 4);
            stores(m, V(0.18, 0.72, 0.05), V(0.0, 1.0, 0.0), 6, 0.15, kit, 7);
            m.rod(V(0.46, 0.12, 0.0), V(0.46, 0.12, 1.42), 0.045, iron);
            m.rod(V(0.46, 0.12, 1.36), V(0.46, 0.12, 1.42), 0.065, k.dark);
            // A control cabin on stilts and a fuel tank.
            for (x, y) in [(0.14, 0.14), (0.44, 0.14), (0.14, 0.44)] {
                m.rod(V(x, y, 0.0), V(x, y, 0.8), 0.03, iron);
            }
            m.slab(V(0.08, 0.08, 0.8), V(0.44, 0.44, 0.24), k.wall);
            m.slab(V(0.10, 0.5, 0.86), V(0.4, 0.03, 0.12), panes);
            m.wedge(V(0.05, 0.05, 1.04), V(0.5, 0.5, 0.16), 0.0, 0.25, k.roof);
        }
        Role::Dock => {
            // Timber and iron piers, a slipway and a hammerhead crane.
            for (at, s) in [
                (V(0.03, 0.03, -0.08), V(2.94, 0.85, 0.28)),
                (V(0.03, 0.88, -0.08), V(0.62, 2.05, 0.28)),
            ] {
                m.slab(at, s, mat(0.40, 0.30, 0.22).with(Pattern::Ribs(0.12)));
            }
            for i in 0..5 {
                m.rod(
                    V(0.62, 1.0 + i as f32 * 0.45, -0.1),
                    V(0.62, 1.0 + i as f32 * 0.45, 0.32),
                    0.05,
                    iron,
                );
            }
            shed(m, V(0.15, 0.12, 0.20), V(1.5, 0.62, 0.62), 3, true);
            chimney(m, 2.0, 0.42, 0.17, 1.5);
            for (x, y) in [(2.3, 0.2), (2.75, 0.2), (2.3, 0.7), (2.75, 0.7)] {
                m.rod(
                    V(x, y, 0.15),
                    V(2.52 + (x - 2.52) * 0.4, 0.45 + (y - 0.45) * 0.4, 1.45),
                    0.04,
                    iron,
                );
            }
            let c = V(2.52, 0.45, 1.5);
            // The arm turns on a drum that the four legs carry.
            m.rod(c - V(0.0, 0.0, 0.16), c - V(0.0, 0.0, 0.03), 0.21, iron);
            m.rod(c - V(0.0, 0.0, 0.12), c - V(0.0, 0.0, 0.07), 0.225, HOUSE);
            let u = V(0.0, 1.0, 0.0).yaw(0.35 * turn.sin() + 0.25);
            girder(m, c - u.times(0.45), c + u.times(1.6));
            m.slab(
                c - u.times(0.45) + V(-0.13, -0.13, -0.08),
                V(0.26, 0.26, 0.26),
                HOUSE,
            );
            // The hook is drawn up close under the arm.
            let e = c + u.times(1.4);
            m.rod(V(e.0, e.1, 1.24), e, 0.030, iron);
            m.slab(V(e.0 - 0.10, e.1 - 0.10, 1.10), V(0.20, 0.20, 0.16), HOUSE);
        }
        Role::Depot => {
            plot(m);
            // An inspection pit between rails under a gantry.
            m.slab(V(0.45, 0.75, 0.05), V(2.1, 1.5, 0.08), iron);
            m.slab(V(0.45, 0.75, 0.12), V(2.1, 0.12, 0.02), HAZARD);
            m.slab(V(0.45, 2.13, 0.12), V(2.1, 0.12, 0.02), HAZARD);
            m.slab(V(0.7, 1.25, 0.12), V(1.6, 0.5, 0.015), k.dark);
            m.slab(V(0.75, 1.45, 0.13), V(1.5, 0.1, 0.01), k.light);
            for y in [0.6, 2.4] {
                for x in [1.05, 1.95] {
                    m.rod(V(x, y, 0.0), V(1.5 + (x - 1.5) * 0.35, y, 1.35), 0.05, iron);
                }
            }
            girder(m, V(1.5, 0.55, 1.35), V(1.5, 2.45, 1.35));
            let y = 1.5 + 0.55 * turn.sin();
            m.slab(V(1.32, y - 0.15, 1.24), V(0.36, 0.3, 0.26), HOUSE);
            m.rod(V(1.5, y, 0.75), V(1.5, y, 1.25), 0.03, iron);
            m.ball(V(1.5, y, 0.72), V(0.07, 0.07, 0.07), k.light);
            shed(m, V(0.15, 0.1, 0.05), V(0.85, 0.42, 0.5), 1, false);
            let kit = [mat(0.46, 0.17, 0.10), soft(0.40, 0.28, 0.16)];
            stores(m, V(1.30, 0.22, 0.05), V(1.0, 0.0, 0.0), 4, 0.17, kit, 9);
            stores(m, V(0.22, 0.85, 0.05), V(0.0, 1.0, 0.0), 6, 0.18, kit, 12);
            stores(m, V(2.78, 1.0, 0.05), V(0.0, 1.0, 0.0), 6, 0.16, kit, 15);
            heap(m, V(2.55, 0.4, 0.05), 0.22, 0.2, mat(0.38, 0.24, 0.17));
        }
        Role::Gun | Role::Flak => {
            if role == Role::Gun {
                m.taper(V(0.06, 0.06, 0.0), V(0.88, 0.88, 0.30), [0.12; 4], k.wall);
                m.slab(V(0.16, 0.16, 0.30), V(0.68, 0.68, 0.05), iron);
                for (x, y) in [(0.06, 0.06), (0.78, 0.06), (0.06, 0.78), (0.78, 0.78)] {
                    m.slab(V(x, y, 0.0), V(0.16, 0.16, 0.34), HOUSE);
                }
            } else {
                // The flak stands on the round lid of an old boiler, banded
                // and bolted, with its firebox below.
                let c = |z: f32| V(0.5, 0.5, z);
                m.cone(c(0.0), c(0.30), 0.46, 0.40, iron);
                m.rod(c(0.05), c(0.11), 0.47, k.trim);
                m.rod(c(0.20), c(0.29), 0.44, HOUSE);
                m.rod(c(0.29), c(0.35), 0.40, k.trim);
                for i in 0..10 {
                    let a = i as f32 * 0.6283;
                    m.ball(
                        c(0.355) + V(0.35 * a.cos(), 0.35 * a.sin(), 0.0),
                        V(0.03, 0.03, 0.02),
                        iron.dim(1.5),
                    );
                }
            }
            // Sandbags in two courses, a brazier and the ready ammunition.
            let sack = soft(0.52, 0.44, 0.29);
            for i in 0..5 {
                for (z, off) in [(0.05, 0.0), (0.13, 0.07)] {
                    let u = 0.12 + 0.15 * i as f32 + off;
                    m.ball(V(0.97, u, z), V(0.055, 0.085, 0.045), sack);
                    m.ball(V(u, 0.97, z), V(0.085, 0.055, 0.045), sack);
                }
            }
            for x in [0.30, 0.42, 0.54, 0.66] {
                m.rod(V(x, 0.90, 0.16), V(x, 0.90, 0.34), 0.040, k.trim);
                m.cone(
                    V(x, 0.90, 0.34),
                    V(x, 0.90, 0.44),
                    0.040,
                    0.006,
                    if role == Role::Flak {
                        HOUSE
                    } else {
                        mat(0.60, 0.46, 0.20)
                    },
                );
            }
            m.slab(V(0.86, 0.36, 0.14), V(0.06, 0.28, 0.12), k.light);
            if role == Role::Flak {
                m.slab(V(0.2, 0.93, 0.05), V(0.6, 0.05, 0.10), HOUSE);
            }
        }
        Role::Heavy => {
            m.slab(V(0.08, 0.08, 0.0), V(0.84, 0.84, 0.22), k.wall);
            for (x, y) in [(0.16, 0.16), (0.76, 0.16), (0.16, 0.76), (0.76, 0.76)] {
                m.cone(
                    V(x + 0.04, y + 0.04, 0.2),
                    V(0.5, 0.5, 1.35),
                    0.055,
                    0.035,
                    iron,
                );
            }
            for i in 0..4 {
                let z = 0.42 + i as f32 * 0.2;
                m.rod(
                    V(0.5, 0.5, z),
                    V(0.5, 0.5, z + 0.09),
                    0.27 - i as f32 * 0.045,
                    HOUSE,
                );
            }
            m.rod(V(0.5, 0.5, 1.28), V(0.5, 0.5, 1.36), 0.24, iron);
            m.ball(V(0.5, 0.5, 1.46), V(0.13, 0.13, 0.13), k.light);
        }
        Role::Strike => {
            plot(m);
            m.cone(V(1.05, 1.05, 0.0), V(1.05, 1.05, 0.40), 0.82, 0.66, k.wall);
            m.rod(V(1.05, 1.05, 0.38), V(1.05, 1.05, 0.46), 0.70, iron);
            m.rod(V(1.05, 1.05, 0.45), V(1.05, 1.05, 0.47), 0.54, k.light);
            m.rod(
                V(1.05, 1.05, 0.3),
                V(1.05, 1.05, 1.35),
                0.27,
                mat(0.33, 0.32, 0.33).with(Pattern::Panels(0.17)),
            );
            // A black iron shell with a riveted belt, warning stripes and a
            // painted nose.
            m.cone(V(1.05, 1.05, 1.35), V(1.05, 1.05, 1.62), 0.27, 0.16, HOUSE);
            m.cone(V(1.05, 1.05, 1.62), V(1.05, 1.05, 1.86), 0.16, 0.02, iron);
            m.rod(
                V(1.05, 1.05, 1.12),
                V(1.05, 1.05, 1.24),
                0.285,
                mat(0.95, 0.70, 0.12).with(Pattern::Hazard(0.16)),
            );
            for z in [0.62, 0.92, 1.34] {
                m.rod(V(1.05, 1.05, z), V(1.05, 1.05, z + 0.05), 0.295, iron);
            }
            for i in 0..4 {
                let a = i as f32 * 1.5708 + 0.785;
                let c = V(1.05, 1.05, 0.0);
                m.cone(
                    c + V(0.44, 0.0, 0.46).yaw(a),
                    c + V(0.22, 0.0, 0.98).yaw(a),
                    0.09,
                    0.03,
                    mat(0.55, 0.26, 0.14),
                );
            }
            m.vent(V(0.55, 1.45, 0.5), 0.9);
            m.vent(V(1.45, 0.55, 0.5), 0.9);
            for (x, y) in [(0.3, 0.55), (0.55, 0.3)] {
                m.rod(V(x, y, 0.0), V(x, y, 1.75), 0.04, iron);
            }
            for i in 0..5 {
                let z = 0.3 + i as f32 * 0.33;
                m.rod(V(0.3, 0.55, z), V(0.55, 0.3, z + 0.16), 0.025, iron);
            }
            m.rod(V(0.42, 0.42, 1.25), V(0.95, 0.95, 1.25), 0.04, iron);
        }
        Role::Support => {
            plot(m);
            // Four field coils around an anvil.
            for (x, y) in [(0.42, 0.42), (1.58, 0.42), (0.42, 1.58), (1.58, 1.58)] {
                m.slab(V(x - 0.2, y - 0.2, 0.0), V(0.4, 0.4, 0.22), k.wall);
                m.rod(V(x, y, 0.2), V(x, y, 1.05), 0.10, iron);
                for i in 0..3 {
                    let z = 0.32 + i as f32 * 0.22;
                    m.rod(V(x, y, z), V(x, y, z + 0.11), 0.19, HOUSE);
                }
                m.ball(V(x, y, 1.14), V(0.13, 0.13, 0.13), k.light);
            }
            m.taper(V(0.72, 0.72, 0.05), V(0.56, 0.56, 0.35), [0.14; 4], iron);
            m.taper(
                V(0.60, 0.70, 0.40),
                V(0.80, 0.60, 0.22),
                [-0.08, -0.08, 0.0, 0.0],
                iron,
            );
        }
        Role::Mint => {
            plot(m);
            shed(m, V(0.2, 0.25, 0.05), V(0.95, 0.9, 0.7), 2, true);
            // Ingot stacks under a hopper.
            for i in 0..3 {
                for j in 0..(3 - i) {
                    m.taper(
                        V(
                            0.45 + j as f32 * 0.26 + i as f32 * 0.13,
                            1.45,
                            0.05 + i as f32 * 0.13,
                        ),
                        V(0.24, 0.42, 0.13),
                        [0.03; 4],
                        ORE,
                    );
                }
            }
            m.taper(V(1.32, 0.3, 0.55), V(0.55, 0.55, 0.45), [-0.12; 4], HOUSE);
            for (x, y) in [(1.36, 0.34), (1.82, 0.34), (1.36, 0.8), (1.82, 0.8)] {
                m.rod(V(x, y, 0.0), V(x, y, 0.6), 0.035, iron);
            }
            heap(m, V(1.55, 0.57, 0.98), 0.26, 0.18, ORE);
            chimney(m, 1.62, 1.5, 0.18, 1.35);
        }
    }
}

/// The Verdant Choir: machines that look alive. Riveted domes of green
/// copper on bowed brass legs, retorts, organ pipes and glass vats of acid.
fn choir(m: &mut Model, role: Role, turn: f32) {
    let k = Style::Choir.look();
    let (w, h) = role.size();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let brass = mat(0.56, 0.43, 0.21).metal(0.9);
    let copper = mat(0.46, 0.25, 0.14).metal(0.8);
    let steel = mat(0.22, 0.24, 0.25).metal(0.8);
    let paint = HOUSE.with(Pattern::Hull(0.30));
    let up = |z: f32| V(0.0, 0.0, z);
    // An eight-sided deck of iron plate with a kerb, bolted down at its
    // corners, pipes running out from under it.
    let deck = |m: &mut Model| {
        for (g, z, tone) in [(0.0, 0.06, steel), (0.07, 0.085, k.floor)] {
            let r = cx * 0.94 - g;
            let n = 0.41 * r;
            m.slab(V(cx - r, cy - n, 0.0), V(2.0 * r, 2.0 * n, z), tone);
            m.slab(V(cx - n, cy - r, 0.0), V(2.0 * n, 2.0 * r, z), tone);
            for i in 0..8 {
                // Fill the slanted corners in strips.
                let t = (i as f32 + 0.5) / 8.0;
                let y = n + (r - n) * t;
                let x = r - (r - n) * t;
                let d = (r - n) / 8.0;
                m.slab(V(cx - x, cy + y - d / 2.0, 0.0), V(2.0 * x, d, z), tone);
                m.slab(V(cx - x, cy - y - d / 2.0, 0.0), V(2.0 * x, d, z), tone);
            }
        }
        for i in 0..8 {
            let p = V(cx, cy, 0.0) + V(cx * 0.90, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.3927);
            m.rod(p, p + up(0.12), 0.055, brass);
        }
    };
    // A tube through points with collars at its bends.
    let pipe = |m: &mut Model, line: &[V], r: f32, tone: Mat| {
        limb(m, line, r, r, tone);
        for p in line {
            m.ball(*p, V(r * 1.45, r * 1.45, r * 1.45), brass);
        }
    };
    // A riveted dome on a drum, hooped in brass, a cowl on its crown.
    let boiler = |m: &mut Model, x: f32, y: f32, r: f32, h: f32, tone: Mat| {
        let c = V(x, y, 0.0);
        m.rod(c, c + up(h * 0.12), r * 1.08, steel);
        m.rod(c, c + up(h * 0.52), r, tone);
        m.ball(c + up(h * 0.52), V(r, r, h * 0.48), tone);
        for z in [0.14, 0.50] {
            m.rod(c + up(h * z), c + up(h * z + 0.05), r * 1.035, brass);
        }
        let n = (r * 7.0) as i32 + 3;
        for i in 0..n {
            let a = i as f32 * std::f32::consts::TAU / n as f32 + 0.3;
            let rib: Vec<V> = (0..5)
                .map(|j| {
                    let b = j as f32 * 0.35;
                    c + V(r * 1.01 * b.cos(), 0.0, h * (0.52 + 0.485 * b.sin())).yaw(a)
                })
                .collect();
            limb(m, &rib, 0.030, 0.024, brass);
        }
        m.rod(c + up(h * 0.97), c + up(h + 0.05), r * 0.22, brass);
    };
    // A glass vat of acid between brass caps.
    let vat = |m: &mut Model, x: f32, y: f32, r: f32, h: f32| {
        let c = V(x, y, 0.05);
        m.rod(c, c + up(h * 0.16), r * 1.2, brass);
        let acid = k.light.with(Pattern::Vat(c.2 + h * 0.16, c.2 + h * 0.86));
        m.rod(c + up(h * 0.16), c + up(h * 0.86), r, acid);
        m.rod(c + up(h * 0.47), c + up(h * 0.54), r * 1.08, brass);
        for i in 0..4 {
            let q = V(r * 1.05, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.3);
            m.rod(c + q, c + q + up(h * 0.9), r * 0.10, brass);
        }
        m.rod(c + up(h * 0.86), c + up(h * 0.94), r * 1.2, brass);
        m.ball(c + up(h * 0.94), V(r * 1.05, r * 1.05, h * 0.14), copper);
    };
    // A lens in a deep brass socket, looking along `d`.
    let lens = |m: &mut Model, c: V, d: V, r: f32| {
        m.cone(c - d.times(r * 1.2), c, r * 0.9, r * 1.3, copper);
        m.cone(c, c + d.times(r * 0.35), r * 1.3, r * 1.2, brass);
        m.rod(c + d.times(r * 0.30), c + d.times(r * 0.37), r, k.dark);
        m.ball(c + d.times(r * 0.25), V(r * 0.8, r * 0.8, r * 0.8), k.light);
    };
    // A bowed, jointed leg that props a machine, as on the Choir's walkers.
    let prop = |m: &mut Model, foot: V, knee: V, top: V, r: f32| {
        m.cone(foot, foot + up(r * 0.9), r * 2.2, r * 1.2, brass);
        m.cone(foot, knee, r * 0.75, r * 1.05, steel);
        m.cone(knee, top, r * 1.35, r * 1.1, k.wall);
        m.ball(knee, V(r * 1.6, r * 1.6, r * 1.6), brass);
        m.ball(top, V(r * 1.5, r * 1.5, r * 1.5), brass);
    };
    let flue = |m: &mut Model, x: f32, y: f32, z: f32, h: f32, r: f32| {
        let c = V(x, y, z);
        m.rod(c, c + up(h), r, copper);
        m.rod(c + up(h * 0.5), c + up(h * 0.5 + 0.05), r * 1.25, brass);
        m.cone(c + up(h - 0.10), c + up(h), r * 1.1, r * 1.6, brass);
        m.rod(c + up(h - 0.01), c + up(h + 0.005), r * 1.2, k.dark);
    };
    // A round hatch of iris blades, facing `n`.
    let iris = |m: &mut Model, c: V, n: V, r: f32| {
        let s = n.cross(Z).unit();
        ring(m, c, (s, Z), r, r * 0.13, paint);
        m.rod(c - n.times(0.05), c, r * 0.98, k.dark);
        // Something glows down the throat.
        m.rod(c, c + n.times(0.008), r * 0.36, k.light);
        for i in 0..6 {
            let a = i as f32 * 1.0472 + 0.2;
            let p = c + s.times(r * 0.95 * a.cos()) + up(r * 0.95 * a.sin());
            let q = c + s.times(r * 0.42 * (a + 0.9).cos()) + up(r * 0.42 * (a + 0.9).sin());
            m.rod(p, q, r * 0.05, steel);
        }
    };
    let front = V(0.7071, 0.7071, 0.0);
    match role {
        Role::Yard => {
            deck(m);
            // The mother machine, settled on its deck: the same boiler and
            // the same petals as the walker, now folded open.
            boiler(m, 1.32, 1.32, 0.90, 1.15, k.wall);
            for i in 0..8 {
                let a = i as f32 * 0.7854 + 0.3;
                let c = V(1.32, 1.32, 0.0);
                let o = 0.04 * turn.sin();
                // A shutter of three stepped plates on two struts.
                let mut leaf = Model::new();
                for (x, z, l, wide, pinch) in [
                    (0.18, 1.18, 0.24, 0.13, -0.06),
                    (0.36, 1.30, 0.28, 0.26, -0.05),
                    (0.58, 1.38 + o, 0.36, 0.36, 0.15),
                ] {
                    leaf.taper(
                        V(x, -wide / 2.0, z),
                        V(l, wide, 0.055),
                        [0.0, 0.07, 0.03, 0.03],
                        paint,
                    );
                    leaf.taper(
                        V(x + 0.02, -wide / 2.0 + 0.03 + pinch * 0.1, z - 0.03),
                        V(l - 0.04, wide - 0.06, 0.03),
                        [0.0; 4],
                        steel,
                    );
                }
                leaf.rod(
                    V(0.86, -0.12, 1.41 + o),
                    V(0.86, 0.12, 1.41 + o),
                    0.032,
                    brass,
                );
                leaf.rod(V(0.50, 0.0, 1.02), V(0.66, 0.0, 1.37), 0.030, steel);
                m.add(&leaf.yaw(a).at(c));
            }
            vat(m, 1.32, 1.32, 0.17, 1.55);
            iris(m, V(2.0, 2.0, 0.42), front, 0.40);
            m.slab(V(2.02, 1.72, 0.06), V(0.62, 0.62, 0.05), k.trim);
            // Workshops, vats and the crane leg that hands out what is made.
            boiler(m, 0.55, 2.32, 0.36, 0.62, copper);
            vat(m, 1.10, 2.55, 0.13, 0.55);
            vat(m, 1.42, 2.62, 0.13, 0.55);
            flue(m, 0.62, 0.52, 0.0, 1.75, 0.10);
            flue(m, 0.40, 0.80, 0.0, 1.45, 0.08);
            m.vent(V(0.62, 0.52, 1.75), 0.8);
            pipe(
                m,
                &[V(0.55, 2.0, 0.5), V(0.45, 1.6, 0.6), V(0.62, 1.4, 0.6)],
                0.06,
                copper,
            );
            let a = 0.35 * turn.sin() - 0.6;
            let c = V(2.52, 0.62, 0.0);
            m.rod(c, c + up(0.36), 0.20, k.wall);
            m.rod(c + up(0.32), c + up(0.40), 0.23, paint);
            let e = c + up(1.25) + V(0.10, 0.0, 0.0).yaw(a);
            let f = c + V(-0.62, 0.0, 0.95).yaw(a);
            limb(m, &[c + up(0.4), e], 0.09, 0.08, k.wall);
            limb(m, &[e, f], 0.07, 0.05, brass);
            m.ball(e, V(0.12, 0.12, 0.12), brass);
            for s in [-1.0, 1.0] {
                m.cone(f, f + V(-0.10, 0.09 * s, -0.24).yaw(a), 0.04, 0.01, steel);
            }
        }
        Role::Power => {
            deck(m);
            // One huge cell of acid in a brass cage between two dynamos.
            vat(m, 0.95, 0.95, 0.40, 1.45);
            m.rod(V(0.95, 0.95, 1.38), V(0.95, 0.95, 1.48), 0.44, paint);
            m.cone(V(0.95, 0.95, 1.50), V(0.95, 0.95, 1.82), 0.10, 0.04, copper);
            m.ball(V(0.95, 0.95, 1.86), V(0.09, 0.09, 0.09), k.light);
            for i in 0..4 {
                let a = i as f32 * 1.5708;
                let c = V(0.95, 0.95, 0.0);
                prop(
                    m,
                    c + V(0.80, 0.0, 0.05).yaw(a),
                    c + V(0.78, 0.0, 0.80).yaw(a),
                    c + V(0.44, 0.0, 1.22).yaw(a),
                    0.055,
                );
            }
            for (x, y) in [(1.52, 0.42), (0.42, 1.52)] {
                m.rod(V(x, y, 0.05), V(x, y, 0.42), 0.21, copper);
                for z in [0.12, 0.22, 0.32] {
                    m.rod(V(x, y, z), V(x, y, z + 0.04), 0.235, brass);
                }
                m.rod(V(x, y, 0.42), V(x, y, 0.48), 0.13, paint);
                pipe(
                    m,
                    &[V(x, y, 0.52), V((x + 0.95) / 2.0, (y + 0.95) / 2.0, 0.60)],
                    0.045,
                    copper,
                );
            }
            m.slab(V(1.40, 1.40, 0.05), V(0.28, 0.28, 0.24), k.wall);
            m.slab(V(1.44, 1.68, 0.12), V(0.20, 0.015, 0.10), k.light);
            m.vent(V(0.95, 0.95, 1.55), 0.9);
        }
        Role::Refinery => {
            deck(m);
            // Three copper retorts in a row, necks bent into one main.
            for (i, x) in [0.55, 1.20, 1.85].into_iter().enumerate() {
                m.cone(V(x, 0.72, 0.0), V(x, 0.72, 0.30), 0.34, 0.28, steel);
                m.ball(V(x, 0.72, 0.62), V(0.36, 0.42, 0.42), copper);
                ring(m, V(x, 0.72, 0.62), (X, Y), 0.40, 0.035, paint);
                m.cone(V(x, 0.72, 0.95), V(x, 0.80, 1.25), 0.16, 0.09, copper);
                pipe(
                    m,
                    &[V(x, 0.80, 1.25), V(x, 1.12, 1.32), V(x, 1.42, 1.02)],
                    0.075,
                    copper,
                );
                m.slab(V(x - 0.09, 1.10, 0.10), V(0.18, 0.05, 0.13), k.light);
                if i == 1 {
                    m.vent(V(x, 0.72, 1.1), 0.7);
                }
            }
            pipe(
                m,
                &[V(0.35, 1.45, 0.98), V(2.05, 1.45, 0.98), V(2.05, 1.45, 0.3)],
                0.10,
                brass,
            );
            vat(m, 0.50, 1.95, 0.20, 0.85);
            vat(m, 0.98, 2.05, 0.20, 0.85);
            m.slab(V(0.32, 2.38, 0.05), V(0.95, 0.30, 0.26), k.wall);
            m.slab(V(0.30, 2.36, 0.30), V(0.99, 0.34, 0.04), paint);
            // The dock, and the trunk that empties the harvester.
            m.rod(V(2.20, 2.15, 0.05), V(2.20, 2.15, 0.12), 0.56, k.trim);
            m.rod(V(2.20, 2.15, 0.10), V(2.20, 2.15, 0.13), 0.42, k.floor);
            let c = V(2.62, 0.95, 0.0);
            m.rod(c, c + up(0.75), 0.15, k.wall);
            m.rod(c + up(0.70), c + up(0.80), 0.18, paint);
            pipe(
                m,
                &[c + up(0.80), V(2.62, 1.20, 1.18), V(2.42, 1.72, 1.02)],
                0.085,
                brass,
            );
            m.cone(V(2.42, 1.72, 1.02), V(2.34, 1.86, 0.66), 0.08, 0.24, paint);
            crystals(m, V(1.45, 2.42, 0.08), 0.42, ORE, 12);
        }
        Role::Barracks => {
            deck(m);
            // The vat house, where soldiers wait in glass.
            m.slab(V(0.22, 0.28, 0.05), V(1.42, 0.72, 0.42), k.wall);
            m.rod(V(0.20, 0.64, 0.45), V(1.66, 0.64, 0.45), 0.37, k.wall);
            for x in [0.20, 0.66, 1.14, 1.60] {
                ring(m, V(x, 0.64, 0.45), (Y, Z), 0.375, 0.040, brass);
            }
            m.slab(V(0.30, 0.52, 0.80), V(1.26, 0.24, 0.06), paint);
            iris(m, V(1.69, 0.64, 0.36), X, 0.26);
            for x in [0.42, 0.86, 1.30] {
                vat(m, x, 1.32, 0.17, 0.80);
                // A dark shape in the light.
                m.cone(
                    V(x + 0.10, 1.44, 0.22),
                    V(x + 0.08, 1.42, 0.50),
                    0.055,
                    0.07,
                    k.dark,
                );
                m.ball(V(x + 0.08, 1.43, 0.57), V(0.05, 0.05, 0.055), k.dark);
                pipe(m, &[V(x, 1.20, 0.86), V(x, 0.98, 0.74)], 0.040, copper);
            }
            m.slab(V(0.20, 1.52, 0.06), V(1.34, 0.12, 0.10), paint);
            flue(m, 0.32, 0.40, 0.6, 0.72, 0.07);
            m.vent(V(0.32, 0.40, 1.32), 0.5);
        }
        Role::Factory => {
            deck(m);
            // A hall built like the louse it hatches: hoops of armour, an
            // iris for a mouth, legs along its flanks.
            for i in 0..6 {
                let x = 0.28 + 0.36 * i as f32;
                let r = [0.72, 0.84, 0.90, 0.92, 0.90, 0.84][i];
                m.rod(
                    V(x, 1.5, 0.28),
                    V(x + 0.31, 1.5, 0.28),
                    r,
                    if i == 1 || i == 4 { paint } else { k.wall },
                );
                m.rod(
                    V(x + 0.28, 1.5, 0.28),
                    V(x + 0.36, 1.5, 0.28),
                    r * 0.97,
                    k.dark,
                );
                ring(m, V(x + 0.04, 1.5, 0.28), (Y, Z), r, 0.035, brass);
            }
            iris(m, V(2.46, 1.5, 0.42), X, 0.60);
            m.slab(V(2.42, 1.02, 0.0), V(0.08, 0.96, 0.40), k.dark);
            m.slab(V(2.50, 1.04, 0.07), V(0.38, 0.92, 0.03), k.trim);
            for s in [-1.0, 1.0] {
                for x in [0.62, 1.32, 2.02] {
                    prop(
                        m,
                        V(x, 1.5 + 1.28 * s, 0.05),
                        V(x, 1.5 + 1.18 * s, 0.72),
                        V(x, 1.5 + 0.70 * s, 0.82),
                        0.060,
                    );
                }
                lens(m, V(2.32, 1.5 + 0.52 * s, 1.05), V(0.94, 0.0, -0.34), 0.11);
            }
            for x in [0.55, 0.95] {
                flue(m, x, 1.5, 1.0, 0.72, 0.09);
            }
            m.vent(V(0.55, 1.5, 1.72), 0.8);
            m.vent(V(0.95, 1.5, 1.72), 0.6);
        }
        Role::Radar => {
            deck(m);
            // The listening horn: a great brass trumpet on a turning post.
            boiler(m, 0.58, 1.38, 0.36, 0.55, k.wall);
            m.cone(V(1.15, 0.80, 0.0), V(1.15, 0.80, 0.95), 0.32, 0.15, k.wall);
            m.rod(V(1.15, 0.80, 0.42), V(1.15, 0.80, 0.52), 0.28, paint);
            m.rod(V(1.15, 0.80, 0.93), V(1.15, 0.80, 1.02), 0.20, brass);
            let d = V(0.62, 0.42, 0.42).yaw(turn).unit();
            let c = V(1.15, 0.80, 1.20);
            let p = |t: f32| c + d.times(t);
            limb(
                m,
                &[
                    c - d.times(0.05) - up(0.18),
                    p(-0.42) + up(0.02),
                    p(-0.20) + up(0.16),
                    p(0.10),
                ],
                0.055,
                0.090,
                brass,
            );
            for (a, b, r0, r1) in [
                (0.05, 0.30, 0.09, 0.14),
                (0.30, 0.50, 0.14, 0.25),
                (0.50, 0.62, 0.25, 0.42),
                (0.62, 0.69, 0.42, 0.62),
            ] {
                m.cone(p(a), p(b), r0, r1, brass);
            }
            let side = d.cross(Z).unit();
            let over = side.cross(d).unit();
            m.cone(p(0.60), p(0.695), 0.16, 0.56, k.dark);
            ring(m, p(0.69), (side, over), 0.61, 0.045, paint);
            m.ball(p(0.62), V(0.12, 0.12, 0.12), k.light);
            pipe(m, &[V(0.70, 1.25, 0.50), V(1.0, 0.95, 0.60)], 0.05, copper);
            vat(m, 1.52, 1.48, 0.12, 0.50);
        }
        Role::Lab => {
            deck(m);
            // A sphere of glass around a great induction coil.
            m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 0.42), 0.74, 0.56, k.wall);
            m.rod(V(1.0, 1.0, 0.36), V(1.0, 1.0, 0.46), 0.62, paint);
            let c = V(1.0, 1.0, 0.98);
            m.ball(c, V(0.52, 0.52, 0.54), mat(0.05, 0.12, 0.09).metal(1.0));
            // The coil shows through as bright turns on the dark.
            for i in 0..5 {
                let z = -0.34 + 0.17 * i as f32;
                let r = (0.54f32 * 0.54 - z * z).sqrt();
                ring(
                    m,
                    c + up(z),
                    (X, Y),
                    r - 0.012,
                    0.030,
                    if i % 2 == 0 { k.light } else { copper },
                );
            }
            for i in 0..6 {
                let a = i as f32 * 1.0472 + 0.2;
                let rib: Vec<V> = (0..8)
                    .map(|j| {
                        let b = -0.95 + j as f32 * 0.36;
                        c + V(0.57 * b.cos(), 0.0, 0.59 * b.sin()).yaw(a)
                    })
                    .collect();
                limb(m, &rib, 0.034, 0.034, brass);
            }
            m.rod(c + up(0.52), c + up(0.66), 0.18, brass);
            m.cone(c + up(0.66), c + up(1.0), 0.07, 0.03, copper);
            m.ball(c + up(1.02), V(0.10, 0.10, 0.10), k.light);
            for (x, y) in [(0.34, 1.62), (1.62, 0.34), (1.62, 1.62)] {
                m.rod(V(x, y, 0.05), V(x, y, 0.55), 0.10, copper);
                for z in [0.18, 0.30, 0.42] {
                    m.rod(V(x, y, z), V(x, y, z + 0.05), 0.145, brass);
                }
                m.ball(V(x, y, 0.62), V(0.08, 0.08, 0.08), k.light);
            }
        }
        Role::Pad => {
            deck(m);
            m.rod(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.18), 0.74, k.wall);
            m.rod(V(1.0, 1.0, 0.17), V(1.0, 1.0, 0.195), 0.62, k.trim);
            ring(m, V(1.0, 1.0, 0.19), (X, Y), 0.72, 0.045, paint);
            ring(m, V(1.0, 1.0, 0.195), (X, Y), 0.36, 0.022, brass);
            for i in 0..4 {
                let a = i as f32 * 1.5708;
                m.rod(
                    V(1.0, 1.0, 0.197) + V(0.36, 0.0, 0.0).yaw(a),
                    V(1.0, 1.0, 0.197) + V(0.60, 0.0, 0.0).yaw(a),
                    0.020,
                    brass,
                );
                // Clamps for the craft's feet.
                let p = V(1.0, 1.0, 0.18) + V(0.66, 0.0, 0.0).yaw(a + 0.785);
                limb(
                    m,
                    &[
                        p,
                        p + V(0.06, 0.0, 0.14).yaw(a + 0.785),
                        p + V(-0.08, 0.0, 0.20).yaw(a + 0.785),
                    ],
                    0.035,
                    0.020,
                    steel,
                );
            }
            m.rod(V(1.0, 1.0, 0.19), V(1.0, 1.0, 0.21), 0.10, k.light);
            // A watching eye on a bent mast, and the acid pumps.
            limb(
                m,
                &[V(0.28, 0.34, 0.0), V(0.18, 0.24, 0.62), V(0.34, 0.40, 1.02)],
                0.07,
                0.05,
                k.wall,
            );
            lens(m, V(0.42, 0.48, 1.04), V(0.60, 0.60, -0.53).unit(), 0.13);
            // Tall vats at two corners feed it through bowed mains.
            for (x, y) in [(1.72f32, 0.30f32), (0.30, 1.72)] {
                vat(m, x, y, 0.15, 0.72);
                let (i, j) = if x > y { (-1.0, 0.0) } else { (0.0, -1.0) };
                limb(
                    m,
                    &[
                        V(x, y, 0.80),
                        V(x + 0.30 * i, y + 0.30 * j, 1.02),
                        V(x + 0.85 * i, y + 0.85 * j, 0.95),
                        V(x + 1.30 * i, y + 1.30 * j, 0.55),
                    ],
                    0.060,
                    0.050,
                    copper,
                );
                m.ball(
                    V(x + 0.85 * i, y + 0.85 * j, 0.95),
                    V(0.085, 0.085, 0.085),
                    brass,
                );
            }
        }
        Role::Dock => {
            // Caissons in a horseshoe, joined by mains; jointed arms over
            // the slip.
            for i in 0..11 {
                let a = 1.7 + i as f32 * 0.42;
                let p = V(1.5 + 1.12 * a.cos(), 1.5 + 1.12 * a.sin(), 0.0);
                m.rod(p + up(-0.1), p + up(0.16), 0.33, k.wall);
                m.rod(
                    p + up(0.10),
                    p + up(0.19),
                    0.35,
                    if i % 2 == 0 { brass } else { steel },
                );
                m.rod(p + up(0.18), p + up(0.20), 0.27, k.floor);
            }
            boiler(m, 0.72, 0.72, 0.52, 0.95, copper);
            m.rod(V(0.72, 0.72, 0.22), V(0.72, 0.72, 0.34), 0.55, paint);
            lens(m, V(1.02, 1.02, 0.62), front, 0.15);
            flue(m, 0.40, 1.42, 0.15, 1.05, 0.08);
            m.vent(V(0.40, 1.42, 1.2), 0.6);
            for (x, y, a) in [(2.45, 0.78, 2.6f32), (0.78, 2.45, -1.0)] {
                let c = V(x, y, 0.18);
                m.rod(c, c + up(0.24), 0.17, paint);
                let e = c + V(0.05, 0.0, 0.95).yaw(a);
                let f = c + V(0.72, 0.0, 0.88 + 0.06 * turn.sin()).yaw(a);
                limb(m, &[c + up(0.2), e], 0.10, 0.08, k.wall);
                limb(m, &[e, f], 0.075, 0.05, brass);
                m.ball(e, V(0.13, 0.13, 0.13), brass);
                m.rod(
                    c + V(0.12, 0.0, 0.35).yaw(a),
                    c + V(0.38, 0.0, 0.88).yaw(a),
                    0.026,
                    steel,
                );
                for s in [-1.0, 1.0] {
                    m.cone(f, f + V(0.04, 0.10 * s, -0.28).yaw(a), 0.045, 0.010, steel);
                }
            }
            vat(m, 1.70, 0.42, 0.13, 0.55);
        }
        Role::Depot => {
            deck(m);
            // The mending frame: a pit of tools under a spider's body.
            m.rod(V(1.5, 1.5, 0.06), V(1.5, 1.5, 0.13), 0.86, k.wall);
            m.rod(V(1.5, 1.5, 0.12), V(1.5, 1.5, 0.15), 0.74, k.trim);
            ring(m, V(1.5, 1.5, 0.14), (X, Y), 0.82, 0.045, paint);
            ring(m, V(1.5, 1.5, 0.15), (X, Y), 0.45, 0.022, brass);
            let c = V(0.92, 0.92, 1.50);
            for (x, y, kx, ky) in [
                (0.30, 1.75, 0.22, 1.40),
                (1.75, 0.30, 1.40, 0.22),
                (0.30, 0.30, 0.30, 0.30),
            ] {
                prop(m, V(x, y, 0.05), V(kx, ky, 1.42), c, 0.085);
            }
            m.ball(c, V(0.34, 0.34, 0.22), k.wall);
            m.ball(c + up(0.10), V(0.24, 0.24, 0.20), paint);
            lens(m, c + V(0.18, 0.18, -0.10), V(0.6, 0.6, -0.53).unit(), 0.11);
            for i in 0..4 {
                let a = 0.785 + (i as f32 - 1.5) * 0.55 + 0.12 * (turn + i as f32).sin();
                let e = c + V(0.58, 0.0, -0.10).yaw(a);
                let f = c + V(0.80, 0.0, -0.72).yaw(a);
                limb(m, &[c + V(0.20, 0.0, -0.04).yaw(a), e], 0.055, 0.045, brass);
                limb(m, &[e, f], 0.045, 0.022, steel);
                m.ball(e, V(0.075, 0.075, 0.075), brass);
                m.ball(f, V(0.045, 0.045, 0.045), k.light);
            }
            vat(m, 2.45, 0.75, 0.14, 0.60);
            vat(m, 0.75, 2.45, 0.14, 0.60);
            m.slab(V(2.25, 2.25, 0.05), V(0.30, 0.30, 0.22), copper);
        }
        Role::Gun | Role::Flak => {
            m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.10), 0.46, 0.42, steel);
            if role == Role::Gun {
                m.cone(V(0.5, 0.5, 0.08), V(0.5, 0.5, 0.36), 0.36, 0.24, k.wall);
                ring(m, V(0.5, 0.5, 0.13), (X, Y), 0.35, 0.045, paint);
                m.rod(V(0.5, 0.5, 0.33), V(0.5, 0.5, 0.41), 0.25, brass);
                for i in 0..6 {
                    let a = i as f32 * 1.0472 + 0.4;
                    let c = V(0.5, 0.5, 0.0);
                    m.rod(
                        c + V(0.40, 0.0, 0.08).yaw(a),
                        c + V(0.26, 0.0, 0.34).yaw(a),
                        0.032,
                        brass,
                    );
                }
            } else {
                for i in 0..3 {
                    let a = i as f32 * 2.0944 + 0.785;
                    let c = V(0.5, 0.5, 0.0);
                    prop(
                        m,
                        c + V(0.42, 0.0, 0.06).yaw(a),
                        c + V(0.38, 0.0, 0.32).yaw(a),
                        c + V(0.10, 0.0, 0.36).yaw(a),
                        0.045,
                    );
                    vat(
                        m,
                        0.5 + 0.30 * (a + 1.047).cos(),
                        0.5 + 0.30 * (a + 1.047).sin(),
                        0.075,
                        0.30,
                    );
                }
                m.rod(V(0.5, 0.5, 0.26), V(0.5, 0.5, 0.40), 0.17, paint);
            }
        }
        Role::Heavy => {
            // A coil that sings: copper turns up a tapering post, a caged
            // cell at the top.
            m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.18), 0.45, 0.36, steel);
            m.cone(V(0.5, 0.5, 0.16), V(0.5, 0.5, 1.15), 0.24, 0.12, k.wall);
            for i in 0..4 {
                let z = 0.28 + 0.20 * i as f32;
                let r = 0.30 - 0.035 * i as f32;
                ring(
                    m,
                    V(0.5, 0.5, z),
                    (X, Y),
                    r,
                    0.048,
                    if i % 2 == 0 { paint } else { copper },
                );
            }
            for i in 0..3 {
                let a = i as f32 * 2.0944 + 0.3;
                let c = V(0.5, 0.5, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.14, 0.0, 1.10).yaw(a),
                        c + V(0.28, 0.0, 1.30).yaw(a),
                        c + V(0.12, 0.0, 1.62).yaw(a),
                    ],
                    0.040,
                    0.025,
                    brass,
                );
            }
            m.rod(V(0.5, 0.5, 1.12), V(0.5, 0.5, 1.18), 0.19, brass);
            m.ball(V(0.5, 0.5, 1.36), V(0.16, 0.16, 0.19), k.light);
        }
        Role::Strike => {
            deck(m);
            // The great organ: a fan of brass pipes that breathe poison.
            m.slab(V(0.30, 0.30, 0.05), V(1.40, 1.40, 0.30), k.wall);
            m.slab(V(0.26, 0.26, 0.32), V(1.48, 1.48, 0.06), paint);
            m.taper(V(0.42, 0.42, 0.38), V(1.05, 1.05, 0.24), [0.06; 4], k.wall);
            for i in 0..9 {
                let t = i as f32 / 8.0 * 2.0 - 1.0;
                let p = V(0.92 + 0.52 * t, 0.92 - 0.52 * t, 0.58);
                let h = 1.42 - 0.72 * t.abs();
                let r = 0.095 - 0.02 * t.abs();
                m.rod(p, p + up(h), r, brass);
                m.rod(p + up(h * 0.62), p + up(h * 0.62 + 0.07), r * 1.22, paint);
                m.cone(p + up(h - 0.06), p + up(h), r, r * 1.35, copper);
                m.rod(p + up(h - 0.01), p + up(h + 0.006), r * 1.05, k.dark);
                m.slab(
                    p + V(r * 0.45, r * 0.45, 0.16) - V(0.03, 0.03, 0.0),
                    V(0.08, 0.08, 0.05),
                    k.dark,
                );
                if i % 4 == 0 {
                    m.vent(p + up(h), 0.7);
                }
            }
            // A shorter rank before it, the bellows and the vats.
            for i in 0..6 {
                let t = i as f32 / 5.0 * 2.0 - 1.0;
                let p = V(1.14 + 0.42 * t, 1.14 - 0.42 * t, 0.55);
                m.rod(p, p + up(0.50 - 0.16 * t.abs()), 0.065, copper);
                m.cone(
                    p + up(0.46 - 0.16 * t.abs()),
                    p + up(0.52 - 0.16 * t.abs()),
                    0.065,
                    0.09,
                    brass,
                );
            }
            lens(m, V(1.42, 1.42, 0.46), front, 0.12);
            vat(m, 1.72, 0.78, 0.12, 0.55);
            vat(m, 0.78, 1.72, 0.12, 0.55);
        }
        Role::Support => {
            deck(m);
            // The bell whose voice carries armies: hung in a brass hoop.
            for (x, y) in [(0.38, 1.62), (1.62, 0.38)] {
                m.taper(
                    V(x - 0.22, y - 0.22, 0.05),
                    V(0.44, 0.44, 0.42),
                    [0.08; 4],
                    k.wall,
                );
                m.slab(V(x - 0.18, y - 0.18, 0.34), V(0.36, 0.36, 0.06), paint);
            }
            let u = V(0.7071, -0.7071, 0.0);
            ring(m, V(1.0, 1.0, 1.0), (u, Z), 0.86, 0.075, brass);
            let a = 0.16 * turn.sin();
            let d = V(0.7071 * a.sin(), 0.7071 * a.sin(), -a.cos());
            let top = V(1.0, 1.0, 1.66);
            let p = |t: f32| top + d.times(t);
            m.rod(V(1.0, 1.0, 1.84), top, 0.05, steel);
            m.ball(p(0.10), V(0.24, 0.24, 0.16), copper);
            for (s, e, r0, r1) in [
                (0.10, 0.40, 0.24, 0.31),
                (0.40, 0.66, 0.31, 0.38),
                (0.66, 0.82, 0.38, 0.52),
            ] {
                m.cone(p(s), p(e), r0, r1, copper);
            }
            m.rod(p(0.30), p(0.38), 0.325, paint);
            m.rod(p(0.80), p(0.86), 0.545, brass);
            m.rod(p(0.85), p(0.87), 0.47, k.dark);
            m.ball(p(0.90), V(0.15, 0.15, 0.15), k.light);
            m.cone(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.28), 0.42, 0.30, k.wall);
            m.rod(V(1.0, 1.0, 0.27), V(1.0, 1.0, 0.30), 0.22, k.light);
            vat(m, 1.60, 1.60, 0.12, 0.48);
        }
        Role::Mint => {
            deck(m);
            // Ore grown in glass under heat lamps.
            m.rod(V(0.82, 0.82, 0.05), V(0.82, 0.82, 0.34), 0.56, k.wall);
            m.rod(V(0.82, 0.82, 0.26), V(0.82, 0.82, 0.36), 0.60, paint);
            crystals(m, V(0.82, 0.82, 0.34), 0.72, ORE, 21);
            for i in 0..4 {
                let a = i as f32 * 1.5708 + 0.785;
                let c = V(0.82, 0.82, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.56, 0.0, 0.34).yaw(a),
                        c + V(0.56, 0.0, 0.90).yaw(a),
                        c + V(0.18, 0.0, 1.28).yaw(a),
                    ],
                    0.045,
                    0.040,
                    brass,
                );
            }
            m.cone(V(0.82, 0.82, 1.22), V(0.82, 0.82, 1.40), 0.34, 0.12, copper);
            m.rod(V(0.82, 0.82, 1.20), V(0.82, 0.82, 1.225), 0.28, k.light);
            vat(m, 1.62, 0.55, 0.15, 0.80);
            vat(m, 0.55, 1.62, 0.15, 0.80);
            m.taper(V(1.38, 1.38, 0.05), V(0.36, 0.36, 0.26), [-0.05; 4], steel);
            m.ball(V(1.56, 1.56, 0.30), V(0.17, 0.17, 0.10), ORE);
            pipe(m, &[V(1.20, 1.20, 0.22), V(1.42, 1.42, 0.20)], 0.05, copper);
        }
    }
}

impl Role {
    /// Its foundation's width and height in cells.
    pub fn size(self) -> (i32, i32) {
        match self {
            Role::Yard | Role::Refinery | Role::Factory | Role::Dock | Role::Depot => (3, 3),
            Role::Gun | Role::Flak | Role::Heavy => (1, 1),
            _ => (2, 2),
        }
    }

    /// Its model in `style`; `t` from 0 to 1 is the phase of its moving
    /// parts.
    pub fn model(self, style: Style, t: f32) -> Model {
        let mut m = self.bare(style, t);
        let mark = match style {
            Style::Meridian => Mark::globe(),
            Style::Kiln => Mark::hammer(),
            Style::Choir => Mark::eye(),
        };
        // The place is chosen once, so that a mark stays where it is while
        // parts move and walls fall.
        type Places = BTreeMap<(usize, usize), Option<Place>>;
        static PLACES: Mutex<Places> = Mutex::new(BTreeMap::new());
        let key = (style as usize, self as usize);
        let known = PLACES.lock().ok().and_then(|p| p.get(&key).copied());
        let at = known.unwrap_or_else(|| {
            let still = self.bare(style, 0.0);
            let at = stencil::place(&still, &[], &mark, (-1.0, eye()), &[0.075, 0.060, 0.050]);
            if let Ok(mut p) = PLACES.lock() {
                p.insert(key, at);
            }
            at
        });
        if let Some(at) = at {
            stencil::paint(&mut m, &mark, at);
        }
        m
    }

    /// The model without its number.
    fn bare(self, style: Style, t: f32) -> Model {
        let mut m = Model::new();
        let turn = t * std::f32::consts::TAU;
        match style {
            Style::Meridian => meridian(&mut m, self, turn),
            Style::Kiln => kiln(&mut m, self, turn),
            Style::Choir => choir(&mut m, self, turn),
        }
        m
    }
}

/// The unaligned buildings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Civil {
    /// An ore pump that pays its owner.
    Pump,
    /// An infirmary that heals its owner's infantry.
    Infirmary,
    /// A workshop that mends its owner's vehicles.
    Workshop,
    /// A small house.
    Cottage,
    /// A block of flats.
    Flats,
    /// An office tower.
    Tower,
    /// A stepped block with roof gardens.
    Terrace,
    /// A round office tower.
    Rotunda,
    /// A farm.
    Farm,
    /// A water tower.
    Cistern,
    /// A temple ruin.
    Ruin,
    /// A lamp post.
    Lamp,
    /// A row of shops under awnings.
    Shop,
    /// A hotel on a corner.
    Hotel,
    /// A picture house.
    Cinema,
    /// A brick warehouse.
    Store,
    /// One of the others in another colour and turned the other way: which
    /// of [`TWINS`].
    Twin(u8),
}

/// The buildings of a town that come in a second kind, with the tint of it.
const TWINS: [(Civil, [f32; 3]); 6] = [
    (Civil::Flats, [1.12, 1.16, 1.20]),
    (Civil::Tower, [1.12, 1.06, 0.98]),
    (Civil::Shop, [0.92, 1.00, 1.10]),
    (Civil::Hotel, [1.04, 0.94, 0.86]),
    (Civil::Store, [1.12, 1.02, 0.92]),
    (Civil::Terrace, [1.06, 1.02, 0.96]),
];

/// Roof furniture on a flat roof at `at`: ventilators, ducts, a tank, a
/// skylight, aerials and a low parapet.
fn clutter(m: &mut Model, at: V, (w, h): (f32, f32), seed: i32) {
    let q = |k: i32| crate::solid::noise(k, 5, seed);
    let steel = mat(0.46, 0.48, 0.50);
    let dark = soft(0.10, 0.10, 0.11);
    let edge = mat(0.52, 0.49, 0.44);
    for (a, s) in [
        (V(0.0, 0.0, 0.0), V(w, 0.03, 0.07)),
        (V(0.0, h - 0.03, 0.0), V(w, 0.03, 0.05)),
        (V(0.0, 0.0, 0.0), V(0.03, h, 0.07)),
        (V(w - 0.03, 0.0, 0.0), V(0.03, h, 0.05)),
    ] {
        m.slab(at + a, s, edge);
    }
    let (long, short) = (w.max(h), w.min(h));
    let n = (long / 0.22) as i32;
    for i in 0..n {
        let u = (i as f32 + 0.5) / n as f32 * (long - 0.10) + 0.05;
        let v = short * (0.30 + 0.40 * q(i));
        let p = at + if w > h { V(u, v, 0.0) } else { V(v, u, 0.0) };
        match (q(i + 20) * 4.0) as i32 {
            0 => {
                // A box with a fan in its lid.
                m.slab(p + V(-0.07, -0.06, 0.0), V(0.14, 0.12, 0.11), steel);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.118), 0.045, dark);
            }
            1 => {
                m.rod(p, p + V(0.0, 0.0, 0.13), 0.028, steel);
                m.ball(p + V(0.0, 0.0, 0.14), V(0.050, 0.050, 0.035), steel);
            }
            2 => {
                m.taper(
                    p + V(-0.08, -0.07, 0.0),
                    V(0.16, 0.14, 0.07),
                    [0.05; 4],
                    glow(1.0, 0.72, 0.18),
                );
            }
            _ => {
                m.rod(p, p + V(0.0, 0.0, 0.34), 0.012, dark);
                for z in [0.20, 0.26, 0.32] {
                    m.rod(p + V(-0.06, 0.0, z), p + V(0.06, 0.0, z), 0.009, dark);
                }
            }
        }
    }
}

impl Civil {
    /// All of them.
    pub const ALL: [Civil; 22] = [
        Civil::Pump,
        Civil::Infirmary,
        Civil::Workshop,
        Civil::Cottage,
        Civil::Flats,
        Civil::Tower,
        Civil::Terrace,
        Civil::Rotunda,
        Civil::Farm,
        Civil::Cistern,
        Civil::Ruin,
        Civil::Lamp,
        Civil::Shop,
        Civil::Hotel,
        Civil::Cinema,
        Civil::Store,
        Civil::Twin(0),
        Civil::Twin(1),
        Civil::Twin(2),
        Civil::Twin(3),
        Civil::Twin(4),
        Civil::Twin(5),
    ];
    /// Its foundation.
    pub fn size(self) -> (i32, i32) {
        match self {
            Civil::Lamp | Civil::Cistern | Civil::Cottage => (1, 1),
            _ => (2, 2),
        }
    }

    /// Whether infantry can garrison this building (`CanBeOccupied=yes`).
    pub fn occupiable(self) -> bool {
        !matches!(
            self,
            Civil::Pump | Civil::Infirmary | Civil::Workshop | Civil::Cistern | Civil::Lamp
        )
    }

    /// Where the occupants fire from, in pixels from the top corner of
    /// the foundation. The barn and warehouse have doors instead of windows.
    // spec: S-0313 claim 6, F3 (garrison muzzle points)
    pub(crate) fn firing_points(self) -> Vec<(i32, i32)> {
        match self {
            Civil::Cottage => vec![(-14, 1), (9, 5), (-7, 4), (16, 1)],
            Civil::Flats => vec![
                (7, -13),
                (-28, 1),
                (20, 4),
                (-11, -23),
                (-35, 7),
                (40, -5),
                (-9, 16),
                (14, 15),
            ],
            Civil::Tower => vec![
                (-12, -21),
                (12, -21),
                (-22, -9),
                (22, -9),
                (-6, -7),
                (6, -7),
                (-17, -31),
                (17, -31),
                (-28, 12),
                (28, 12),
            ],
            Civil::Terrace => vec![
                (-16, -4),
                (9, -18),
                (27, 8),
                (-25, 4),
                (-7, -23),
                (20, 11),
                (8, 6),
                (-19, 28),
            ],
            Civil::Rotunda => vec![
                (-11, -5),
                (11, -5),
                (-21, -10),
                (21, -10),
                (-5, -13),
                (5, -28),
                (-18, -21),
                (18, -21),
                (-15, 2),
                (12, 4),
            ],
            Civil::Farm => vec![(-16, 10), (-9, 23), (-7, 16), (-18, 17), (-14, 22)],
            Civil::Ruin => vec![(-24, 6), (12, 14), (23, 16), (-12, 9), (-35, 21), (0, -8)],
            Civil::Shop => vec![(-17, -14), (14, -8), (-34, 11), (33, -8), (-4, -7), (21, 7)],
            Civil::Hotel => vec![
                (-27, -7),
                (27, -7),
                (-11, -9),
                (11, -9),
                (-34, 8),
                (34, 8),
                (-6, -17),
                (6, -17),
            ],
            // The ticket windows under the marquee.
            Civil::Cinema => vec![(4, 37), (20, 29), (12, 33), (8, 35), (24, 27), (16, 31)],
            Civil::Store => vec![
                (18, 20),
                (32, 12),
                (2, 28),
                (14, 24),
                (36, 16),
                (20, 28),
                (-1, 32),
                (31, 24),
            ],
            Civil::Twin(k) => TWINS[usize::from(k)]
                .0
                .firing_points()
                .into_iter()
                .map(|(x, y)| (-x, y))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Its model; `t` is the phase of its moving parts.
    pub fn model(self, t: f32) -> Model {
        if let Civil::Twin(k) = self {
            // Its x and y change places, so that the street front stays in
            // sight.
            let (of, tint) = TWINS[usize::from(k)];
            return of
                .model(t)
                .mirror_y()
                .yaw(std::f32::consts::FRAC_PI_2)
                .tinted(tint)
                .doused(0.45, 60 + i32::from(k));
        }
        let mut m = Model::new();
        // What stands about on the roofs of a town.
        for (at, size, k) in match self {
            Civil::Infirmary => vec![(V(0.40, 1.28, 0.49), (0.60, 0.42), 3)],
            Civil::Flats => vec![
                (V(0.24, 0.24, 1.60), (0.90, 0.64), 1),
                (V(0.26, 1.00, 1.09), (0.58, 0.62), 2),
            ],
            Civil::Shop => vec![
                (V(0.26, 0.78, 1.39), (0.60, 0.44), 4),
                (V(0.90, 0.20, 1.09), (0.42, 0.44), 5),
            ],
            Civil::Tower => vec![
                (V(0.28, 1.52, 0.74), (0.90, 0.16), 6),
                (V(1.52, 0.30, 0.74), (0.16, 0.90), 7),
            ],
            Civil::Terrace => vec![(V(0.30, 0.22, 1.47), (0.50, 0.40), 8)],
            _ => Vec::new(),
        } {
            clutter(&mut m, at, size, k);
        }
        if self == Civil::Flats {
            // Balconies with washing out, a fire stair and a painted sign.
            let iron = mat(0.20, 0.21, 0.23);
            for i in 0..3 {
                let z = 0.34 + 0.42 * i as f32;
                for x in [1.02, 1.36] {
                    m.slab(V(x, 0.95, z), V(0.24, 0.13, 0.03), iron);
                    m.slab(V(x, 1.06, z), V(0.24, 0.02, 0.10), iron);
                }
                let cloth = [
                    soft(0.70, 0.24, 0.18),
                    soft(0.80, 0.78, 0.70),
                    soft(0.24, 0.40, 0.56),
                ][i];
                m.slab(V(1.08, 1.085, z - 0.01), V(0.11, 0.012, 0.10), cloth);
            }
            for i in 0..6 {
                let z = 0.18 + 0.23 * i as f32;
                let (a, b) = if i % 2 == 0 {
                    (0.30, 0.80)
                } else {
                    (0.80, 0.30)
                };
                m.rod(V(1.74, a, z), V(1.74, b, z + 0.23), 0.018, iron);
                m.slab(V(1.70, 0.24, z + 0.22), V(0.11, 0.62, 0.02), iron);
            }
            m.slab(
                V(0.905, 1.02, 0.62),
                V(0.02, 0.50, 0.30),
                soft(0.82, 0.70, 0.36),
            );
            m.slab(
                V(0.92, 1.10, 0.72),
                V(0.02, 0.34, 0.10),
                soft(0.60, 0.16, 0.12),
            );
        }
        let turn = t * std::f32::consts::TAU;
        let paving = mat(0.55, 0.53, 0.49).with(Pattern::Panels(0.25));
        let steel = mat(0.45, 0.47, 0.50);
        match self {
            // Made of its other above.
            Civil::Twin(_) => {}
            Civil::Pump => {
                m.slab(V(0.1, 0.1, 0.0), V(1.8, 1.8, 0.05), paving);
                let rust = mat(0.50, 0.33, 0.24).with(Pattern::Mottle(0.08));
                // A braced frame carries the beam.
                let peak = V(0.90, 1.0, 0.98);
                let feet = [(0.62, 0.74), (1.18, 0.74), (1.18, 1.26), (0.62, 1.26)];
                for (i, &(x, y)) in feet.iter().enumerate() {
                    let (a, b) = (V(x, y, 0.05), feet[(i + 1) % 4]);
                    m.rod(a, peak, 0.028, steel);
                    let part = |f: V, k: f32| f + (peak - f).times(k);
                    let b = V(b.0, b.1, 0.05);
                    m.rod(part(a, 0.40), part(b, 0.40), 0.018, steel);
                    m.rod(part(a, 0.0), part(b, 0.40), 0.014, steel);
                    m.rod(part(a, 0.72), part(b, 0.72), 0.016, steel);
                }
                let beam = V(0.72, 0.0, 0.24 * turn.sin());
                let c = peak + V(0.0, 0.0, 0.04);
                m.cone(c, c + beam, 0.085, 0.050, rust);
                m.cone(c, c - beam, 0.085, 0.060, rust);
                m.rod(c - V(0.0, 0.12, 0.0), c + V(0.0, 0.12, 0.0), 0.06, steel);
                // The curved head over the well, and its rod.
                for i in 0..5 {
                    let a = (i as f32 - 2.0) * 0.42;
                    m.ball(
                        c + beam + V(0.10 * a.cos() - 0.02, 0.0, 0.20 * a.sin()),
                        V(0.055, 0.045, 0.060),
                        rust,
                    );
                }
                m.rod(
                    c + beam + V(0.09, 0.0, -0.1),
                    V(1.71, 1.0, 0.05),
                    0.014,
                    steel,
                );
                m.rod(V(1.71, 1.0, 0.05), V(1.71, 1.0, 0.22), 0.07, steel);
                // The crank with its counterweight, and the engine hut.
                let w = V(0.26, 1.0, 0.30);
                let arm = V(0.17 * turn.cos(), 0.0, 0.17 * turn.sin());
                m.rod(w - V(0.0, 0.05, 0.0), w + V(0.0, 0.05, 0.0), 0.17, steel);
                m.ball(w - arm, V(0.10, 0.09, 0.10), rust);
                m.rod(w + arm + V(0.0, 0.08, 0.0), c - beam, 0.020, steel);
                m.slab(V(0.14, 0.62, 0.05), V(0.30, 0.24, 0.26), rust);
                m.slab(V(0.11, 0.59, 0.31), V(0.36, 0.30, 0.04), steel);
                m.rod(
                    V(1.4, 0.4, 0.0),
                    V(1.4, 0.4, 0.5),
                    0.26,
                    mat(0.72, 0.70, 0.62),
                );
                m.rod(V(1.4, 0.4, 0.3), V(1.4, 0.4, 0.38), 0.27, HOUSE);
                m.rod(
                    V(0.4, 1.6, 0.0),
                    V(0.4, 1.6, 0.36),
                    0.22,
                    mat(0.72, 0.70, 0.62),
                );
            }
            Civil::Infirmary => {
                let white = mat(0.88, 0.87, 0.83).with(Pattern::Windows(0.24));
                m.slab(V(0.08, 0.08, 0.0), V(1.84, 1.84, 0.04), paving);
                m.slab(V(0.2, 0.2, 0.04), V(1.5, 1.1, 0.8), white);
                m.slab(V(0.35, 1.25, 0.04), V(0.7, 0.5, 0.45), white);
                m.slab(V(0.16, 0.16, 0.84), V(1.58, 1.18, 0.05), HOUSE);
                let green = mat(0.15, 0.62, 0.30);
                // A cross that is read from the air: green on a white disc.
                m.rod(
                    V(0.95, 0.75, 0.885),
                    V(0.95, 0.75, 0.90),
                    0.50,
                    mat(0.96, 0.96, 0.94),
                );
                m.slab(V(0.57, 0.64, 0.90), V(0.76, 0.22, 0.03), green);
                m.slab(V(0.84, 0.37, 0.90), V(0.22, 0.76, 0.03), green);
            }
            Civil::Workshop => {
                m.slab(V(0.08, 0.08, 0.0), V(1.84, 1.84, 0.04), paving);
                m.slab(
                    V(0.2, 0.2, 0.04),
                    V(1.5, 1.2, 0.6),
                    mat(0.70, 0.69, 0.64).with(Pattern::Ribs(0.14)),
                );
                m.wedge(
                    V(0.16, 0.16, 0.64),
                    V(1.58, 1.28, 0.32),
                    0.03,
                    0.55,
                    mat(0.40, 0.44, 0.46).with(Pattern::Ribs(0.1)),
                );
                m.slab(V(0.5, 1.4, 0.04), V(0.8, 0.03, 0.45), mat(0.12, 0.12, 0.13));
                m.slab(V(0.4, 1.4, 0.5), V(1.0, 0.06, 0.1), HOUSE);
                m.rod(
                    V(1.75, 1.65, 0.12),
                    V(1.75, 1.65, 0.24),
                    0.14,
                    mat(0.12, 0.12, 0.13),
                );
            }
            Civil::Cottage => {
                m.slab(
                    V(0.10, 0.14, 0.0),
                    V(0.78, 0.70, 0.64),
                    mat(0.82, 0.74, 0.58).with(Pattern::Windows(0.24)),
                );
                m.wedge(
                    V(0.03, 0.07, 0.64),
                    V(0.92, 0.84, 0.42),
                    0.03,
                    0.39,
                    mat(0.62, 0.24, 0.15).with(Pattern::Ribs(0.07)),
                );
                m.slab(
                    V(0.68, 0.30, 0.66),
                    V(0.13, 0.13, 0.52),
                    mat(0.5, 0.36, 0.3).with(Pattern::Bricks(0.05)),
                );
            }
            Civil::Flats => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                m.slab(
                    V(0.2, 0.2, 0.04),
                    V(1.5, 0.75, 1.5),
                    mat(0.70, 0.58, 0.46).with(Pattern::Windows(0.22)),
                );
                m.slab(
                    V(0.2, 0.9, 0.04),
                    V(0.7, 0.8, 1.05),
                    mat(0.62, 0.50, 0.40).with(Pattern::Windows(0.22)),
                );
                m.slab(
                    V(0.17, 0.17, 1.54),
                    V(1.56, 0.81, 0.06),
                    mat(0.42, 0.38, 0.36),
                );
                m.slab(V(1.2, 0.35, 1.6), V(0.25, 0.25, 0.2), steel);
                m.ball(
                    V(1.4, 1.4, 0.2),
                    V(0.2, 0.2, 0.25),
                    mat(0.16, 0.36, 0.14).with(Pattern::Mottle(0.06)),
                );
            }
            Civil::Shop => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                // Three narrow houses of different heights, each with its own
                // front, awning and roof.
                let fronts = [
                    (mat(0.78, 0.66, 0.44), mat(0.62, 0.18, 0.14), 1.00),
                    (mat(0.56, 0.62, 0.62), mat(0.16, 0.38, 0.30), 1.30),
                    (mat(0.70, 0.42, 0.32), mat(0.76, 0.58, 0.20), 0.86),
                ];
                for (i, (wall, cloth, h)) in fronts.into_iter().enumerate() {
                    let y = 0.14 + 0.58 * i as f32;
                    m.slab(
                        V(0.20, y, 0.04),
                        V(1.22, 0.57, h),
                        wall.with(Pattern::Windows(0.21)),
                    );
                    m.slab(
                        V(0.18, y - 0.01, h),
                        V(1.27, 0.59, 0.09),
                        mat(0.40, 0.37, 0.34),
                    );
                    // Shop window, awning and sign.
                    m.slab(
                        V(1.41, y + 0.06, 0.08),
                        V(0.03, 0.45, 0.24),
                        glow(1.0, 0.72, 0.18),
                    );
                    m.taper(
                        V(1.40, y + 0.03, 0.34),
                        V(0.30, 0.51, 0.09),
                        [0.0, 0.24, 0.0, 0.0],
                        cloth.with(Pattern::Ribs(0.12)),
                    );
                    m.rod(
                        V(0.45, y + 0.15, h + 0.08),
                        V(0.45, y + 0.15, h + 0.26),
                        0.05,
                        mat(0.50, 0.30, 0.22),
                    );
                    m.slab(V(0.80, y + 0.25, h + 0.08), V(0.24, 0.18, 0.10), steel);
                }
            }
            Civil::Hotel => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.80, 0.74, 0.66).with(Pattern::Windows(0.20));
                let ledge = mat(0.90, 0.87, 0.80);
                let slate = mat(0.24, 0.32, 0.40).with(Pattern::Ribs(0.10));
                // Two wings meet at a round corner under a dome.
                for (at, size) in [
                    (V(0.22, 0.22, 0.04), V(0.72, 1.40, 1.30)),
                    (V(0.22, 0.22, 0.04), V(1.40, 0.72, 1.30)),
                ] {
                    m.slab(at, size, wall);
                    for z in [0.40, 0.86, 1.30] {
                        m.slab(
                            V(at.0 - 0.03, at.1 - 0.03, z),
                            V(size.0 + 0.06, size.1 + 0.06, 0.045),
                            ledge,
                        );
                    }
                    m.taper(
                        V(at.0, at.1, 1.34),
                        V(size.0, size.1, 0.30),
                        [0.18; 4],
                        slate,
                    );
                }
                m.rod(V(0.96, 0.96, 0.04), V(0.96, 0.96, 1.52), 0.30, wall);
                m.ball(V(0.96, 0.96, 1.52), V(0.30, 0.30, 0.26), slate);
                m.rod(V(0.96, 0.96, 1.76), V(0.96, 0.96, 1.98), 0.02, steel);
                // A lit porch in the court.
                m.slab(
                    V(1.10, 1.10, 0.30),
                    V(0.42, 0.42, 0.05),
                    mat(0.62, 0.18, 0.14),
                );
                m.slab(
                    V(1.12, 1.12, 0.27),
                    V(0.38, 0.38, 0.03),
                    glow(1.0, 0.72, 0.18),
                );
                for (x, y) in [(1.48, 1.14), (1.14, 1.48), (1.48, 1.48)] {
                    m.rod(V(x, y, 0.04), V(x, y, 0.30), 0.02, steel);
                }
                for (x, y) in [(1.70, 0.60), (0.60, 1.70)] {
                    m.ball(
                        V(x, y, 0.16),
                        V(0.13, 0.13, 0.15),
                        mat(0.20, 0.40, 0.16).with(Pattern::Leaves(0.08)),
                    );
                }
            }
            Civil::Cinema => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.60, 0.56, 0.50).with(Pattern::Bricks(0.07));
                // A long barrel-roofed hall behind a stepped front.
                m.slab(V(0.15, 0.30, 0.04), V(1.20, 1.40, 0.78), wall);
                m.cone(
                    V(0.16, 1.00, 0.70),
                    V(1.30, 1.00, 0.70),
                    0.66,
                    0.66,
                    mat(0.42, 0.45, 0.47).with(Pattern::Ribs(0.14)),
                );
                let cream = mat(0.88, 0.82, 0.68);
                for (y, w, h) in [(0.25, 1.50, 1.05), (0.50, 1.00, 1.42), (0.80, 0.40, 1.80)] {
                    m.slab(V(1.28, y, 0.04), V(0.16, w, h), cream);
                }
                // The name in lights down the middle, a canopy edged with bulbs.
                m.slab(
                    V(1.43, 0.91, 0.60),
                    V(0.03, 0.18, 1.16),
                    mat(0.30, 0.12, 0.10),
                );
                for i in 0..6 {
                    // Letters of old tubes; one of them is out.
                    let tube = if i == 4 {
                        mat(0.34, 0.16, 0.14)
                    } else {
                        glow(0.86, 0.24, 0.12)
                    };
                    m.slab(
                        V(1.45, 0.94, 0.66 + 0.18 * i as f32),
                        V(0.03, 0.12, 0.11),
                        tube,
                    );
                }
                m.slab(
                    V(1.42, 0.35, 0.40),
                    V(0.34, 1.30, 0.09),
                    mat(0.24, 0.22, 0.26),
                );
                for i in 0..9 {
                    let y = 0.38 + 0.155 * i as f32;
                    let on = ((i as f32 / 3.0 + t * 2.0).fract()) < 0.6;
                    m.ball(
                        V(1.77, y, 0.445),
                        V(0.035, 0.035, 0.035),
                        if on {
                            glow(1.0, 0.97, 0.55)
                        } else {
                            mat(0.55, 0.45, 0.25)
                        },
                    );
                }
                m.slab(
                    V(1.43, 0.62, 0.06),
                    V(0.03, 0.76, 0.30),
                    glow(1.0, 0.72, 0.18),
                );
            }
            Civil::Store => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.66, 0.64, 0.52).with(Pattern::Bricks(0.075));
                m.slab(V(0.18, 0.18, 0.04), V(1.36, 1.56, 0.86), wall);
                // Three gabled roofs in a row.
                for i in 0..3 {
                    let y = 0.18 + 0.52 * i as f32;
                    m.taper(
                        V(0.15, y, 0.90),
                        V(1.42, 0.52, 0.30),
                        [0.0, 0.0, 0.25, 0.25],
                        mat(0.40, 0.42, 0.44).with(Pattern::Ribs(0.10)),
                    );
                }
                for y in [0.32, 0.84, 1.36] {
                    m.slab(
                        V(1.53, y, 0.10),
                        V(0.03, 0.26, 0.42),
                        mat(0.24, 0.38, 0.42).with(Pattern::Ribs(0.07)),
                    );
                    m.ball(
                        V(1.58, y + 0.13, 0.62),
                        V(0.035, 0.035, 0.035),
                        glow(1.0, 0.72, 0.18),
                    );
                }
                // Crates and barrels wait by the ramp.
                for (x, y, r) in [(1.72, 0.30, 0.10), (1.70, 0.54, 0.08), (1.74, 1.62, 0.09)] {
                    m.slab(
                        V(x - r, y - r, 0.04),
                        V(2.0 * r, 2.0 * r, 1.8 * r),
                        mat(0.62, 0.46, 0.28).with(Pattern::Ribs(0.07)),
                    );
                }
                for y in [1.02, 1.18] {
                    m.rod(
                        V(1.74, y, 0.04),
                        V(1.74, y, 0.24),
                        0.07,
                        mat(0.20, 0.36, 0.46),
                    );
                }
            }
            Civil::Tower => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let glass = mat(0.34, 0.45, 0.55).with(Pattern::Windows(0.17));
                m.slab(
                    V(0.25, 0.25, 0.04),
                    V(1.45, 1.45, 0.7),
                    mat(0.6, 0.6, 0.58).with(Pattern::Windows(0.2)),
                );
                m.slab(V(0.4, 0.4, 0.74), V(1.1, 1.1, 1.8), glass);
                m.taper(
                    V(0.4, 0.4, 2.54),
                    V(1.1, 1.1, 0.3),
                    [0.3; 4],
                    mat(0.5, 0.55, 0.58),
                );
                m.rod(V(0.95, 0.95, 2.8), V(0.95, 0.95, 3.3), 0.025, steel);
                m.ball(
                    V(0.95, 0.95, 3.3),
                    V(0.05, 0.05, 0.05),
                    glow(1.0, 0.1, 0.08),
                );
            }
            Civil::Terrace => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let lawn = mat(0.24, 0.44, 0.18).with(Pattern::Mottle(0.07));
                for (i, (y, h)) in [(0.18, 1.35), (0.70, 0.92), (1.22, 0.50)]
                    .into_iter()
                    .enumerate()
                {
                    let tone = [
                        mat(0.80, 0.76, 0.68),
                        mat(0.74, 0.70, 0.62),
                        mat(0.68, 0.64, 0.57),
                    ][i];
                    m.slab(
                        V(0.2, y, 0.04),
                        V(1.6, 0.53, h),
                        tone.with(Pattern::Windows(0.20)),
                    );
                    m.slab(V(0.17, y - 0.03, h + 0.04), V(1.66, 0.58, 0.05), steel);
                    m.slab(V(0.25, y + 0.05, h + 0.09), V(1.50, 0.38, 0.03), lawn);
                    for k in 0..4 {
                        let x = 0.40 + 0.38 * k as f32 + 0.07 * i as f32;
                        let r = 0.09 + 0.03 * crate::solid::noise(k, i as i32, 4);
                        m.ball(V(x, y + 0.24, h + 0.17), V(r, r, r), lawn);
                    }
                }
                m.slab(V(1.35, 0.3, 1.45), V(0.28, 0.25, 0.22), steel);
            }
            Civil::Rotunda => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let c = |z: f32| V(1.0, 1.0, z);
                m.rod(c(0.04), c(0.30), 0.82, mat(0.62, 0.52, 0.42));
                m.rod(c(0.30), c(0.36), 0.86, mat(0.76, 0.72, 0.64));
                for i in 0..7 {
                    let z = 0.36 + i as f32 * 0.28;
                    m.rod(
                        c(z),
                        c(z + 0.23),
                        0.60,
                        mat(0.24, 0.40, 0.46).with(Pattern::Windows(0.18)),
                    );
                    m.rod(c(z + 0.21), c(z + 0.28), 0.66, mat(0.72, 0.68, 0.60));
                }
                m.rod(c(2.32), c(2.46), 0.40, mat(0.24, 0.40, 0.46));
                m.ball(c(2.46), V(0.40, 0.40, 0.22), mat(0.62, 0.40, 0.22));
                m.rod(c(2.6), c(3.0), 0.025, steel);
            }
            Civil::Farm => {
                m.slab(
                    V(0.10, 0.12, 0.0),
                    V(1.30, 1.00, 0.72),
                    mat(0.55, 0.20, 0.14).with(Pattern::Ribs(0.1)),
                );
                m.wedge(
                    V(0.04, 0.06, 0.72),
                    V(1.42, 1.12, 0.56),
                    0.03,
                    0.52,
                    mat(0.45, 0.42, 0.40).with(Pattern::Ribs(0.09)),
                );
                m.slab(
                    V(0.50, 1.12, 0.0),
                    V(0.50, 0.03, 0.52),
                    mat(0.88, 0.84, 0.74),
                );
                m.rod(
                    V(1.70, 0.5, 0.0),
                    V(1.70, 0.5, 1.45),
                    0.27,
                    mat(0.68, 0.70, 0.70),
                );
                m.ball(
                    V(1.70, 0.5, 1.45),
                    V(0.27, 0.27, 0.20),
                    mat(0.60, 0.26, 0.18),
                );
                m.ball(
                    V(0.45, 1.6, 0.0),
                    V(0.3, 0.22, 0.24),
                    mat(0.84, 0.68, 0.30).with(Pattern::Mottle(0.05)),
                );
                m.ball(
                    V(1.2, 1.55, 0.0),
                    V(0.26, 0.24, 0.2),
                    mat(0.84, 0.68, 0.30).with(Pattern::Mottle(0.05)),
                );
            }
            Civil::Cistern => {
                for (x, y) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    m.rod(
                        V(x, y, 0.0),
                        V(0.5 + (x - 0.5) * 0.7, 0.5 + (y - 0.5) * 0.7, 0.9),
                        0.03,
                        steel,
                    );
                }
                m.rod(
                    V(0.5, 0.5, 0.9),
                    V(0.5, 0.5, 1.3),
                    0.34,
                    mat(0.58, 0.42, 0.28).with(Pattern::Ribs(0.09)),
                );
                m.cone(
                    V(0.5, 0.5, 1.3),
                    V(0.5, 0.5, 1.52),
                    0.37,
                    0.04,
                    mat(0.42, 0.40, 0.38),
                );
            }
            Civil::Ruin => {
                let stone = mat(0.72, 0.68, 0.58).with(Pattern::Mottle(0.09));
                m.slab(V(0.1, 0.1, 0.0), V(1.8, 1.8, 0.1), stone);
                m.slab(V(0.25, 0.25, 0.1), V(1.5, 1.5, 0.08), stone);
                for i in 0..4 {
                    for (j, x) in [(0, 0.4), (1, 1.6)] {
                        let y = 0.4 + i as f32 * 0.4;
                        let h = if (i + j) % 3 == 1 { 0.35 } else { 1.0 };
                        m.rod(V(x, y, 0.18), V(x, y, 0.18 + h), 0.09, stone);
                    }
                }
                m.slab(V(0.28, 0.28, 1.18), V(0.24, 0.6, 0.12), stone);
                m.ball(V(1.0, 1.0, 0.2), V(0.22, 0.15, 0.1), stone);
            }
            Civil::Lamp => {
                // A swan neck holds a hooded lamp over the road.
                let dark = steel.dim(0.55);
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.98), 0.028, dark);
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.16), 0.055, dark);
                m.rod(V(0.5, 0.5, 0.96), V(0.64, 0.5, 1.06), 0.022, dark);
                m.rod(V(0.63, 0.5, 1.06), V(0.80, 0.5, 1.04), 0.022, dark);
                m.slab(V(0.68, 0.44, 1.00), V(0.22, 0.12, 0.05), steel);
                m.slab(
                    V(0.70, 0.455, 0.975),
                    V(0.18, 0.09, 0.028),
                    glow(1.0, 0.90, 0.55),
                );
            }
        }
        m
    }

    /// The fortified model shown while garrisoned (S-0108 claim 2, body frames
    /// 2 and 3): civilian lights blacked out, windows planked with timber
    /// boards and firing slits, sandbag barricades at entrances and terraces,
    /// and banners/flags in the garrisoning player's house colour.
    pub fn garrisoned_model(self) -> Model {
        if let Civil::Twin(k) = self {
            let (of, tint) = TWINS[usize::from(k)];
            return of
                .garrisoned_model()
                .mirror_y()
                .yaw(std::f32::consts::FRAC_PI_2)
                .tinted(tint);
        }
        let mut m = self.model(0.0).doused(1.1, 91);
        if !self.occupiable() {
            return m;
        }
        m.board_windows();
        match self {
            Civil::Cottage => {
                // Boarded doors/windows, front sandbags, trim eave pennants and roof flag.
                boarded_opening(&mut m, V(0.885, 0.26, 0.12), true, 0.44, 0.32, 101);
                boarded_opening(&mut m, V(0.28, 0.845, 0.06), false, 0.40, 0.38, 102);
                sandbags(&mut m, V(0.93, 0.16, 0.0), V(0.93, 0.88, 0.0), 2, 103);
                sandbags(&mut m, V(0.14, 0.91, 0.0), V(0.90, 0.91, 0.0), 2, 104);
                drape(&mut m, V(0.895, 0.24, 0.48), false, 0.46, 0.14);
                drape(&mut m, V(0.22, 0.855, 0.48), true, 0.48, 0.14);
                flag(&mut m, V(0.42, 0.48, 0.95), 0.38, 0.72, true, 105);
            }
            Civil::Flats => {
                boarded_opening(&mut m, V(1.705, 0.32, 0.08), true, 0.50, 0.36, 201);
                boarded_opening(&mut m, V(0.30, 1.705, 0.08), false, 0.46, 0.36, 202);
                sandbags(&mut m, V(0.98, 1.76, 0.04), V(1.78, 1.76, 0.04), 2, 203);
                sandbags(&mut m, V(1.78, 0.98, 0.04), V(1.78, 1.74, 0.04), 2, 204);
                sandbags(&mut m, V(0.28, 1.64, 1.09), V(0.84, 1.64, 1.09), 2, 205);
                // Replace the civilian wall sign with a vertical faction banner,
                // add a slim balcony pennant and parapet trim so boarded windows stay clear.
                drape(&mut m, V(0.925, 1.04, 0.52), false, 0.42, 0.42);
                drape(&mut m, V(1.22, 1.10, 0.82), true, 0.32, 0.42);
                m.slab(V(1.705, 0.17, 1.54), V(0.035, 0.81, 0.06), TRIM_HOUSE);
                m.slab(V(0.17, 0.955, 1.54), V(1.56, 0.035, 0.06), TRIM_HOUSE);
                flag(&mut m, V(0.68, 0.55, 1.60), 0.50, 0.95, true, 206);
            }
            Civil::Tower => {
                boarded_opening(&mut m, V(1.705, 0.64, 0.08), true, 0.64, 0.38, 301);
                boarded_opening(&mut m, V(0.64, 1.705, 0.08), false, 0.64, 0.38, 302);
                sandbags(&mut m, V(1.80, 0.34, 0.04), V(1.80, 1.76, 0.04), 2, 303);
                sandbags(&mut m, V(0.34, 1.80, 0.04), V(1.76, 1.80, 0.04), 2, 304);
                sandbags(&mut m, V(1.63, 0.36, 0.74), V(1.63, 1.63, 0.74), 2, 305);
                sandbags(&mut m, V(0.36, 1.63, 0.74), V(1.61, 1.63, 0.74), 2, 306);
                // Slim tall vertical banners flanking the boarded-up glass facade.
                drape(&mut m, V(1.515, 0.82, 1.32), false, 0.28, 0.96);
                drape(&mut m, V(0.82, 1.515, 1.32), true, 0.28, 0.96);
                m.slab(V(1.69, 0.24, 0.68), V(0.035, 1.47, 0.065), TRIM_HOUSE);
                m.slab(V(0.24, 1.69, 0.68), V(1.47, 0.035, 0.065), TRIM_HOUSE);
                flag(&mut m, V(0.95, 0.95, 2.80), 0.54, 1.0, true, 307);
            }
            Civil::Terrace => {
                boarded_opening(&mut m, V(0.66, 1.755, 0.08), false, 0.66, 0.34, 401);
                boarded_opening(&mut m, V(1.805, 0.26, 0.08), true, 0.42, 0.36, 402);
                sandbags(&mut m, V(0.24, 1.83, 0.04), V(1.76, 1.83, 0.04), 2, 403);
                sandbags(&mut m, V(0.28, 1.69, 0.59), V(1.72, 1.69, 0.59), 2, 404);
                sandbags(&mut m, V(0.28, 1.17, 1.01), V(1.72, 1.17, 1.01), 2, 405);
                sandbags(&mut m, V(0.28, 0.65, 1.44), V(1.72, 0.65, 1.44), 2, 406);
                // Compact draped terrace banners and parapet accents leaving windows open to view.
                drape(&mut m, V(1.24, 1.785, 0.26), true, 0.44, 0.28);
                drape(&mut m, V(0.38, 1.265, 0.68), true, 0.46, 0.28);
                drape(&mut m, V(1.815, 0.30, 0.88), false, 0.30, 0.46);
                m.slab(V(0.17, 0.725, 1.39), V(1.66, 0.035, 0.055), TRIM_HOUSE);
                flag(&mut m, V(0.75, 0.42, 1.47), 0.48, 0.90, true, 407);
            }
            Civil::Rotunda => {
                // Curved sandbag breastworks at ground level and podium ledge.
                let arc_bags = |m: &mut Model, r: f32, z: f32, layers: i32, seed: i32| {
                    let steps = 10;
                    for i in 0..steps {
                        let a0 = -0.35 + (i as f32 / steps as f32) * 2.25;
                        let a1 = -0.35 + ((i + 1) as f32 / steps as f32) * 2.25;
                        let p0 = V(1.0 + r * a0.cos(), 1.0 + r * a0.sin(), z);
                        let p1 = V(1.0 + r * a1.cos(), 1.0 + r * a1.sin(), z);
                        sandbags(m, p0, p1, layers, seed + i * 11);
                    }
                };
                arc_bags(&mut m, 0.88, 0.04, 2, 501);
                arc_bags(&mut m, 0.74, 0.36, 2, 550);
                // Timber planks wedged across the front ground entry.
                let timber = wood(502);
                for k in 0..3 {
                    let z = 0.09 + 0.08 * k as f32;
                    m.rod(
                        V(1.48, 1.74, z),
                        V(1.74, 1.48, z + 0.02 * (k % 2) as f32),
                        0.032,
                        timber,
                    );
                }
                // Crisp house-colour cornice ring and top drum collar, leaving the
                // boarded curved windows unobstructed.
                m.rod(V(1.0, 1.0, 0.29), V(1.0, 1.0, 0.365), 0.875, TRIM_HOUSE);
                m.rod(V(1.0, 1.0, 2.24), V(1.0, 1.0, 2.34), 0.675, TRIM_HOUSE);
                drape(&mut m, V(1.62, 0.88, 1.38), false, 0.26, 0.68);
                drape(&mut m, V(0.88, 1.62, 1.38), true, 0.26, 0.68);
                flag(&mut m, V(1.0, 1.0, 2.64), 0.52, 0.95, true, 503);
            }
            Civil::Farm => {
                // Board up the wide barn door and cut planked ports on the +X wall.
                boarded_opening(&mut m, V(0.46, 1.145, 0.04), false, 0.58, 0.50, 601);
                boarded_opening(&mut m, V(1.405, 0.30, 0.18), true, 0.58, 0.36, 602);
                sandbags(&mut m, V(0.16, 1.32, 0.0), V(1.38, 1.32, 0.0), 2, 603);
                sandbags(&mut m, V(1.47, 0.82, 0.0), V(1.47, 1.30, 0.0), 2, 604);
                // Prominent house-colour band around the tall silo and compact barn banner.
                m.rod(V(1.70, 0.50, 0.96), V(1.70, 0.50, 1.24), 0.285, TRIM_HOUSE);
                drape(&mut m, V(0.48, 1.135, 0.54), true, 0.54, 0.18);
                drape(&mut m, V(1.415, 0.34, 0.52), false, 0.48, 0.20);
                // Plant the flagpole cleanly on the barn ridge.
                flag(&mut m, V(0.75, 0.62, 1.18), 0.46, 0.88, true, 605);
            }
            Civil::Ruin => {
                // Nail improvised timber walls and stack sandbags between columns.
                boarded_opening(&mut m, V(1.56, 0.44, 0.18), true, 1.12, 0.62, 701);
                boarded_opening(&mut m, V(0.44, 1.56, 0.18), false, 1.12, 0.62, 702);
                sandbags(&mut m, V(0.32, 1.67, 0.18), V(1.67, 1.67, 0.18), 3, 703);
                sandbags(&mut m, V(1.67, 0.34, 0.18), V(1.67, 1.65, 0.18), 3, 704);
                drape(&mut m, V(0.525, 0.36, 0.64), false, 0.38, 0.54);
                drape(&mut m, V(1.61, 0.78, 0.46), false, 0.40, 0.32);
                drape(&mut m, V(0.78, 1.61, 0.46), true, 0.40, 0.32);
                flag(&mut m, V(0.98, 0.98, 0.18), 1.38, 0.95, true, 705);
            }
            Civil::Shop => {
                // Board over all three ground-floor shop windows.
                for i in 0..3 {
                    let y = 0.14 + 0.58 * i as f32;
                    boarded_opening(&mut m, V(1.425, y + 0.04, 0.06), true, 0.49, 0.28, 801 + i);
                }
                sandbags(&mut m, V(1.75, 0.16, 0.04), V(1.75, 1.84, 0.04), 2, 810);
                sandbags(&mut m, V(0.24, 1.86, 0.04), V(1.72, 1.86, 0.04), 2, 811);
                // Compact banners on the center tall shop and +Y end wall so boarded windows show.
                drape(&mut m, V(1.44, 0.84, 0.84), false, 0.34, 0.38);
                drape(&mut m, V(0.56, 1.865, 0.44), true, 0.48, 0.34);
                m.slab(V(1.43, 0.14, 0.98), V(0.03, 0.56, 0.06), TRIM_HOUSE);
                m.slab(V(1.43, 1.30, 0.84), V(0.03, 0.56, 0.06), TRIM_HOUSE);
                flag(&mut m, V(0.84, 0.98, 1.37), 0.48, 0.90, true, 812);
            }
            Civil::Hotel => {
                // Board up the courtyard porch openings and fortify the courtyard.
                boarded_opening(&mut m, V(1.47, 1.12, 0.04), true, 0.36, 0.26, 901);
                boarded_opening(&mut m, V(1.12, 1.47, 0.04), false, 0.36, 0.26, 902);
                sandbags(&mut m, V(1.08, 1.56, 0.04), V(1.58, 1.56, 0.04), 2, 903);
                sandbags(&mut m, V(1.56, 1.08, 0.04), V(1.56, 1.54, 0.04), 2, 904);
                // Narrow classic vertical banners flanking the wings + dome collar.
                drape(&mut m, V(1.645, 0.46, 0.56), false, 0.26, 0.68);
                drape(&mut m, V(0.46, 1.645, 0.56), true, 0.26, 0.68);
                m.rod(V(0.96, 0.96, 1.36), V(0.96, 0.96, 1.48), 0.315, TRIM_HOUSE);
                flag(&mut m, V(0.96, 0.96, 1.76), 0.48, 0.90, true, 905);
            }
            Civil::Cinema => {
                // Plank the ticket windows and add a brick-wall firing port.
                boarded_opening(&mut m, V(1.445, 0.58, 0.06), true, 0.84, 0.32, 1001);
                boarded_opening(&mut m, V(0.42, 1.705, 0.14), false, 0.66, 0.36, 1002);
                // Sidewalk barricade plus a sandbag nest atop the marquee canopy.
                sandbags(&mut m, V(1.78, 0.36, 0.04), V(1.78, 1.64, 0.04), 2, 1003);
                sandbags(&mut m, V(1.68, 0.42, 0.49), V(1.68, 1.58, 0.49), 2, 1004);
                // House-colour banner across the marquee fascia, neon tower and side wall.
                m.slab(V(1.755, 0.35, 0.39), V(0.035, 1.30, 0.11), BANNER);
                drape(&mut m, V(1.465, 0.88, 0.72), false, 0.24, 0.82);
                drape(&mut m, V(0.48, 1.715, 0.48), true, 0.48, 0.30);
                flag(&mut m, V(1.36, 1.00, 1.84), 0.46, 0.88, true, 1005);
            }
            Civil::Store => {
                // Board all three loading-bay doors and cut a +Y firing port.
                for (i, y) in [0.30, 0.82, 1.34].into_iter().enumerate() {
                    boarded_opening(&mut m, V(1.555, y, 0.08), true, 0.30, 0.44, 1101 + i as i32);
                }
                boarded_opening(&mut m, V(0.46, 1.745, 0.16), false, 0.78, 0.36, 1105);
                sandbags(&mut m, V(1.78, 0.22, 0.04), V(1.78, 1.66, 0.04), 2, 1106);
                sandbags(&mut m, V(0.24, 1.82, 0.04), V(1.68, 1.82, 0.04), 2, 1107);
                drape(&mut m, V(1.565, 0.46, 0.64), false, 0.96, 0.20);
                drape(&mut m, V(0.56, 1.755, 0.54), true, 0.56, 0.30);
                flag(&mut m, V(0.86, 0.96, 1.18), 0.48, 0.90, true, 1108);
            }
            _ => {}
        }
        m
    }
}

/// Matte faction cloth in the garrisoning player's house colour.
const BANNER: Mat = PAINT.metal(0.0).with(Pattern::Ribs(0.07));
/// Painted house-colour trim band for parapets, cornices and silos.
const TRIM_HOUSE: Mat = PAINT.metal(0.15);

fn wood(seed: i32) -> Mat {
    let k = 0.86 + 0.26 * crate::solid::noise(seed, 3, 71);
    soft(0.64 * k, 0.43 * k, 0.21 * k).with(Pattern::Ribs(0.05))
}

/// A steel pole with a waving house-colour pennant oriented broadside to the
/// isometric camera (`eye = (1, 1, _)`).
fn flag(m: &mut Model, foot: V, height: f32, scale: f32, right: bool, seed: i32) {
    let iron = mat(0.22, 0.24, 0.27).metal(0.6);
    let top = foot + V(0.0, 0.0, height);
    m.rod(foot, top, 0.020, iron);
    m.ball(top + V(0.0, 0.0, 0.014), V(0.028, 0.028, 0.028), iron);
    // Stream perpendicular to `(1, 1, 0)` so the flag's broad face meets the camera.
    let dir = if right {
        V(0.707, -0.707, 0.0)
    } else {
        V(-0.707, 0.707, 0.0)
    };
    let out = V(-dir.1, dir.0, 0.0);
    let flag_h = 0.175 * scale;
    let panels = 4;
    let step = 0.082 * scale;
    for i in 0..panels {
        let u0 = i as f32 * step;
        let u1 = (i + 1) as f32 * step;
        let ripple = 0.020 * ((i as f32 * 1.4 + seed as f32).sin());
        let droop = -0.014 * i as f32 * scale;
        let center = top
            + V(0.0, 0.0, -flag_h * 0.5 + droop - 0.015)
            + dir.times((u0 + u1) * 0.5)
            + out.times(ripple);
        // Gentle pennant taper toward the flying end.
        let h_here = flag_h * (1.0 - 0.14 * i as f32);
        m.block(
            (center - out.times(0.013), center + out.times(0.013)),
            (dir, V(0.0, 0.0, 1.0)),
            (step * 1.08, h_here),
            (step * 1.08, h_here),
            BANNER,
        );
    }
}

/// A hanging house-colour banner mounted on a dark iron bar proud of a wall.
/// When `along_x` is true it spans `+X` on a `+Y` wall; otherwise it spans `+Y`
/// on a `+X` wall.
fn drape(m: &mut Model, corner: V, along_x: bool, width: f32, height: f32) {
    let iron = mat(0.18, 0.19, 0.21);
    if along_x {
        m.slab(corner, V(width, 0.026, height), BANNER);
        m.slab(
            corner + V(-0.02, -0.005, height),
            V(width + 0.04, 0.036, 0.026),
            iron,
        );
    } else {
        m.slab(corner, V(0.026, width, height), BANNER);
        m.slab(
            corner + V(-0.005, -0.02, height),
            V(0.036, width + 0.04, 0.026),
            iron,
        );
    }
}

/// A brick-staggered wall of burlap sandbags from `from` to `to`.
fn sandbags(m: &mut Model, from: V, to: V, layers: i32, seed: i32) {
    let span = to - from;
    let len = (span.0 * span.0 + span.1 * span.1).sqrt();
    if len < 0.05 {
        return;
    }
    let along = V(span.0 / len, span.1 / len, 0.0);
    let bag_len = 0.135;
    let count = ((len / bag_len).round() as i32).max(1);
    for layer in 0..layers {
        let stagger = if layer % 2 == 1 { 0.5 } else { 0.0 };
        let z = from.2 + 0.034 + layer as f32 * 0.056;
        let n = if layer % 2 == 1 && count > 1 {
            count - 1
        } else {
            count
        };
        for i in 0..n {
            let t = (i as f32 + 0.5 + stagger) / count as f32;
            let q = crate::solid::noise(i + layer * 19, seed, 83);
            let tone = 0.88 + 0.22 * q;
            let bag = soft(0.67 * tone, 0.59 * tone, 0.43 * tone).with(Pattern::Mottle(0.05));
            let pos = V(from.0 + span.0 * t, from.1 + span.1 * t, z);
            // Orient bag slightly longer along the wall direction.
            let rx = 0.056 + 0.028 * along.0.abs();
            let ry = 0.056 + 0.028 * along.1.abs();
            m.ball(pos, V(rx, ry, 0.038), bag);
        }
    }
}

/// Nailed timber planks over a doorway, shopfront or colonnade bay, with a
/// blacked-out interior firing slit between the boards.
fn boarded_opening(m: &mut Model, at: V, normal_x: bool, width: f32, height: f32, seed: i32) {
    let dark = soft(0.05, 0.05, 0.06);
    // Darkened interior behind the boards.
    if normal_x {
        m.slab(at, V(0.022, width, height), dark);
    } else {
        m.slab(at, V(width, 0.022, height), dark);
    }
    // Horizontal nailed planks leaving a clear dark firing slit near the middle.
    let bands = [(0.05, 0.16), (0.25, 0.16), (0.64, 0.16), (0.83, 0.15)];
    for (idx, &(f0, fh)) in bands.iter().enumerate() {
        let plank = wood(seed + idx as i32 * 7);
        let z = at.2 + height * f0;
        let bh = (height * fh).max(0.035);
        let over = 0.04;
        if normal_x {
            m.slab(
                V(at.0 + 0.016, at.1 - over, z),
                V(0.026, width + 2.0 * over, bh),
                plank,
            );
        } else {
            m.slab(
                V(at.0 - over, at.1 + 0.016, z),
                V(width + 2.0 * over, 0.026, bh),
                plank,
            );
        }
    }
    // Diagonal cross-brace timber nailed over the horizontal boards.
    let brace = wood(seed + 41);
    let (p0, p1) = if normal_x {
        (
            V(at.0 + 0.034, at.1 + 0.03, at.2 + height * 0.12),
            V(at.0 + 0.034, at.1 + width - 0.03, at.2 + height * 0.88),
        )
    } else {
        (
            V(at.0 + 0.03, at.1 + 0.034, at.2 + height * 0.12),
            V(at.0 + width - 0.03, at.1 + 0.034, at.2 + height * 0.88),
        )
    };
    m.rod(p0, p1, 0.024, brace);
}

#[cfg(test)]
mod garrison_tests {
    use super::*;
    use crate::palette;
    use crate::solid::Lens;

    #[test]
    fn garrisoned_civil_buildings_have_house_colour_and_visual_changes() {
        let mut occupiable_count = 0;
        let house_range = palette::HOUSE..palette::HOUSE + 16;
        for c in Civil::ALL {
            if !c.occupiable() {
                continue;
            }
            occupiable_count += 1;
            let (w, h) = c.size();
            let n = w + h;
            let mut lens = Lens::centred(n * 30 + 260, n * 30 + 220);
            lens.oy = (lens.h / 2) as f32;
            lens.samples = 1;
            let empty = lens.body(&c.model(0.0));
            let occ = lens.body(&c.garrisoned_model());

            let empty_house = empty.px.iter().filter(|p| house_range.contains(p)).count();
            let occ_house = occ.px.iter().filter(|p| house_range.contains(p)).count();
            let changed = empty.px.iter().zip(&occ.px).filter(|(a, b)| a != b).count();

            assert_eq!(
                empty_house, 0,
                "{c:?} unoccupied frame should not carry house colour"
            );
            assert!(
                occ_house >= 45,
                "{c:?} garrisoned frame has too few house-colour pixels: {occ_house}"
            );
            assert!(
                changed >= 150,
                "{c:?} garrisoned frame differs by only {changed} pixels"
            );
        }
        assert_eq!(occupiable_count, 17);
    }
}
