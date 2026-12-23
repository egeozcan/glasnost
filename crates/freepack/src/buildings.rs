//! The buildings: three building styles, one per side, and the shapes of
//! every role in each, plus the unaligned buildings of the maps.
//!
//! Models stand on a foundation whose top corner is the origin (S-0108
//! claim 8), x along its width and y along its height, in cells.

use crate::solid::{HOUSE, Mat, Model, Pattern, V, glow, mat};

/// A side's building style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// The Meridian Compact: pale ceramic shells, domes and glass.
    Meridian,
    /// The Kiln Combine: riveted iron, brick, chimneys and furnaces.
    Kiln,
    /// The Verdant Choir: grown shells, stalks and glowing sap.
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
                wall: mat(0.95, 0.97, 0.98).with(Pattern::Panels(0.27)),
                roof: mat(0.15, 0.35, 0.53).with(Pattern::Panels(0.24)),
                trim: mat(0.50, 0.55, 0.60),
                floor: mat(0.66, 0.71, 0.75).with(Pattern::Panels(0.33)),
                light: glow(0.35, 1.0, 0.95),
                dark: mat(0.10, 0.13, 0.18),
            },
            Style::Kiln => Look {
                wall: mat(0.60, 0.31, 0.21).with(Pattern::Bricks(0.085)),
                roof: mat(0.36, 0.37, 0.40).with(Pattern::Ribs(0.12)),
                trim: mat(0.27, 0.27, 0.29),
                floor: mat(0.42, 0.39, 0.35).with(Pattern::Panels(0.34)),
                light: glow(1.0, 0.38, 0.08),
                dark: mat(0.08, 0.06, 0.05),
            },
            Style::Choir => Look {
                wall: mat(0.37, 0.22, 0.54).with(Pattern::Flesh(0.17)),
                roof: mat(0.27, 0.50, 0.30).with(Pattern::Mottle(0.12)),
                trim: mat(0.68, 0.62, 0.44).with(Pattern::Ribs(0.09)),
                floor: mat(0.30, 0.27, 0.24).with(Pattern::Mottle(0.22)),
                light: glow(0.45, 1.0, 0.30),
                dark: mat(0.09, 0.05, 0.11),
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

const ORE: Mat = mat(0.92, 0.66, 0.16);
const GLASS: Mat = mat(0.20, 0.42, 0.60);
const HAZARD: Mat = mat(0.90, 0.72, 0.10).with(Pattern::Hazard(0.14));
const COAL: Mat = mat(0.13, 0.12, 0.13);

/// The Meridian Compact: round plans, white drums, glass domes and rings
/// that seem to float; nothing is crooked and nothing smokes.
fn meridian(m: &mut Model, role: Role, turn: f32) {
    let k = Style::Meridian.look();
    let white = mat(0.95, 0.97, 0.98);
    let plate = |m: &mut Model, x: f32, y: f32, r: f32| {
        m.cone(V(x, y, 0.0), V(x, y, 0.07), r, r - 0.05, k.floor);
        m.rod(V(x, y, 0.045), V(x, y, 0.075), r - 0.10, HOUSE);
        m.rod(V(x, y, 0.05), V(x, y, 0.085), r - 0.15, k.floor);
        m.rod(V(x, y, 0.05), V(x, y, 0.088), r - 0.30, k.trim);
        m.rod(V(x, y, 0.05), V(x, y, 0.092), r - 0.33, k.floor);
        // Lamps let into the rim, and service hatches between them.
        let n = (r * 8.0) as i32;
        for i in 0..n {
            let a = i as f32 * std::f32::consts::TAU / n as f32 + 0.2;
            let c = V(x, y, 0.075);
            m.ball(
                c + V(r - 0.06, 0.0, 0.0).yaw(a),
                V(0.03, 0.03, 0.025),
                k.light,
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
            V(x, y, h * 0.22),
            V(x, y, h * 0.22 + 0.025),
            r + 0.010,
            k.light,
        );
        m.rod(
            V(x, y, h * 0.36),
            V(x, y, h * 0.36 + 0.16 * h),
            r + 0.008,
            GLASS.with(Pattern::Windows(0.11)),
        );
        m.rod(
            V(x, y, h * 0.70),
            V(x, y, h * 0.70 + 0.07),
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
        m.ball(top, V(r * 0.93, r * 0.93, r * 0.66), k.roof);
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
        m.cone(V(x, y, z), V(x, y, z + h), 0.045, 0.01, white);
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
            m.rod(V(1.0, 1.0, 0.12), V(1.0, 1.0, 0.145), 0.62, k.light);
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
            m.ball(V(1.18, 1.18, 1.10), V(0.24, 0.24, 0.24), k.light);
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
            drum(m, 0.85, 0.85, 0.62, 0.85);
            m.vent(V(0.55, 1.25, 0.75), 0.8);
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
                m.ball(V(x, y, 0.52), V(0.36, 0.36, 0.36), white);
                m.rod(V(x, y, 0.49), V(x, y, 0.55), 0.375, HOUSE);
            }
            limb(
                m,
                &[V(0.62, 2.05, 0.85), V(0.9, 1.6, 1.0), V(1.35, 2.15, 0.85)],
                0.045,
                0.045,
                k.light,
            );
            // The ore pad with a lifting beam.
            m.rod(V(2.25, 1.5, 0.05), V(2.25, 1.5, 0.12), 0.56, k.trim);
            m.rod(V(2.25, 1.5, 0.10), V(2.25, 1.5, 0.125), 0.44, k.light);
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
            drum(m, 0.72, 0.74, 0.5, 0.48);
            // Three sleeping pods around a drill circle.
            for (x, y) in [(1.52, 0.55), (0.52, 1.52)] {
                m.ball(V(x, y, 0.05), V(0.30, 0.30, 0.34), k.wall);
                m.ball(V(x + 0.10, y + 0.10, 0.12), V(0.21, 0.21, 0.24), k.roof);
                m.rod(V(x, y, 0.36), V(x, y, 0.42), 0.07, k.trim);
                m.rod(V(x, y, 0.06), V(x, y, 0.08), 0.32, k.light);
                m.rod(V(x, y, 0.16), V(x, y, 0.21), 0.29, HOUSE);
            }
            m.rod(V(1.38, 1.38, 0.08), V(1.38, 1.38, 0.10), 0.34, k.trim);
            m.slab(V(0.98, 1.02, 0.05), V(0.22, 0.20, 0.32), k.dark);
            // A standing hologram.
            m.rod(V(1.38, 1.38, 0.10), V(1.38, 1.38, 0.13), 0.12, k.light);
            m.cone(V(1.38, 1.38, 0.3), V(1.38, 1.38, 0.62), 0.09, 0.03, k.light);
            m.ball(V(1.38, 1.38, 0.70), V(0.07, 0.07, 0.07), k.light);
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
            for x in [0.50, 1.22, 1.95] {
                m.slab(V(x, 1.36, 1.05), V(0.26, 0.28, 0.12), white);
                m.slab(V(x + 0.04, 1.40, 1.16), V(0.18, 0.20, 0.02), k.trim);
            }
            m.slab(V(0.30, 2.29, 0.14), V(2.05, 0.03, 0.03), k.light);
            for i in 0..5 {
                let x = 0.42 + i as f32 * 0.40;
                m.slab(V(x, 2.28, 0.18), V(0.22, 0.05, 0.12), GLASS);
            }
            m.slab(V(2.40, 0.72, 0.0), V(0.10, 0.14, 0.62), white);
            m.slab(V(2.40, 2.14, 0.0), V(0.10, 0.14, 0.62), white);
            m.rod(V(2.425, 1.5, 0.30), V(2.44, 1.5, 0.30), 0.64, k.dark);
            m.slab(V(2.42, 0.92, 0.0), V(0.05, 1.16, 0.35), k.dark);
            m.rod(V(2.43, 1.5, 0.94), V(2.50, 1.5, 0.94), 0.06, k.light);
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
                k.roof.dim(0.6),
            );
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
            // Glass discs under a tiled dome.
            for (i, r) in [0.74, 0.66].into_iter().enumerate() {
                let z = 0.05 + i as f32 * 0.36;
                m.rod(
                    V(1.0, 1.0, z),
                    V(1.0, 1.0, z + 0.28),
                    r - 0.06,
                    GLASS.with(Pattern::Windows(0.16)),
                );
                m.rod(V(1.0, 1.0, z + 0.28), V(1.0, 1.0, z + 0.36), r, white);
                if i == 1 {
                    m.rod(
                        V(1.0, 1.0, z + 0.30),
                        V(1.0, 1.0, z + 0.35),
                        r + 0.02,
                        HOUSE,
                    );
                }
            }
            m.ball(V(1.0, 1.0, 0.80), V(0.60, 0.60, 0.62), k.roof);
            // The dome's open slit, a telescope looking out of it.
            let d = V(0.55, 0.55, 0.62).unit();
            let c = V(1.0, 1.0, 0.80);
            m.rod(c + d.times(0.30), c + d.times(0.98), 0.15, white);
            m.rod(c + d.times(0.70), c + d.times(0.78), 0.17, HOUSE);
            m.rod(c + d.times(0.96), c + d.times(1.0), 0.115, k.light);
            ring(m, c, (X, Y), 0.80, 0.055, HOUSE);
            ring(
                m,
                c + V(0.0, 0.0, 0.05 * turn.sin()),
                (V(0.7071, -0.7071, 0.0), V(0.30, 0.30, 0.90).unit()),
                0.78,
                0.04,
                white,
            );
        }
        Role::Pad => {
            plate(m, 1.0, 1.0, 0.97);
            m.rod(V(1.0, 1.0, 0.08), V(1.0, 1.0, 0.16), 0.70, white);
            m.rod(V(1.0, 1.0, 0.15), V(1.0, 1.0, 0.165), 0.56, k.light);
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
                m.rod(p + V(0.0, 0.0, -0.1), p + V(0.0, 0.0, 0.18), 0.32, k.floor);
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
            for i in 0..3 {
                let p = V(1.35 + i as f32 * 0.35, 1.05 + i as f32 * 0.35, 0.0);
                m.ball(p, V(0.05, 0.05, 0.05), k.light);
            }
        }
        Role::Depot => {
            plate(m, 1.5, 1.5, 1.42);
            m.rod(V(1.5, 1.5, 0.08), V(1.5, 1.5, 0.12), 0.85, k.trim);
            m.rod(V(1.5, 1.5, 0.10), V(1.5, 1.5, 0.125), 0.70, k.light);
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
            m.slab(V(0.44, 0.44, 0.10), V(1.12, 1.12, 0.03), k.light);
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
            m.rod(V(0.95, 0.95, 0.12), V(0.95, 0.95, 0.145), 0.565, k.light);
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
    let iron = mat(0.25, 0.25, 0.28);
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
    let chimney = |m: &mut Model, x: f32, y: f32, r: f32, h: f32| {
        m.slab(
            V(x - r * 1.2, y - r * 1.2, 0.0),
            V(r * 2.4, r * 2.4, h * 0.24),
            k.wall,
        );
        m.cone(V(x, y, h * 0.2), V(x, y, h), r, r * 0.66, k.wall);
        m.rod(V(x, y, h * 0.60), V(x, y, h * 0.66), r * 0.90, iron);
        m.rod(V(x, y, h * 0.94), V(x, y, h * 1.01), r * 0.82, iron);
        m.rod(V(x, y, h * 1.0), V(x, y, h * 1.02), r * 0.55, k.light);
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
                V(0.02, s.1 - 0.10, 0.17),
                k.light,
            );
        }
    };
    let furnace = |m: &mut Model, x: f32, y: f32, w: f32, h: f32| {
        m.slab(V(x - 0.05, y - 0.03, 0.0), V(w + 0.1, 0.08, h + 0.08), iron);
        m.slab(V(x, y, 0.05), V(w, 0.06, h - 0.05), k.light);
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
            shed(m, V(0.2, 0.85, 0.05), V(1.55, 0.8, 0.6), 2, true);
            chimney(m, 0.5, 0.45, 0.27, 1.95);
            chimney(m, 1.35, 0.45, 0.27, 1.95);
            furnace(m, 0.32, 1.67, 0.34, 0.36);
            furnace(m, 1.08, 1.67, 0.34, 0.36);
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
            m.slab(V(1.36, 0.74, 1.12), V(0.22, 0.04, 0.18), k.light);
            m.slab(V(1.62, 0.48, 1.12), V(0.04, 0.22, 0.18), k.light);
            m.taper(
                V(1.25, 0.37, 1.36),
                V(0.44, 0.44, 0.34),
                [0.21, 0.21, 0.21, 0.21],
                HOUSE,
            );
            furnace(m, 0.72, 1.03, 0.52, 0.50);
            m.slab(V(0.28, 1.02, 0.26), V(0.26, 0.04, 0.18), k.light);
            m.slab(V(1.42, 1.02, 0.26), V(0.26, 0.04, 0.18), k.light);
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
            for (x, y) in [(0.3, 0.3), (1.7, 0.3), (0.3, 1.7), (1.7, 1.7)] {
                m.rod(V(x, y, 0.0), V(x, y, 1.5), 0.07, iron);
                m.rod(
                    V(x, y, 1.5),
                    V(1.0 + (x - 1.0) * 0.45, 1.0 + (y - 1.0) * 0.45, 1.75),
                    0.05,
                    iron,
                );
                m.ball(
                    V(1.0 + (x - 1.0) * 0.45, 1.0 + (y - 1.0) * 0.45, 1.75),
                    V(0.08, 0.08, 0.08),
                    k.light,
                );
            }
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
            // A control cabin on stilts and a fuel tank.
            for (x, y) in [(0.14, 0.14), (0.44, 0.14), (0.14, 0.44)] {
                m.rod(V(x, y, 0.0), V(x, y, 0.8), 0.03, iron);
            }
            m.slab(V(0.08, 0.08, 0.8), V(0.44, 0.44, 0.24), k.wall);
            m.slab(V(0.10, 0.5, 0.86), V(0.4, 0.03, 0.12), k.light);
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
            let u = V(0.0, 1.0, 0.0).yaw(0.35 * turn.sin() + 0.25);
            girder(m, c - u.times(0.45), c + u.times(1.6));
            m.slab(
                c - u.times(0.45) + V(-0.13, -0.13, -0.08),
                V(0.26, 0.26, 0.26),
                HOUSE,
            );
            let e = c + u.times(1.4);
            m.rod(V(e.0, e.1, 0.6), e, 0.015, iron);
            m.slab(V(e.0 - 0.12, e.1 - 0.12, 0.45), V(0.24, 0.24, 0.16), k.roof);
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
            heap(m, V(2.55, 0.4, 0.05), 0.22, 0.2, mat(0.38, 0.24, 0.17));
        }
        Role::Gun | Role::Flak => {
            m.taper(V(0.06, 0.06, 0.0), V(0.88, 0.88, 0.30), [0.12; 4], k.wall);
            m.slab(V(0.16, 0.16, 0.30), V(0.68, 0.68, 0.05), iron);
            for (x, y) in [(0.06, 0.06), (0.78, 0.06), (0.06, 0.78), (0.78, 0.78)] {
                m.slab(
                    V(x, y, 0.0),
                    V(0.16, 0.16, 0.34),
                    if role == Role::Gun { HOUSE } else { iron },
                );
            }
            if role == Role::Flak {
                m.slab(V(0.2, 0.90, 0.05), V(0.6, 0.05, 0.14), HOUSE);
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

/// The Verdant Choir: nothing is built, everything is grown: caps on
/// stalks, pods, thorns, petals and pools of sap on creeping roots.
fn choir(m: &mut Model, role: Role, turn: f32) {
    let k = Style::Choir.look();
    let (w, h) = role.size();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let sway = 0.05 * turn.sin();
    // The owner's colour, as living skin.
    let skin = HOUSE.with(Pattern::Flesh(0.17));
    let bone = mat(0.80, 0.74, 0.56);
    let leaf = mat(0.24, 0.48, 0.22).with(Pattern::Mottle(0.09));
    let roots = |m: &mut Model| {
        m.ball(V(cx, cy, 0.0), V(cx * 0.90, cy * 0.90, 0.07), k.floor);
        for i in 0..7 {
            let a = i as f32 * 0.8976 + cx;
            let f = V(cx * 0.95, 0.0, 0.0).yaw(a);
            let g = V(cx * 0.55, 0.0, 0.0).yaw(a + 0.35);
            limb(
                m,
                &[V(cx, cy, 0.05), V(cx, cy, 0.09) + g, V(cx, cy, 0.0) + f],
                0.12,
                0.03,
                k.floor,
            );
            // Thorns and blisters break from the roots.
            let p = V(cx, cy, 0.04) + V(cx * 0.80, 0.0, 0.0).yaw(a + 0.5);
            m.cone(p, p + V(0.05, 0.0, 0.20).yaw(a), 0.045, 0.008, bone);
            let q = V(cx, cy, 0.03) + V(cx * 0.74, 0.0, 0.0).yaw(a + 0.68);
            m.ball(q, V(0.085, 0.085, 0.07), k.wall);
            if i % 2 == 0 {
                m.ball(q + V(0.03, 0.03, 0.05), V(0.035, 0.035, 0.03), k.light);
            }
        }
    };
    // A mushroom: a stalk under a cap in the owner's colour with pale spots.
    let cap = |m: &mut Model, x: f32, y: f32, r: f32, h: f32, tone: Mat| {
        let top = V(x + sway * h, y - sway * h, h);
        limb(
            m,
            &[V(x, y, 0.0), V(x + r * 0.12, y - r * 0.08, h * 0.5), top],
            r * 0.34,
            r * 0.24,
            bone,
        );
        m.ball(top, V(r, r, r * 0.16), k.dark);
        m.ball(
            top + V(0.0, 0.0, 0.01),
            V(r * 1.02, r * 1.02, r * 0.52),
            tone,
        );
        for i in 0..4 {
            let a = i as f32 * 1.5708 + r * 9.0;
            // Poison glands and gill hooks, no cheerful spots.
            let q = V(r * 0.60, 0.0, r * 0.42).yaw(a);
            if i % 2 == 0 {
                m.ball(top + q, V(r * 0.17, r * 0.17, r * 0.10), k.light);
            }
            let e = top + V(r * 0.95, 0.0, 0.0).yaw(a + 0.8);
            m.cone(
                e,
                e + V(r * 0.12, 0.0, -r * 0.45).yaw(a + 0.8),
                r * 0.09,
                0.008,
                bone,
            );
        }
    };
    let pod = |m: &mut Model, x: f32, y: f32, r: f32, h: f32| {
        m.ball(V(x, y, h * 0.42), V(r, r, h * 0.58), k.wall);
        for i in 0..5 {
            let a = i as f32 * 1.2566 + r * 5.0;
            let c = V(x, y, 0.0);
            limb(
                m,
                &[
                    c + V(r * 1.08, 0.0, 0.0).yaw(a),
                    c + V(r * 1.04, 0.0, h * 0.45).yaw(a),
                    c + V(r * 0.35, 0.0, h * 0.99).yaw(a),
                ],
                0.05,
                0.025,
                bone,
            );
            // A vein between the ribs and a boil on every other one.
            let b = a + 0.62;
            limb(
                m,
                &[
                    c + V(r * 1.0, 0.0, 0.0).yaw(b),
                    c + V(r * 1.0, 0.0, h * 0.40).yaw(b + 0.10),
                    c + V(r * 0.80, 0.0, h * 0.74).yaw(b - 0.08),
                    c + V(r * 0.30, 0.0, h * 0.97).yaw(b),
                ],
                0.040,
                0.018,
                leaf,
            );
            if i % 2 == 0 {
                m.ball(
                    c + V(r * 0.93, 0.0, h * 0.56).yaw(b - 0.24),
                    V(0.05, 0.05, 0.055),
                    k.light,
                );
            }
        }
    };
    let mouth = |m: &mut Model, x: f32, y: f32, w: f32, h: f32, a: f32| {
        let n = V(0.0, 1.0, 0.0).yaw(a);
        let s = V(1.0, 0.0, 0.0).yaw(a);
        ring(
            m,
            V(x, y, h * 0.42) + n.times(0.02),
            (s.times(w), V(0.0, 0.0, h)),
            0.55,
            0.05,
            bone,
        );
        for (j, tone) in [(0.0, k.dark), (0.05, k.dark)] {
            m.ball(
                V(x, y, h * 0.38) + n.times(j),
                V(
                    w * 0.48 * s.0.abs() + 0.07,
                    w * 0.48 * s.1.abs() + 0.07,
                    h * 0.52,
                ),
                tone,
            );
        }
    };
    match role {
        Role::Yard => {
            roots(m);
            // The mother pod with a crown of petals.
            pod(m, 1.35, 1.35, 0.92, 1.35);
            for i in 0..6 {
                let a = i as f32 * 1.0472 + 0.3;
                let p = V(1.35, 1.35, 1.38) + V(0.36 + 0.04 * turn.sin(), 0.0, 0.0).yaw(a);
                // Hooked petals, tipped with bone.
                let q = V(1.35, 1.35, 1.38);
                limb(
                    m,
                    &[
                        q + V(0.10, 0.0, 0.0).yaw(a),
                        p + V(0.12, 0.0, 0.16).yaw(a),
                        p + V(0.34, 0.0, 0.10).yaw(a),
                    ],
                    0.15,
                    0.07,
                    skin,
                );
                m.cone(
                    p + V(0.34, 0.0, 0.10).yaw(a),
                    p + V(0.44, 0.0, -0.06).yaw(a),
                    0.06,
                    0.008,
                    bone,
                );
            }
            m.ball(V(1.35, 1.35, 1.46), V(0.18, 0.18, 0.16), k.light);
            // A younger pod leans against it, tied by a root arch.
            pod(m, 0.62, 1.95, 0.46, 0.80);
            m.ball(V(0.62, 1.95, 0.86), V(0.16, 0.16, 0.10), skin);
            limb(
                m,
                &[V(2.05, 0.55, 0.0), V(2.0, 0.75, 0.95), V(1.65, 1.05, 1.25)],
                0.13,
                0.07,
                leaf,
            );
            m.vent(V(1.35, 1.35, 1.55), 1.2);
            cap(m, 0.42, 2.62, 0.26, 0.40, leaf);
            cap(m, 2.45, 0.5, 0.32, 0.75, leaf);
            // The birthing pool.
            ring(m, V(2.2, 2.25, 0.08), (X, Y), 0.45, 0.08, k.wall);
            m.ball(V(2.2, 2.25, 0.05), V(0.42, 0.42, 0.06), k.light);
            mouth(m, 1.85, 1.90, 0.62, 0.6, -0.785);
        }
        Role::Power => {
            roots(m);
            // A great heart hung from one bent spine over a pool of sap.
            m.ball(V(1.10, 1.10, 0.0), V(0.70, 0.70, 0.22), k.wall);
            m.ball(V(1.16, 1.16, 0.18), V(0.46, 0.46, 0.07), k.light);
            limb(
                m,
                &[
                    V(0.30, 0.42, 0.0),
                    V(0.22, 0.30, 0.70),
                    V(0.40, 0.45, 1.30),
                    V(0.82, 0.86, 1.62),
                    V(1.14, 1.18, 1.46),
                ],
                0.17,
                0.07,
                bone,
            );
            for i in 0..5 {
                let t = i as f32 / 4.0;
                let p = V(0.22 + 0.30 * t * t, 0.32 + 0.30 * t * t, 0.45 + 0.95 * t);
                m.cone(p, p + V(-0.20, -0.14, 0.20), 0.07, 0.008, bone);
            }
            let beat = 1.0 + 0.7 * sway;
            m.ball(V(1.10, 1.10, 0.92), V(0.36 * beat, 0.36 * beat, 0.42), skin);
            // Bone straps hold it where the vessels enter.
            for a in [0.3, 1.35, 2.4] {
                let d = V(1.0, 0.0, 0.0).yaw(a);
                ring(m, V(1.10, 1.10, 0.92), (d, Z), 0.375 * beat, 0.028, bone);
            }
            m.ball(V(1.28, 1.16, 0.76), V(0.17, 0.17, 0.19), k.light);
            for (x, y) in [(1.72, 0.70), (0.72, 1.74), (1.62, 1.62)] {
                limb(
                    m,
                    &[
                        V(1.10, 1.10, 0.78),
                        V((1.1 + x) / 2.0, (1.1 + y) / 2.0, 0.82),
                        V(x, y, 0.0),
                    ],
                    0.075,
                    0.05,
                    k.wall,
                );
                m.ball(V(x, y, 0.06), V(0.15, 0.15, 0.12), leaf);
            }
            m.vent(V(1.16, 1.16, 0.35), 1.0);
        }
        Role::Refinery => {
            roots(m);
            // Digesting stomachs joined by gullets.
            m.ball(V(0.85, 0.80, 0.30), V(0.70, 0.62, 0.72), k.wall);
            m.ball(V(0.70, 2.0, 0.20), V(0.50, 0.55, 0.50), k.wall);
            m.ball(V(0.80, 2.18, 0.42), V(0.24, 0.24, 0.26), k.light);
            limb(
                m,
                &[V(0.85, 0.9, 0.95), V(0.45, 1.45, 1.05), V(0.65, 2.0, 0.65)],
                0.14,
                0.12,
                skin,
            );
            limb(
                m,
                &[V(1.3, 0.8, 0.7), V(1.85, 0.75, 1.0), V(2.25, 1.35, 0.95)],
                0.20,
                0.13,
                k.wall,
            );
            m.cone(V(2.25, 1.35, 0.95), V(2.32, 1.5, 0.62), 0.13, 0.26, skin);
            m.ball(V(2.3, 1.5, 0.0), V(0.62, 0.52, 0.11), bone);
            m.ball(V(2.3, 1.5, 0.05), V(0.50, 0.40, 0.09), k.dark);
            // Ribs grown round the great stomach.
            for i in 0..5 {
                let y = -0.76 + i as f32 * 0.36;
                let k = (1.0f32 - y * y).sqrt() * 1.03;
                let rib: Vec<V> = (0..8)
                    .map(|j| {
                        let a = 0.25 + j as f32 * 0.31;
                        V(
                            0.85 + 0.70 * k * a.cos(),
                            0.80 + 0.62 * y,
                            0.30 + 0.72 * k * a.sin(),
                        )
                    })
                    .collect();
                limb(m, &rib, 0.022, 0.060, bone);
            }
            crystals(m, V(1.55, 2.15, 0.05), 0.5, ORE, 12);
            m.vent(V(0.80, 2.18, 0.65), 0.9);
            cap(m, 2.3, 2.45, 0.24, 0.5, leaf);
        }
        Role::Barracks => {
            roots(m);
            // Egg clutch around a hatchery mouth.
            pod(m, 0.72, 0.72, 0.52, 0.85);
            mouth(m, 1.05, 1.05, 0.46, 0.44, -0.785);
            for (i, (x, y, s)) in [
                (1.45, 0.62, 0.22),
                (1.68, 0.98, 0.17),
                (0.60, 1.48, 0.22),
                (0.98, 1.68, 0.17),
                (1.62, 1.55, 0.19),
            ]
            .into_iter()
            .enumerate()
            {
                m.ball(
                    V(x, y, s * 0.7),
                    V(s, s, s * 1.35),
                    if i % 2 == 0 { skin } else { bone },
                );
                m.ball(
                    V(x + s * 0.4, y + s * 0.4, s * 1.1),
                    V(s * 0.45, s * 0.45, s * 0.6),
                    k.light,
                );
            }
            limb(
                m,
                &[
                    V(0.72, 0.72, 0.8),
                    V(0.6, 0.6, 1.25),
                    V(0.85 + sway, 0.8, 1.5),
                ],
                0.07,
                0.02,
                leaf,
            );
        }
        Role::Factory => {
            roots(m);
            // A great beast's shell with ribs and a birth canal.
            m.ball(V(1.40, 1.5, 0.15), V(0.98, 0.98, 1.10), k.wall);
            m.ball(V(0.62, 1.42, 0.10), V(0.66, 0.74, 0.86), k.wall);
            // A curled tail behind.
            limb(
                m,
                &[
                    V(0.25, 1.35, 0.35),
                    V(0.05, 0.95, 0.30),
                    V(0.30, 0.55, 0.22),
                    V(0.72, 0.48, 0.12),
                ],
                0.26,
                0.07,
                k.wall,
            );
            m.vent(V(2.55, 1.5, 0.1), 0.9);
            for i in 0..4 {
                let x = 0.45 + i as f32 * 0.48;
                let r = 1.02 - 0.16 * (i as f32 - 1.3).abs();
                limb(
                    m,
                    &[
                        V(x, 1.5 - r, 0.0),
                        V(x, 1.5 - r * 0.86, 0.75),
                        V(x, 1.5, 1.32 - 0.1 * (i as f32 - 1.3).abs()),
                        V(x, 1.5 + r * 0.86, 0.75),
                        V(x, 1.5 + r, 0.0),
                    ],
                    0.07,
                    0.07,
                    bone,
                );
            }
            for i in 0..4 {
                let x = 0.68 + i as f32 * 0.46;
                m.cone(V(x, 1.5, 1.15), V(x - 0.12, 1.5, 1.62), 0.12, 0.01, skin);
            }
            ring(
                m,
                V(2.32, 1.5, 0.35),
                (Y, V(0.0, 0.0, 0.92)),
                0.56,
                0.09,
                skin,
            );
            m.ball(V(2.28, 1.5, 0.32), V(0.14, 0.50, 0.46), k.dark);
            m.ball(V(2.6, 1.5, 0.0), V(0.30, 0.42, 0.06), k.light);
            cap(m, 0.45, 0.35, 0.28, 0.8, leaf);
        }
        Role::Radar => {
            roots(m);
            // A listening flower on a bent stalk.
            pod(m, 0.62, 1.32, 0.42, 0.62);
            limb(
                m,
                &[V(1.25, 0.65, 0.0), V(1.05, 0.55, 0.65), V(1.22, 0.75, 1.2)],
                0.17,
                0.09,
                leaf,
            );
            let d = V(0.62, 0.42, 0.55).yaw(turn).unit();
            let c = V(1.22, 0.75, 1.25);
            let side = d.cross(Z).unit();
            let up = side.cross(d).unit();
            for i in 0..8 {
                let a = i as f32 * 0.7854;
                let o = side.times(a.cos()) + up.times(a.sin());
                limb(
                    m,
                    &[
                        c,
                        c + d.times(0.18) + o.times(0.34),
                        c + d.times(0.36) + o.times(0.62),
                    ],
                    0.09,
                    0.05,
                    skin,
                );
            }
            m.cone(c, c + d.times(0.26), 0.10, 0.40, k.wall);
            m.ball(c + d.times(0.40), V(0.11, 0.11, 0.11), k.light);
            limb(m, &[c, c + d.times(0.42)], 0.05, 0.04, bone);
        }
        Role::Lab => {
            roots(m);
            // A brain in a rib cage.
            m.ball(
                V(1.0, 1.0, 0.78),
                V(0.55, 0.55, 0.48),
                mat(0.78, 0.45, 0.62).with(Pattern::Ribs(0.10)),
            );
            for i in 0..8 {
                let a = i as f32 * 0.7854 + 0.2;
                let c = V(1.0, 1.0, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.55, 0.0, 0.0).yaw(a),
                        c + V(0.76, 0.0, 0.6).yaw(a),
                        c + V(0.45, 0.0, 1.25).yaw(a),
                        c + V(0.0, 0.0, 1.55),
                    ],
                    0.055,
                    0.04,
                    bone,
                );
            }
            m.ball(V(1.0, 1.0, 1.60), V(0.16, 0.16, 0.20), skin);
            for (x, y) in [(0.35, 1.55), (1.6, 0.42)] {
                m.ball(V(x, y, 0.22), V(0.24, 0.24, 0.34), k.wall);
                m.ball(V(x, y, 0.5), V(0.13, 0.13, 0.14), k.light);
            }
            m.ball(V(1.0, 1.0, 0.1), V(0.62, 0.62, 0.12), skin);
        }
        Role::Pad => {
            roots(m);
            // A lily pad with curled rim leaves.
            m.ball(V(1.0, 1.0, 0.12), V(0.86, 0.86, 0.06), leaf);
            // Smaller leaves crowd one side, and hooks rise from the rim.
            m.ball(V(1.68, 0.42, 0.08), V(0.34, 0.34, 0.05), leaf);
            m.ball(V(0.36, 1.66, 0.07), V(0.28, 0.28, 0.05), k.wall);
            m.ball(V(0.36, 1.66, 0.11), V(0.10, 0.10, 0.04), k.light);
            for i in 0..5 {
                let a = 2.6 + i as f32 * 0.42;
                let p = V(1.0, 1.0, 0.10) + V(0.86, 0.0, 0.0).yaw(a);
                limb(
                    m,
                    &[
                        p,
                        p + V(0.12, 0.0, 0.20).yaw(a),
                        p + V(0.02, 0.0, 0.42).yaw(a),
                    ],
                    0.06,
                    0.012,
                    bone,
                );
            }
            ring(m, V(1.0, 1.0, 0.17), (X, Y), 0.80, 0.05, skin);
            for i in 0..8 {
                let a = i as f32 * 0.7854;
                m.rod(
                    V(1.0, 1.0, 0.175),
                    V(1.0, 1.0, 0.14) + V(0.78, 0.0, 0.0).yaw(a),
                    0.018,
                    mat(0.45, 0.68, 0.32),
                );
            }
            m.ball(V(1.0, 1.0, 0.16), V(0.13, 0.13, 0.05), k.light);
            limb(
                m,
                &[V(0.28, 0.35, 0.0), V(0.12, 0.22, 0.6), V(0.35, 0.40, 1.05)],
                0.10,
                0.05,
                bone,
            );
            m.ball(V(0.38, 0.44, 1.05), V(0.17, 0.17, 0.14), k.wall);
            m.ball(V(0.45, 0.52, 1.02), V(0.09, 0.09, 0.09), k.light);
        }
        Role::Dock => {
            // Reef arms around the spawning water.
            for i in 0..12 {
                let a = 1.75 + i as f32 * 0.39;
                let r = 1.15 + 0.10 * (i as f32 * 2.1).sin();
                let p = V(1.5 + r * a.cos(), 1.5 + r * a.sin(), 0.02);
                m.ball(
                    p,
                    V(0.34, 0.34, 0.20),
                    if i % 3 == 0 { leaf } else { k.wall },
                );
            }
            pod(m, 0.75, 0.75, 0.55, 0.95);
            for (x, y, a) in [(2.5, 0.8, 2.6f32), (0.8, 2.5, -1.0)] {
                let c = V(x, y, 0.0);
                limb(
                    m,
                    &[
                        c,
                        c + V(0.15, 0.0, 0.7).yaw(a),
                        c + V(0.55, 0.0, 1.05 + sway).yaw(a),
                        c + V(0.75, 0.0, 0.75).yaw(a),
                    ],
                    0.14,
                    0.03,
                    skin,
                );
            }
            for i in 0..4 {
                let n = |j| crate::solid::noise(i, j, 77);
                m.ball(
                    V(1.3 + n(1) * 0.9, 1.3 + n(2) * 0.9, 0.0),
                    V(0.09, 0.09, 0.05),
                    k.light,
                );
            }
            cap(m, 1.75, 0.35, 0.26, 0.65, leaf);
        }
        Role::Depot => {
            roots(m);
            // A healing maw: a basin of sap before one huge bowed trunk, whose
            // feelers comb whatever lies in it.
            m.ball(V(1.62, 1.62, 0.0), V(1.02, 1.02, 0.13), k.wall);
            m.ball(V(1.62, 1.62, 0.08), V(0.80, 0.80, 0.08), leaf);
            m.ball(V(1.62, 1.62, 0.12), V(0.42, 0.42, 0.06), k.light);
            pod(m, 0.62, 0.72, 0.50, 0.80);
            limb(
                m,
                &[
                    V(0.55, 0.55, 0.40),
                    V(0.50, 0.50, 1.15),
                    V(0.95, 0.95, 1.62),
                    V(1.45, 1.45, 1.55),
                ],
                0.24,
                0.13,
                k.wall,
            );
            for i in 0..5 {
                let p = V(
                    0.40 + 0.13 * i as f32,
                    0.40 + 0.13 * i as f32,
                    0.95 + 0.17 * i as f32,
                );
                m.cone(p, p + V(-0.14, -0.14, 0.26), 0.07, 0.008, bone);
            }
            for i in 0..5 {
                let a = i as f32 * 1.2566 + 0.3;
                let s = 0.22 * (turn + i as f32).sin();
                let c = V(1.45, 1.45, 1.50);
                let e = c + V(0.40, 0.0, -0.66).yaw(a + s);
                limb(
                    m,
                    &[c, c + V(0.36, 0.0, -0.12).yaw(a), e],
                    0.07,
                    0.03,
                    if i % 2 == 0 { skin } else { bone },
                );
                m.ball(e, V(0.06, 0.06, 0.06), k.light);
            }
            for i in 0..6 {
                let a = -1.0 + i as f32 * 0.55;
                let p = V(1.62, 1.62, 0.04) + V(1.0, 0.0, 0.0).yaw(a);
                m.cone(p, p + V(-0.10, 0.0, 0.32).yaw(a), 0.08, 0.01, bone);
            }
        }
        Role::Gun | Role::Flak => {
            m.ball(V(0.5, 0.5, 0.0), V(0.47, 0.47, 0.12), k.floor);
            if role == Role::Gun {
                // A coiled neck in a collar of thorns.
                for (i, r) in [0.34, 0.29, 0.23].into_iter().enumerate() {
                    ring(
                        m,
                        V(0.5, 0.5, 0.09 + 0.12 * i as f32),
                        (X, Y),
                        r,
                        0.075,
                        k.wall,
                    );
                }
                m.ball(V(0.5, 0.5, 0.20), V(0.27, 0.27, 0.20), k.wall);
                ring(m, V(0.5, 0.5, 0.36), (X, Y), 0.20, 0.045, skin);
                for i in 0..6 {
                    let a = i as f32 * 1.0472 + 0.4;
                    let p = V(0.5, 0.5, 0.0) + V(0.36, 0.0, 0.10).yaw(a);
                    m.cone(p, p + V(0.12, 0.0, 0.26).yaw(a), 0.055, 0.008, bone);
                }
            } else {
                // A stump on spread roots, ringed by broad leaves.
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.40), 0.20, 0.15, bone);
                for i in 0..4 {
                    let a = i as f32 * 1.5708 + 0.785;
                    let c = V(0.5, 0.5, 0.0);
                    limb(
                        m,
                        &[
                            c + V(0.12, 0.0, 0.30).yaw(a),
                            c + V(0.34, 0.0, 0.20).yaw(a),
                            c + V(0.48, 0.0, 0.0).yaw(a),
                        ],
                        0.075,
                        0.03,
                        bone,
                    );
                    let q = c + V(0.27, 0.0, 0.33).yaw(a + 0.785);
                    m.ball(
                        q,
                        V(0.15, 0.15, 0.035),
                        if i % 2 == 0 { skin } else { leaf },
                    );
                }
                m.ball(V(0.80, 0.80, 0.12), V(0.07, 0.07, 0.08), k.light);
            }
        }
        Role::Heavy => {
            m.ball(V(0.5, 0.5, 0.0), V(0.44, 0.44, 0.18), k.wall);
            limb(
                m,
                &[
                    V(0.45, 0.45, 0.0),
                    V(0.28, 0.35, 0.55),
                    V(0.40, 0.45, 1.05),
                    V(0.62, 0.65, 1.25),
                ],
                0.18,
                0.09,
                leaf,
            );
            m.ball(V(0.66, 0.70, 1.22), V(0.25, 0.25, 0.22), skin);
            m.ball(V(0.80, 0.86, 1.18), V(0.13, 0.13, 0.13), k.light);
            for i in 0..3 {
                let a = i as f32 * 0.7 + 0.1;
                m.cone(
                    V(0.66, 0.70, 1.2) + V(0.18, 0.0, 0.12).yaw(a),
                    V(0.66, 0.70, 1.2) + V(0.46, 0.0, 0.10).yaw(a),
                    0.05,
                    0.01,
                    bone,
                );
            }
        }
        Role::Strike => {
            roots(m);
            m.ball(V(1.0, 1.0, 0.0), V(0.70, 0.70, 0.35), k.wall);
            limb(
                m,
                &[V(1.0, 1.0, 0.2), V(0.9, 0.95, 0.65), V(1.0, 1.0, 1.05)],
                0.22,
                0.14,
                leaf,
            );
            for (n, r, z, s) in [(8, 0.62, 1.10, 0.25), (6, 0.36, 1.25, 0.20)] {
                for i in 0..n {
                    let a = i as f32 * std::f32::consts::TAU / n as f32 + z;
                    // Barbed petals, dark between.
                    let c = V(1.0, 1.0, z);
                    let e = c + V(r + s + sway, 0.0, 0.10).yaw(a);
                    limb(
                        m,
                        &[c, c + V(r * 0.75, 0.0, 0.12).yaw(a), e],
                        s * 0.72,
                        s * 0.30,
                        if n == 8 && i % 2 == 1 { k.wall } else { skin },
                    );
                    m.cone(e, e + V(0.14, 0.0, -0.10).yaw(a), s * 0.28, 0.008, bone);
                }
            }
            m.ball(V(1.0, 1.0, 1.36), V(0.25, 0.25, 0.22), k.light);
            m.vent(V(1.0, 1.0, 1.5), 1.2);
        }
        Role::Support => {
            roots(m);
            // A great eye held up by thorns.
            for i in 0..5 {
                let a = i as f32 * 1.2566;
                let c = V(1.0, 1.0, 0.0);
                limb(
                    m,
                    &[
                        c + V(0.75, 0.0, 0.0).yaw(a),
                        c + V(0.70, 0.0, 0.7).yaw(a),
                        c + V(0.38, 0.0, 1.0).yaw(a),
                    ],
                    0.11,
                    0.05,
                    bone,
                );
            }
            m.ball(V(1.0, 1.0, 1.25), V(0.55, 0.55, 0.52), k.wall);
            m.ball(V(1.0, 1.0, 1.25), V(0.57, 0.57, 0.10), skin);
            let d = V(0.55, 0.62, 0.42).yaw(0.4 * turn.sin()).unit();
            m.ball(V(1.0, 1.0, 1.25) + d.times(0.30), V(0.32, 0.32, 0.32), bone);
            m.ball(
                V(1.0, 1.0, 1.25) + d.times(0.45),
                V(0.22, 0.22, 0.22),
                k.light,
            );
            m.ball(
                V(1.0, 1.0, 1.25) + d.times(0.60),
                V(0.10, 0.10, 0.12),
                k.dark,
            );
        }
        Role::Mint => {
            roots(m);
            // Crystals farmed by caps.
            crystals(m, V(1.05, 1.05, 0.1), 0.75, ORE, 21);
            crystals(m, V(0.6, 1.5, 0.05), 0.4, ORE, 4);
            ring(m, V(1.05, 1.05, 0.08), (X, Y), 0.52, 0.09, k.wall);
            cap(m, 0.5, 0.6, 0.42, 0.9, skin);
            cap(m, 1.55, 0.45, 0.30, 0.65, leaf);
            cap(m, 1.6, 1.55, 0.24, 0.42, leaf);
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
}

impl Civil {
    /// All of them.
    pub const ALL: [Civil; 16] = [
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
    ];
    /// Its foundation.
    pub fn size(self) -> (i32, i32) {
        match self {
            Civil::Lamp | Civil::Cistern | Civil::Cottage => (1, 1),
            _ => (2, 2),
        }
    }

    /// Its model; `t` is the phase of its moving parts.
    pub fn model(self, t: f32) -> Model {
        let mut m = Model::new();
        let turn = t * std::f32::consts::TAU;
        let paving = mat(0.55, 0.53, 0.49).with(Pattern::Panels(0.25));
        let steel = mat(0.45, 0.47, 0.50);
        match self {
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
                    V(0.14, 0.18, 0.0),
                    V(0.7, 0.6, 0.38),
                    mat(0.82, 0.74, 0.58).with(Pattern::Windows(0.24)),
                );
                m.wedge(
                    V(0.08, 0.12, 0.38),
                    V(0.82, 0.72, 0.32),
                    0.03,
                    0.33,
                    mat(0.62, 0.24, 0.15).with(Pattern::Ribs(0.07)),
                );
                m.slab(
                    V(0.65, 0.3, 0.4),
                    V(0.1, 0.1, 0.4),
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
                let wall = mat(0.62, 0.36, 0.30).with(Pattern::Bricks(0.07));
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
                    V(1.43, 0.93, 0.62),
                    V(0.05, 0.14, 1.12),
                    glow(1.0, 0.10, 0.08),
                );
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
                        mat(0.26, 0.44, 0.38).with(Pattern::Ribs(0.10)),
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
                    V(0.15, 0.2, 0.0),
                    V(1.2, 0.85, 0.5),
                    mat(0.55, 0.20, 0.14).with(Pattern::Ribs(0.1)),
                );
                m.wedge(
                    V(0.1, 0.15, 0.5),
                    V(1.3, 0.95, 0.42),
                    0.03,
                    0.42,
                    mat(0.45, 0.42, 0.40).with(Pattern::Ribs(0.09)),
                );
                m.slab(
                    V(0.55, 1.05, 0.0),
                    V(0.4, 0.03, 0.36),
                    mat(0.88, 0.84, 0.74),
                );
                m.rod(
                    V(1.6, 0.5, 0.0),
                    V(1.6, 0.5, 1.0),
                    0.23,
                    mat(0.68, 0.70, 0.70),
                );
                m.ball(V(1.6, 0.5, 1.0), V(0.23, 0.23, 0.18), mat(0.60, 0.26, 0.18));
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
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.85), 0.025, steel);
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.08), 0.07, steel);
                m.ball(V(0.5, 0.5, 0.9), V(0.08, 0.08, 0.08), glow(1.0, 0.97, 0.55));
            }
        }
        m
    }
}
