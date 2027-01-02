//! Meridian Compact buildings and their multi-step construction.

use super::{GLASS, HAZARD, HOUSE, Look, ORE, Role, Style, X, Y, Z, crystals, limb, ring, stores};
use crate::buildup::{Build, Motion};
use crate::solid::{Mat, Pattern, V, glow, mat, soft};

fn plate(b: &mut Build<'_>, k: Look, white: Mat, x: f32, y: f32, r: f32) {
    b.step(0.00, 0.48, Motion::Expand, |m| {
        m.cone(V(x, y, 0.0), V(x, y, 0.07), r, r - 0.05, k.floor);
        m.rod(V(x, y, 0.045), V(x, y, 0.075), r - 0.10, HOUSE);
        m.rod(V(x, y, 0.05), V(x, y, 0.085), r - 0.15, k.floor);
        m.rod(V(x, y, 0.05), V(x, y, 0.088), r - 0.30, k.trim);
        m.rod(V(x, y, 0.05), V(x, y, 0.092), r - 0.33, k.floor);
    });
    // Warning stripes where craft pass.
    let stripes = [0.05f32, 1.35];
    b.seq(0.42, 0.75, stripes.len(), Motion::Pop, |m, i| {
        let a = stripes[i];
        let c = V(x, y, 0.0) + V(r - 0.20, 0.0, 0.0).yaw(a);
        let side = V(0.0, 1.0, 0.0).yaw(a);
        m.block(
            (c, c + V(0.0, 0.0, 0.096)),
            (V(1.0, 0.0, 0.0).yaw(a), side),
            (0.055, 0.20),
            (0.055, 0.20),
            HAZARD,
        );
    });
    // Lamps let into the rim, and service hatches between them.
    let n = (r * 8.0) as usize;
    b.seq(0.55, 1.00, n, Motion::Pop, |m, i| {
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
    });
}

// A white drum under a dark glass dome: buttresses, a window band, a seam
// of light, a belt in the owner's colour, ribs over the glass.
fn drum(b: &mut Build<'_>, k: Look, white: Mat, x: f32, y: f32, r: f32, h: f32) {
    b.step(0.00, 0.28, Motion::Expand, |m| {
        m.cone(V(x, y, 0.0), V(x, y, h * 0.16), r + 0.07, r + 0.01, k.trim);
    });
    b.step(0.15, 0.52, Motion::Rise, |m| {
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
    });
    b.step(0.56, 0.76, Motion::Expand, |m| {
        m.rod(V(x, y, h), V(x, y, h + 0.05), r + 0.04, white);
    });
    let n = (r * 9.0) as usize + 3;
    b.seq(0.38, 0.68, n, Motion::Rise, |m, i| {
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
    });
    let top = V(x, y, h + 0.04);
    // The lesser domes are painted all over.
    let skin = if r < 0.45 { HOUSE } else { k.roof };
    b.step(0.60, 0.82, Motion::Drop(0.18), |m| {
        m.ball(top, V(r * 0.93, r * 0.93, r * 0.66), skin);
    });
    b.seq(0.72, 0.92, 3, Motion::Trace, |m, i| {
        let u = V(1.0, 0.0, 0.0).yaw(i as f32 * 1.0472 + 0.35);
        let arc: Vec<V> = (0..9)
            .map(|j| {
                let ang = j as f32 * std::f32::consts::PI / 8.0;
                top + u.times(r * 0.94 * ang.cos()) + V(0.0, 0.0, r * 0.67 * ang.sin())
            })
            .collect();
        limb(m, &arc, 0.018, 0.018, white);
    });
    b.step(0.84, 1.00, Motion::Pop, |m| {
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
    });
}

fn needle(b: &mut Build<'_>, k: Look, x: f32, y: f32, z: f32, h: f32) {
    // A mast in red and white with whips and a cross arm.
    b.seq(0.00, 0.68, 5, Motion::Rise, |m, i| {
        let t = |s: usize| V(x, y, z + h * s as f32 / 5.0);
        let tone = if i % 2 == 0 {
            soft(0.62, 0.10, 0.08)
        } else {
            soft(0.82, 0.82, 0.78)
        };
        m.rod(t(i), t(i + 1), 0.040 - 0.005 * i as f32, tone);
    });
    let arms = [(0.55f32, 0.16f32), (0.78, 0.10)];
    b.seq(0.58, 0.88, arms.len(), Motion::Expand, |m, i| {
        let (up, l) = arms[i];
        let c = V(x, y, z + h * up);
        let d = V(0.7071, -0.7071, 0.0).times(l);
        m.rod(c - d, c + d, 0.016, k.trim);
    });
    b.step(0.80, 1.00, Motion::Pop, |m| {
        m.ball(V(x, y, z + h), V(0.045, 0.045, 0.045), k.light);
    });
}

pub(super) fn build(b: &mut Build<'_>, role: Role, turn: f32) {
    let k = Style::Meridian.look();
    let white = mat(0.62, 0.65, 0.67).with(Pattern::Hull(0.24)).metal(0.6);

    match role {
        Role::Yard => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.5, 1.5, 1.45));
            b.sub(0.14, 0.62, |b| drum(b, k, white, 1.25, 1.15, 0.86, 0.80));
            b.sub(0.66, 0.90, |b| needle(b, k, 1.25, 1.15, 1.35, 0.7));
            b.sub(0.36, 0.72, |b| drum(b, k, white, 0.62, 2.1, 0.36, 0.55));
            b.sub(0.44, 0.78, |b| drum(b, k, white, 2.25, 0.72, 0.36, 0.55));
            // A printing gantry: a half ring gliding over the south pad.
            b.step(0.50, 0.64, Motion::Expand, |m| {
                m.rod(V(2.05, 2.05, 0.08), V(2.05, 2.05, 0.11), 0.52, k.trim);
            });
            let s = 0.22 * turn.sin();
            b.step(0.58, 0.82, Motion::Trace, |m| {
                ring(
                    m,
                    V(2.05 + s, 2.05 - s, 0.15),
                    (V(0.7071, 0.7071, 0.0), Z),
                    0.56,
                    0.05,
                    white,
                );
            });
            b.step(0.76, 0.90, Motion::Drop(0.15), |m| {
                m.ball(V(2.05 + s, 2.05 - s, 0.68), V(0.09, 0.09, 0.09), k.light);
            });
            b.step(0.78, 0.92, Motion::Pop, |m| {
                m.taper(V(1.88, 1.88, 0.10), V(0.34, 0.34, 0.2), [0.05; 4], HOUSE);
            });
        }
        Role::Power => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.95));
            b.step(0.14, 0.40, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 0.32), 0.66, 0.45, k.wall);
                m.rod(V(1.0, 1.0, 0.12), V(1.0, 1.0, 0.16), 0.63, k.trim);
            });
            // Conduits to four transformer posts.
            b.seq(0.28, 0.56, 4, Motion::Rise, |m, i| {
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
            });
            b.step(0.44, 0.58, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 0.30), V(1.0, 1.0, 0.36), 0.49, white);
            });
            b.step(0.54, 0.74, Motion::Drop(0.15), |m| {
                m.ball(
                    V(1.0, 1.0, 0.95),
                    V(0.40, 0.40, 0.40),
                    GLASS.with(Pattern::Panels(0.14)),
                );
            });
            b.step(0.62, 0.78, Motion::Pop, |m| {
                m.ball(V(1.16, 1.16, 1.06), V(0.20, 0.20, 0.20), k.light);
            });
            let a = 0.35 * turn.sin();
            b.step(0.66, 0.86, Motion::Trace, |m| {
                ring(
                    m,
                    V(1.0, 1.0, 0.95),
                    (X, V(0.0, a.cos(), a.sin())),
                    0.68,
                    0.055,
                    white,
                );
            });
            b.step(0.74, 0.92, Motion::Trace, |m| {
                ring(
                    m,
                    V(1.0, 1.0, 0.95),
                    (V(0.7071, -0.7071, 0.0), Z),
                    0.58,
                    0.045,
                    HOUSE,
                );
            });
        }
        Role::Refinery => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.45, 1.45, 1.42));
            // A flat tank in a ring of standpipes.
            let up = |z: f32| V(0.85, 0.85, z);
            b.step(0.14, 0.44, Motion::Rise, |m| {
                m.cone(up(0.05), up(0.16), 0.70, 0.63, k.trim);
                m.rod(up(0.05), up(1.02), 0.60, k.wall);
                m.rod(up(0.44), up(0.48), 0.615, k.trim);
                m.rod(up(0.62), up(0.82), 0.612, HOUSE);
            });
            b.step(0.38, 0.56, Motion::Drop(0.16), |m| {
                m.cone(up(1.02), up(1.12), 0.64, 0.56, white);
                m.rod(up(1.12), up(1.14), 0.50, k.roof);
                m.cone(up(1.14), up(1.34), 0.20, 0.13, k.trim);
                m.rod(up(1.34), up(1.36), 0.09, k.light);
            });
            b.seq(0.44, 0.70, 8, Motion::Trace, |m, i| {
                let q = |r: f32, z: f32| up(z) + V(r, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.2);
                limb(
                    m,
                    &[q(0.68, 0.05), q(0.68, 1.12), q(0.60, 1.24), q(0.16, 1.24)],
                    0.036,
                    0.030,
                    if i % 2 == 0 { white } else { k.trim },
                );
            });
            b.step(0.56, 0.70, Motion::Snap, |m| {
                m.vent(V(0.85, 0.85, 1.36), 0.8);
            });
            for (idx, (x, y)) in [(0.62f32, 2.05f32), (1.35, 2.15)].into_iter().enumerate() {
                let t0 = 0.36 + 0.08 * idx as f32;
                b.sub(t0, t0 + 0.30, |b| {
                    // A cradle of four legs under each globe.
                    b.seq(0.00, 0.48, 4, Motion::Rise, |m, i| {
                        let q = V(0.30, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.4);
                        m.rod(
                            V(x, y, 0.05) + q,
                            V(x, y, 0.42) + q.times(1.1),
                            0.03,
                            k.trim,
                        );
                    });
                    b.step(0.68, 1.00, Motion::Pop, |m| {
                        m.rod(V(x, y, 0.84), V(x, y, 0.92), 0.10, k.trim);
                    });
                    b.step(0.05, 0.42, Motion::Rise, |m| {
                        m.rod(V(x, y, 0.05), V(x, y, 0.20), 0.18, k.trim);
                    });
                    b.step(0.42, 0.82, Motion::Drop(0.18), |m| {
                        m.ball(
                            V(x, y, 0.52),
                            V(0.36, 0.36, 0.36),
                            white.with(Pattern::Hull(0.20)),
                        );
                        m.rod(V(x, y, 0.49), V(x, y, 0.55), 0.375, HOUSE);
                    });
                });
            }
            b.step(0.64, 0.80, Motion::Trace, |m| {
                limb(
                    m,
                    &[V(0.62, 2.05, 0.85), V(0.9, 1.6, 1.0), V(1.35, 2.15, 0.85)],
                    0.045,
                    0.045,
                    k.trim,
                );
            });
            // The ore pad with a lifting beam.
            b.step(0.24, 0.44, Motion::Expand, |m| {
                m.rod(V(2.25, 1.5, 0.05), V(2.25, 1.5, 0.12), 0.56, k.trim);
                m.rod(V(2.25, 1.5, 0.10), V(2.25, 1.5, 0.125), 0.46, HAZARD);
                m.rod(V(2.25, 1.5, 0.11), V(2.25, 1.5, 0.13), 0.38, k.floor);
            });
            b.step(0.58, 0.82, Motion::Trace, |m| {
                limb(
                    m,
                    &[V(1.55, 1.0, 0.0), V(1.75, 1.15, 1.0), V(2.2, 1.45, 1.1)],
                    0.10,
                    0.05,
                    white,
                );
            });
            b.step(0.76, 0.92, Motion::Trace, |m| {
                crystals(m, V(2.2, 0.62, 0.05), 0.4, ORE, 5);
            });
        }
        Role::Barracks => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.95));
            // A crescent of barrack rooms about a drill circle, between two
            // round gate towers.
            let on = |a: f32, r: f32, z: f32| V(1.12 - r * a.cos(), 1.12 - r * a.sin(), z);
            let arc = |r: f32, z: f32| -> Vec<V> {
                (0..=14)
                    .map(|i| on(-0.98 + 0.254 * i as f32, r, z))
                    .collect()
            };
            b.step(0.16, 0.38, Motion::Trace, |m| {
                limb(m, &arc(0.66, 0.16), 0.215, 0.215, k.trim);
            });
            b.step(0.28, 0.48, Motion::Trace, |m| {
                limb(m, &arc(0.66, 0.36), 0.205, 0.205, k.roof);
            });
            b.step(0.38, 0.54, Motion::Trace, |m| {
                limb(m, &arc(0.66, 0.545), 0.060, 0.060, HOUSE);
            });
            b.seq(0.42, 0.72, 15, Motion::Trace, |m, i| {
                let a = -0.98 + 0.254 * i as f32;
                if i % 2 == 0 {
                    let rib: Vec<V> = (0..=6)
                        .map(|j| {
                            let ang = j as f32 * std::f32::consts::PI / 6.0;
                            on(a, 0.66 + 0.225 * ang.cos(), 0.34 + 0.225 * ang.sin())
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
            });
            for (idx, a) in [-0.98f32, -0.98 + 0.254 * 14.0].into_iter().enumerate() {
                let t0 = 0.36 + 0.08 * idx as f32;
                let p = on(a, 0.66, 0.0);
                let up = |z: f32| p + V(0.0, 0.0, z);
                b.sub(t0, t0 + 0.34, |b| {
                    b.step(0.00, 0.30, Motion::Expand, |m| {
                        m.cone(p, up(0.12), 0.32, 0.27, k.trim);
                    });
                    b.step(0.20, 0.64, Motion::Rise, |m| {
                        m.rod(p, up(0.78), 0.25, k.wall);
                        m.rod(up(0.30), up(0.36), 0.262, k.trim);
                        m.rod(up(0.48), up(0.62), 0.262, HOUSE);
                    });
                    b.step(0.58, 0.84, Motion::Drop(0.14), |m| {
                        m.rod(up(0.78), up(0.86), 0.29, white);
                        m.cone(up(0.86), up(0.93), 0.22, 0.16, k.trim);
                    });
                    b.step(0.78, 1.00, Motion::Pop, |m| {
                        m.ball(up(0.97), V(0.075, 0.075, 0.09), k.light);
                    });
                });
            }
            // The drill circle and its standard of light.
            b.step(0.22, 0.42, Motion::Expand, |m| {
                m.rod(V(1.16, 1.16, 0.08), V(1.16, 1.16, 0.10), 0.36, k.trim);
                m.rod(V(1.16, 1.16, 0.09), V(1.16, 1.16, 0.105), 0.29, HAZARD);
                m.rod(V(1.16, 1.16, 0.09), V(1.16, 1.16, 0.110), 0.23, k.floor);
            });
            b.step(0.72, 0.86, Motion::Rise, |m| {
                m.rod(V(1.16, 1.16, 0.10), V(1.16, 1.16, 0.16), 0.10, white);
                m.cone(V(1.16, 1.16, 0.2), V(1.16, 1.16, 0.56), 0.08, 0.03, k.light);
            });
            b.step(0.82, 0.92, Motion::Pop, |m| {
                m.ball(V(1.16, 1.16, 0.64), V(0.065, 0.065, 0.065), k.light);
            });
        }
        Role::Factory => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.45, 1.5, 1.44));
            // A long vault with ribs.
            b.step(0.36, 0.60, Motion::GrowX, |m| {
                m.vent(V(0.55, 1.5, 1.12), 0.7);
                m.rod(V(0.25, 1.5, 0.30), V(2.42, 1.5, 0.30), 0.80, k.roof);
            });
            b.step(0.18, 0.44, Motion::Rise, |m| {
                m.slab(V(0.25, 0.70, 0.0), V(2.17, 1.60, 0.34), k.wall);
            });
            let ribs = [0.25f32, 0.97, 1.70, 2.40];
            b.seq(0.46, 0.70, ribs.len(), Motion::Trace, |m, i| {
                let x = ribs[i];
                ring(
                    m,
                    V(x, 1.5, 0.30),
                    (Y, Z),
                    0.82,
                    0.055,
                    if x > 2.0 { HOUSE } else { white },
                );
            });
            // Roof units along the ridge and a pipe down each flank.
            let fans = [0.61f32, 1.34];
            b.seq(0.64, 0.84, fans.len(), Motion::Pop, |m, idx| {
                let x = fans[idx];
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
            });
            b.step(0.52, 0.68, Motion::GrowX, |m| {
                m.slab(V(0.30, 2.29, 0.12), V(2.05, 0.05, 0.05), k.trim);
            });
            b.seq(0.56, 0.72, 5, Motion::Pop, |m, i| {
                let x = 0.42 + i as f32 * 0.40;
                m.slab(V(x, 2.28, 0.18), V(0.22, 0.05, 0.12), GLASS);
            });
            // A square portal stands before it, its lintel in the owner's
            // paint and a strip of light under that.
            let pillars = [0.66f32, 2.10];
            b.seq(0.40, 0.62, pillars.len(), Motion::Rise, |m, i| {
                let y = pillars[i];
                m.taper(
                    V(2.18, y, 0.0),
                    V(0.36, 0.24, 1.02),
                    [0.10, 0.02, 0.02, 0.02],
                    white,
                );
            });
            b.step(0.58, 0.74, Motion::Drop(0.14), |m| {
                m.slab(V(2.22, 0.66, 0.80), V(0.32, 1.68, 0.24), HOUSE);
                m.slab(V(2.26, 0.88, 1.04), V(0.22, 1.24, 0.07), k.trim);
            });
            b.step(0.70, 0.86, Motion::Rise, |m| {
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
            });
            b.step(0.76, 0.92, Motion::Slide(V(0.0, 0.0, 0.28)), |m| {
                for i in 0..4 {
                    // The door, drawn half up.
                    m.slab(
                        V(2.445, 0.92, 0.50 + 0.063 * i as f32),
                        V(0.02, 1.16, 0.045),
                        k.trim,
                    );
                }
            });
            b.step(0.72, 0.88, Motion::GrowX, |m| {
                m.slab(V(2.45, 1.05, 0.07), V(0.45, 0.05, 0.02), k.light);
                m.slab(V(2.45, 1.90, 0.07), V(0.45, 0.05, 0.02), k.light);
            });
            b.sub(0.16, 0.52, |b| drum(b, k, white, 0.7, 0.42, 0.28, 0.9));
        }
        Role::Radar => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.95));
            b.step(0.18, 0.52, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 1.15), 0.42, 0.14, k.wall);
                m.rod(V(1.0, 1.0, 0.30), V(1.0, 1.0, 0.37), 0.37, HOUSE);
            });
            // A white bowl with a glowing focus.
            let d = V(0.65, 0.45, 0.5).yaw(turn).unit();
            let c = V(1.0, 1.0, 1.30);
            b.step(
                0.54,
                0.82,
                Motion::Swing {
                    pivot: c,
                    axis: d.cross(Z).unit(),
                    from_angle: -0.9,
                },
                |m| {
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
                },
            );
            b.step_at(0.78, 0.90, c, Motion::Pop, |m| {
                m.rod(c, c + d.times(0.72), 0.03, white);
            });
            b.step(0.82, 0.94, Motion::Pop, |m| {
                m.ball(c + d.times(0.72), V(0.08, 0.08, 0.08), k.light);
            });
            b.step(0.34, 0.52, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 0.62), V(1.0, 1.0, 0.645), 0.29, k.light);
                m.rod(V(1.0, 1.0, 0.88), V(1.0, 1.0, 0.96), 0.27, k.trim);
            });
            b.seq(0.34, 0.58, 4, Motion::Trace, |m, i| {
                let a = i as f32 * 1.5708 + 0.3;
                let base = V(1.0, 1.0, 0.0);
                limb(
                    m,
                    &[
                        base + V(0.62, 0.0, 0.0).yaw(a),
                        base + V(0.22, 0.0, 0.80).yaw(a),
                    ],
                    0.05,
                    0.03,
                    white,
                );
            });
            b.seq(0.80, 0.94, 3, Motion::Trace, |m, i| {
                // Stays from the rim to the focus.
                let side = d.cross(Z).unit();
                let up = side.cross(d).unit();
                let a = i as f32 * 2.0944 + 1.57;
                let rim = c + d.times(0.30) + side.times(0.64 * a.cos()) + up.times(0.64 * a.sin());
                m.rod(rim, c + d.times(0.72), 0.018, k.trim);
            });
            let domes = [(0.42f32, 1.35f32), (1.55, 0.6), (1.40, 1.55)];
            b.seq(0.16, 0.38, domes.len(), Motion::Pop, |m, i| {
                let (x, y) = domes[i];
                m.ball(V(x + 0.07, y + 0.07, 0.09), V(0.14, 0.14, 0.15), k.roof);
                m.ball(V(x, y, 0.05), V(0.2, 0.2, 0.22), k.wall);
            });
        }
        Role::Lab => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.95));
            // A drum of lit floors carries a great telescope in a fork.
            let up = |z: f32| V(1.0, 1.0, z);
            b.step(0.14, 0.42, Motion::Rise, |m| {
                m.cone(up(0.05), up(0.18), 0.74, 0.66, k.trim);
                m.rod(up(0.10), up(0.52), 0.62, k.wall);
                m.rod(
                    up(0.24),
                    up(0.40),
                    0.628,
                    GLASS.with(Pattern::Windows(0.14)),
                );
                m.rod(up(0.52), up(0.62), 0.68, HOUSE);
            });
            b.step(0.36, 0.50, Motion::Expand, |m| {
                m.cone(up(0.62), up(0.70), 0.62, 0.50, white);
                m.rod(up(0.70), up(0.78), 0.44, k.trim);
            });
            let side = V(0.45, 0.893, 0.0);
            let d = V(0.70, -0.353, 0.72).unit();
            let c = up(1.22);
            let forks = [-1.0f32, 1.0];
            b.seq(0.44, 0.68, forks.len(), Motion::Rise, |m, i| {
                let t = forks[i];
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
            });
            // It nods a little as it follows its star.
            let d = (d + V(0.05, -0.025, 0.0).times(turn.sin())).unit();
            let p = |t: f32| c + d.times(t);
            b.step(
                0.60,
                0.86,
                Motion::Swing {
                    pivot: c,
                    axis: side.unit(),
                    from_angle: 0.75,
                },
                |m| {
                    m.cone(p(-0.52), p(-0.40), 0.16, 0.27, k.trim);
                    m.rod(p(-0.42), p(0.10), 0.29, k.roof);
                    m.rod(p(-0.10), p(0.04), 0.31, HOUSE);
                    m.rod(p(0.10), p(0.62), 0.245, k.wall);
                    m.rod(p(0.30), p(0.35), 0.262, k.trim);
                    m.cone(p(0.58), p(0.74), 0.265, 0.315, white);
                    m.rod(p(0.735), p(0.75), 0.27, k.dark);
                    m.rod(p(0.74), p(0.758), 0.20, k.light);
                },
            );
            // The finder rides on its back.
            let up_back = d.cross(side).unit();
            let up_back = if up_back.2 < 0.0 {
                up_back.times(-1.0)
            } else {
                up_back
            };
            b.step(0.84, 0.94, Motion::Pop, |m| {
                m.rod(
                    p(-0.05) + up_back.times(0.36),
                    p(0.42) + up_back.times(0.33),
                    0.055,
                    k.trim,
                );
            });
        }
        Role::Pad => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.97));
            b.step(0.16, 0.40, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 0.08), V(1.0, 1.0, 0.16), 0.70, white);
                m.rod(V(1.0, 1.0, 0.15), V(1.0, 1.0, 0.165), 0.57, HAZARD);
                m.rod(V(1.0, 1.0, 0.15), V(1.0, 1.0, 0.17), 0.51, k.trim);
            });
            b.step(0.36, 0.52, Motion::Pop, |m| {
                m.slab(V(0.72, 0.95, 0.165), V(0.56, 0.1, 0.01), white);
                m.slab(V(0.72, 0.75, 0.165), V(0.1, 0.5, 0.01), white);
                m.slab(V(1.18, 0.75, 0.165), V(0.1, 0.5, 0.01), white);
            });
            b.seq(0.42, 0.66, 8, Motion::Pop, |m, i| {
                let a = i as f32 * 0.7854 + 0.39;
                let p = V(1.0, 1.0, 0.08) + V(0.78, 0.0, 0.0).yaw(a);
                m.taper(
                    p - V(0.05, 0.05, 0.0),
                    V(0.10, 0.10, 0.10),
                    [0.02; 4],
                    if i % 2 == 0 { HOUSE } else { white },
                );
            });
            // A fuel arm, its tank and a service locker.
            b.step(0.54, 0.72, Motion::Pop, |m| {
                m.ball(V(1.72, 0.30, 0.22), V(0.17, 0.17, 0.20), white);
                m.rod(V(1.72, 0.30, 0.18), V(1.72, 0.30, 0.24), 0.18, HOUSE);
            });
            b.step(0.64, 0.82, Motion::Trace, |m| {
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
            });
            let kit = [mat(0.62, 0.50, 0.18), mat(0.30, 0.34, 0.38)];
            b.step(0.70, 0.86, Motion::Trace, |m| {
                stores(
                    m,
                    V(0.52, 1.72, 0.08),
                    V(0.95, 0.20, 0.0).unit(),
                    3,
                    0.13,
                    kit,
                    3,
                );
            });
            b.step(0.76, 0.92, Motion::Trace, |m| {
                stores(
                    m,
                    V(1.72, 1.30, 0.08),
                    V(0.10, -0.95, 0.0).unit(),
                    3,
                    0.13,
                    kit,
                    6,
                );
            });
            b.step(0.70, 0.84, Motion::Pop, |m| {
                m.slab(V(0.22, 1.60, 0.05), V(0.20, 0.24, 0.24), white);
                m.slab(V(0.42, 1.64, 0.10), V(0.015, 0.16, 0.12), k.light);
            });
            b.step(0.32, 0.58, Motion::Rise, |m| {
                m.cone(V(0.28, 0.28, 0.0), V(0.28, 0.28, 0.85), 0.13, 0.08, k.wall);
            });
            b.step(0.54, 0.72, Motion::Drop(0.14), |m| {
                m.ball(V(0.28, 0.28, 0.98), V(0.24, 0.24, 0.16), GLASS);
                m.rod(V(0.28, 0.28, 0.93), V(0.28, 0.28, 0.99), 0.25, HOUSE);
            });
        }
        Role::Dock => {
            // A horseshoe pier around the slip.
            b.seq(0.00, 0.38, 11, Motion::Rise, |m, i| {
                let a = 1.7 + i as f32 * 0.42;
                let p = V(1.5 + 1.12 * a.cos(), 1.5 + 1.12 * a.sin(), 0.0);
                m.rod(p + V(0.0, 0.0, -0.1), p + V(0.0, 0.0, 0.13), 0.33, k.trim);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.15), 0.338, HOUSE);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.18), 0.31, k.floor);
            });
            // Struts hold the ring; lamps mark the mouth of the slip.
            for (idx, (x, y)) in [(2.40f32, 0.90f32), (0.90, 2.40)].into_iter().enumerate() {
                let t0 = 0.44 + 0.06 * idx as f32;
                let foot = V(x, y, 0.18);
                let to = V(1.5 + (x - 1.5) * 0.74, 1.5 + (y - 1.5) * 0.74, 0.62);
                b.sub(t0, t0 + 0.16, |b| {
                    b.step(0.00, 0.72, Motion::Rise, |m| {
                        m.rod(foot, to, 0.075, k.trim);
                    });
                    b.step(0.55, 1.00, Motion::Pop, |m| {
                        m.ball(foot + V(0.0, 0.0, 0.24), V(0.06, 0.06, 0.06), k.light);
                    });
                });
            }
            b.step(0.56, 0.88, Motion::Trace, |m| {
                ring(
                    m,
                    V(1.5, 1.5, 0.95),
                    (V(0.7071, -0.7071, 0.0), Z),
                    1.02,
                    0.07,
                    white,
                );
            });
            b.step(0.82, 0.94, Motion::Pop, |m| {
                m.ball(V(1.5, 1.5, 1.96), V(0.13, 0.13, 0.10), HOUSE);
            });
            b.sub(0.28, 0.66, |b| drum(b, k, white, 0.72, 0.72, 0.42, 0.72));
            let buoys = [(2.40f32, 0.90f32), (0.90, 2.40)];
            b.seq(0.40, 0.56, buoys.len(), Motion::Pop, |m, i| {
                let (x, y) = buoys[i];
                m.ball(V(x, y, 0.18), V(0.22, 0.22, 0.22), HOUSE);
            });
        }
        Role::Depot => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.5, 1.5, 1.42));
            b.step(0.16, 0.38, Motion::Expand, |m| {
                m.rod(V(1.5, 1.5, 0.08), V(1.5, 1.5, 0.12), 0.85, k.trim);
                m.rod(V(1.5, 1.5, 0.10), V(1.5, 1.5, 0.125), 0.70, HAZARD);
                m.rod(V(1.5, 1.5, 0.11), V(1.5, 1.5, 0.13), 0.62, k.floor);
            });
            b.seq(0.30, 0.52, 12, Motion::Pop, |m, i| {
                let p = V(1.5, 1.5, 0.12) + V(0.92, 0.0, 0.0).yaw(i as f32 * 0.5236);
                m.slab(
                    p - V(0.05, 0.05, 0.0),
                    V(0.10, 0.10, 0.035),
                    if i % 3 == 0 { HOUSE } else { white },
                );
            });
            // A control pod and a rack of spare plates.
            b.sub(0.28, 0.64, |b| drum(b, k, white, 0.52, 0.62, 0.24, 0.40));
            let kit = [mat(0.62, 0.50, 0.18), mat(0.30, 0.34, 0.38)];
            b.step(0.74, 0.88, Motion::Trace, |m| {
                stores(
                    m,
                    V(0.36, 2.05, 0.09),
                    V(0.55, 0.60, 0.0).unit(),
                    5,
                    0.17,
                    kit,
                    5,
                );
            });
            b.step(0.80, 0.92, Motion::Trace, |m| {
                stores(m, V(2.35, 2.35, 0.09), V(0.6, -0.8, 0.0), 3, 0.17, kit, 8);
            });
            b.seq(0.50, 0.72, 4, Motion::Rise, |m, i| {
                let x = 2.05 + 0.09 * i as f32;
                m.slab(
                    V(x, 0.45, 0.06),
                    V(0.045, 0.30, 0.34),
                    if i == 1 { HOUSE } else { white },
                );
            });
            // Three mending arms bowed over the pad.
            for i in 0..3 {
                let a = i as f32 * 2.0944 + 0.5;
                let ang = a + 0.25 * turn.sin();
                let c = V(1.5, 1.5, 0.0);
                let t0 = 0.54 + 0.06 * i as f32;
                b.sub(t0, t0 + 0.20, |b| {
                    b.step(0.22, 0.82, Motion::Trace, |m| {
                        limb(
                            m,
                            &[
                                c + V(1.15, 0.0, 0.0).yaw(a),
                                c + V(1.10, 0.0, 0.85).yaw(a),
                                c + V(0.55, 0.0, 1.15).yaw(ang),
                            ],
                            0.12,
                            0.05,
                            white,
                        );
                    });
                    b.step(0.72, 1.00, Motion::Pop, |m| {
                        m.ball(
                            c + V(0.52, 0.0, 1.10).yaw(ang),
                            V(0.07, 0.07, 0.09),
                            k.light,
                        );
                    });
                    b.step(0.00, 0.35, Motion::Pop, |m| {
                        m.ball(c + V(1.15, 0.0, 0.05).yaw(a), V(0.2, 0.2, 0.16), HOUSE);
                    });
                });
            }
        }
        Role::Gun | Role::Flak => {
            if role == Role::Gun {
                // A round plinth in petals.
                b.step(0.00, 0.32, Motion::Expand, |m| {
                    m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.12), 0.46, 0.40, k.floor);
                    m.rod(V(0.5, 0.5, 0.10), V(0.5, 0.5, 0.17), 0.36, HOUSE);
                });
                b.step(0.26, 0.62, Motion::Rise, |m| {
                    m.cone(V(0.5, 0.5, 0.12), V(0.5, 0.5, 0.40), 0.30, 0.20, white);
                });
                b.step(0.58, 0.76, Motion::Expand, |m| {
                    m.rod(V(0.5, 0.5, 0.24), V(0.5, 0.5, 0.265), 0.27, k.light);
                });
                b.seq(0.54, 0.88, 6, Motion::Pop, |m, i| {
                    let p = V(0.5, 0.5, 0.0) + V(0.36, 0.0, 0.08).yaw(i as f32 * 1.0472);
                    m.taper(
                        p - V(0.06, 0.06, 0.0),
                        V(0.12, 0.12, 0.13),
                        [0.03; 4],
                        white,
                    );
                });
            } else {
                // An open tripod with a magazine drum at each foot.
                b.step(0.00, 0.26, Motion::Expand, |m| {
                    m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.05), 0.30, 0.26, k.floor);
                });
                for i in 0..3 {
                    let a = i as f32 * 2.0944 + 0.785;
                    let c = V(0.5, 0.5, 0.0);
                    let p = c + V(0.40, 0.0, 0.0).yaw(a);
                    let dm0 = 0.18 + 0.10 * i as f32;
                    b.step(dm0, dm0 + 0.18, Motion::Rise, |m| {
                        m.rod(p, p + V(0.0, 0.0, 0.26), 0.115, white);
                        m.rod(p + V(0.0, 0.0, 0.13), p + V(0.0, 0.0, 0.19), 0.125, HOUSE);
                        m.ball(p + V(0.0, 0.0, 0.27), V(0.075, 0.075, 0.05), k.light);
                    });
                    let st0 = 0.46 + 0.08 * i as f32;
                    b.step(st0, st0 + 0.14, Motion::Trace, |m| {
                        limb(
                            m,
                            &[p + V(0.0, 0.0, 0.16), c + V(0.0, 0.0, 0.38)],
                            0.05,
                            0.05,
                            k.trim,
                        );
                    });
                }
                b.step(0.70, 0.90, Motion::Drop(0.10), |m| {
                    m.rod(V(0.5, 0.5, 0.32), V(0.5, 0.5, 0.41), 0.17, white);
                });
            }
        }
        Role::Heavy => {
            b.step(0.00, 0.26, Motion::Expand, |m| {
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.14), 0.46, 0.40, k.floor);
            });
            b.step(0.20, 0.62, Motion::Rise, |m| {
                m.cone(V(0.5, 0.5, 0.14), V(0.5, 0.5, 1.15), 0.20, 0.07, white);
                m.rod(V(0.5, 0.5, 0.40), V(0.5, 0.5, 0.48), 0.20, HOUSE);
            });
            b.step(0.76, 0.94, Motion::Pop, |m| {
                m.ball(V(0.5, 0.5, 1.40), V(0.17, 0.17, 0.26), k.light);
            });
            b.step(0.66, 0.84, Motion::Trace, |m| {
                ring(m, V(0.5, 0.5, 1.40), (X, Y), 0.32, 0.04, white);
            });
            b.step(0.56, 0.74, Motion::Trace, |m| {
                ring(m, V(0.5, 0.5, 1.22), (X, Y), 0.22, 0.03, HOUSE);
            });
        }
        Role::Strike => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.96));
            b.seq(0.32, 0.66, 3, Motion::Trace, |m, i| {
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
            });
            b.step(0.60, 0.80, Motion::Drop(0.20), |m| {
                m.rod(V(1.0, 1.0, 1.48), V(1.0, 1.0, 1.56), 0.60, HOUSE);
                m.ball(V(1.0, 1.0, 1.56), V(0.50, 0.50, 0.20), GLASS);
            });
            b.seq(0.22, 0.46, 6, Motion::Pop, |m, i| {
                let p = V(1.0, 1.0, 0.0) + V(0.52, 0.0, 0.0).yaw(i as f32 * 1.0472 + 0.9);
                m.taper(
                    p - V(0.07, 0.07, 0.0),
                    V(0.14, 0.14, 0.26),
                    [0.03; 4],
                    if i % 2 == 0 { k.trim } else { white },
                );
            });
            b.seq(0.74, 0.90, 8, Motion::Trace, |m, i| {
                let a = i as f32 * 0.7854;
                m.rod(
                    V(1.0, 1.0, 1.57) + V(0.12, 0.0, 0.18).yaw(a),
                    V(1.0, 1.0, 1.57) + V(0.55, 0.0, 0.0).yaw(a),
                    0.018,
                    white,
                );
            });
            b.step(0.16, 0.38, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.5), 0.34, 0.16, k.wall);
            });
            b.step(0.78, 0.94, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.5), V(1.0, 1.0, 1.45), 0.05, 0.12, k.light);
            });
        }
        Role::Support => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.96));
            b.step(0.16, 0.44, Motion::Rise, |m| {
                m.taper(V(0.45, 0.45, 0.05), V(1.1, 1.1, 0.22), [0.12; 4], k.wall);
                m.taper(V(0.58, 0.58, 0.27), V(0.84, 0.84, 0.10), [0.10; 4], k.trim);
                m.slab(V(0.43, 0.43, 0.10), V(1.14, 1.14, 0.03), HOUSE);
            });
            let bollards = [(0.36f32, 1.0f32), (1.0, 0.36), (1.64, 1.0), (1.0, 1.64)];
            b.seq(0.32, 0.58, bollards.len(), Motion::Rise, |m, i| {
                let (x, y) = bollards[i];
                m.taper(
                    V(x - 0.10, y - 0.10, 0.05),
                    V(0.20, 0.20, 0.30),
                    [0.05; 4],
                    white,
                );
                m.ball(V(x, y, 0.36), V(0.05, 0.05, 0.05), k.light);
            });
            b.step(0.50, 0.80, Motion::Trace, |m| {
                ring(
                    m,
                    V(1.0, 1.0, 1.0),
                    (V(0.7071, -0.7071, 0.0), Z),
                    0.72,
                    0.10,
                    white,
                );
            });
            b.step(0.66, 0.88, Motion::Trace, |m| {
                ring(
                    m,
                    V(1.0, 1.0, 1.0),
                    (V(0.7071, -0.7071, 0.0), Z),
                    0.58,
                    0.05,
                    k.light,
                );
            });
            let emitters = [0.8f32, 2.35, 3.95, 5.5];
            b.seq(0.78, 0.94, emitters.len(), Motion::Pop, |m, i| {
                let a = emitters[i];
                let r = 0.72;
                let p = V(
                    1.0 + 0.7071 * r * a.cos(),
                    1.0 - 0.7071 * r * a.cos(),
                    1.0 + r * a.sin(),
                );
                m.ball(p, V(0.15, 0.15, 0.15), HOUSE);
            });
        }
        Role::Mint => {
            b.sub(0.00, 0.20, |b| plate(b, k, white, 1.0, 1.0, 0.95));
            // A crystal grown under glass.
            b.step(0.16, 0.42, Motion::Rise, |m| {
                m.rod(V(0.95, 0.95, 0.05), V(0.95, 0.95, 0.40), 0.55, k.wall);
                m.rod(V(0.95, 0.95, 0.28), V(0.95, 0.95, 0.35), 0.565, HOUSE);
            });
            b.step(0.64, 0.94, Motion::Trace, |m| {
                crystals(m, V(0.95, 0.95, 0.40), 0.62, ORE, 9);
            });
            b.seq(0.46, 0.74, 4, Motion::Trace, |m, i| {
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
            });
            b.step(0.72, 0.86, Motion::Pop, |m| {
                m.ball(V(0.95, 0.95, 1.45), V(0.08, 0.08, 0.08), k.light);
            });
            b.step(0.26, 0.40, Motion::Expand, |m| {
                m.rod(V(0.95, 0.95, 0.10), V(0.95, 0.95, 0.15), 0.60, k.trim);
            });
            b.step(0.36, 0.48, Motion::Expand, |m| {
                m.rod(V(0.95, 0.95, 0.40), V(0.95, 0.95, 0.44), 0.58, white);
            });
            b.step(0.48, 0.62, Motion::Trace, |m| {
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
            });
            let tanks = [(1.62f32, 1.05f32), (1.05, 1.62)];
            b.seq(0.34, 0.54, tanks.len(), Motion::Pop, |m, i| {
                let (x, y) = tanks[i];
                m.rod(V(x, y, 0.12), V(x, y, 0.16), 0.18, HOUSE);
                m.ball(V(x, y, 0.1), V(0.17, 0.17, 0.2), white);
            });
        }
    }
}
