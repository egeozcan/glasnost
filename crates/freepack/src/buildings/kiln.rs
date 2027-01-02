//! Kiln Combine buildings and their multi-step construction.

use super::{COAL, HAZARD, HOUSE, Look, ORE, Role, Style, heap, limb, stores};
use crate::buildup::{Build, Motion};
use crate::solid::{Mat, Model, Pattern, V, mat, soft};

#[derive(Clone, Copy)]
struct Palette {
    k: Look,
    iron: Mat,
    panes: Mat,
}

/// Concrete paving slab with four corner iron bollards.
fn plot(b: &mut Build<'_>, pal: Palette, w: f32, h: f32) {
    b.step(0.00, 0.60, Motion::Expand, |m| {
        m.slab(V(0.05, 0.05, 0.0), V(w - 0.1, h - 0.1, 0.05), pal.k.floor);
    });
    let corners = [
        (0.05, 0.05),
        (w - 0.17, 0.05),
        (0.05, h - 0.17),
        (w - 0.17, h - 0.17),
    ];
    b.seq(0.45, 1.00, 4, Motion::Rise, |m, i| {
        let (x, y) = corners[i];
        m.slab(V(x, y, 0.0), V(0.12, 0.12, 0.16), pal.iron);
    });
}

/// Square brick plinth, tapering stack, iron hoops, ember throat, and vent.
fn chimney(b: &mut Build<'_>, pal: Palette, x: f32, y: f32, r: f32, h: f32) {
    b.step(0.00, 0.34, Motion::Rise, |m| {
        m.slab(
            V(x - r * 1.2, y - r * 1.2, 0.0),
            V(r * 2.4, r * 2.4, h * 0.24),
            pal.k.wall,
        );
    });
    b.step(0.24, 0.78, Motion::Rise, |m| {
        m.cone(V(x, y, h * 0.2), V(x, y, h), r, r * 0.66, pal.k.wall);
    });
    b.step(0.62, 0.82, Motion::Expand, |m| {
        m.rod(V(x, y, h * 0.60), V(x, y, h * 0.66), r * 0.90, pal.iron);
    });
    b.step(0.72, 0.92, Motion::Expand, |m| {
        m.rod(V(x, y, h * 0.94), V(x, y, h * 1.01), r * 0.82, pal.iron);
    });
    b.step(0.80, 1.00, Motion::Pop, |m| {
        m.rod(V(x, y, h * 1.0), V(x, y, h * 1.02), r * 0.55, pal.k.dark);
        m.rod(V(x, y, h * 1.01), V(x, y, h * 1.025), r * 0.26, pal.k.light);
        m.vent(V(x, y, h * 1.03), (r / 0.24).clamp(0.6, 1.1));
    });
}

/// A brick shed under a sawtooth roof, its glazing glowing.
fn shed(b: &mut Build<'_>, pal: Palette, at: V, s: V, teeth: i32, painted: bool) {
    b.step(0.00, 0.46, Motion::Rise, |m| {
        m.slab(at, s, pal.k.wall);
    });
    let n = (s.0 / 0.5) as i32;
    b.seq(0.30, 0.58, (n + 1) as usize, Motion::Rise, |m, idx| {
        let i = idx as i32;
        let u = at.0 + (s.0 - 0.07) * i as f32 / n.max(1) as f32;
        m.slab(V(u, at.1 + s.1, at.2), V(0.07, 0.05, s.2), pal.iron);
    });
    let d = s.0 / teeth as f32;
    b.seq(0.50, 0.96, teeth as usize, Motion::Drop(0.18), |m, idx| {
        let i = idx as i32;
        let p = V(at.0 + i as f32 * d, at.1 - 0.03, at.2 + s.2);
        m.taper(
            p,
            V(d, s.1 + 0.06, 0.34),
            [d * 0.95, 0.0, 0.0, 0.0],
            if painted && i == 0 { HOUSE } else { pal.k.roof },
        );
        m.slab(
            V(p.0 + d - 0.012, p.1 + 0.08, p.2 + 0.08),
            V(0.02, s.1 - 0.10, 0.15),
            pal.panes,
        );
        // Panes in iron bars, one in four broken or boarded up.
        let bars = (s.1 / 0.17) as i32;
        for j in 0..=bars {
            let y = p.1 + 0.08 + (s.1 - 0.10) * j as f32 / bars as f32;
            m.slab(
                V(p.0 + d - 0.02, y - 0.016, p.2 + 0.06),
                V(0.05, 0.032, 0.20),
                pal.iron,
            );
            if j < bars && crate::solid::noise(i, j / 2, 31) < 0.34 {
                m.slab(
                    V(p.0 + d - 0.018, y, p.2 + 0.08),
                    V(0.035, 0.17, 0.15),
                    pal.k.dark,
                );
            }
        }
    });
}

/// Framed furnace mouth with inner fire glow, glazing, and iron bars.
fn furnace(b: &mut Build<'_>, pal: Palette, x: f32, y: f32, w: f32, h: f32) {
    b.step(0.00, 0.55, Motion::Rise, |m| {
        m.slab(
            V(x - 0.05, y - 0.03, 0.0),
            V(w + 0.1, 0.08, h + 0.08),
            pal.iron,
        );
        // Iron doors stand a hand's breadth open on the fire.
        m.slab(V(x, y, 0.05), V(w, 0.06, h - 0.05), pal.k.dark);
    });
    b.step(0.45, 1.00, Motion::Pop, |m| {
        m.slab(
            V(x + w * 0.42, y + 0.02, 0.05),
            V(w * 0.16, 0.05, h * 0.72),
            pal.k.light,
        );
        m.slab(V(x, y + 0.02, h * 0.80), V(w, 0.05, h * 0.12), pal.panes);
        for i in 1..3 {
            m.slab(
                V(x + w * i as f32 / 3.0 - 0.015, y + 0.03, 0.05),
                V(0.03, 0.04, h - 0.05),
                pal.iron,
            );
        }
    });
}

/// Open-web iron truss girder spanning from `a` to `b`.
fn girder(m: &mut Model, iron: Mat, a: V, b: V) {
    m.rod(a, b, 0.045, iron);
    let up = V(0.0, 0.0, 0.15);
    m.rod(a + up, b + up, 0.03, iron);
    for i in 0..6 {
        let p = |t: f32| a + (b - a).times(t / 6.0);
        m.rod(p(i as f32), p(i as f32 + 0.5) + up, 0.02, iron);
        m.rod(p(i as f32 + 0.5) + up, p(i as f32 + 1.0), 0.02, iron);
    }
}

/// The Kiln Combine: square plots, brick, black iron, sawtooth roofs, a
/// chimney on everything and fire behind every opening.
pub(super) fn build(b: &mut Build<'_>, role: Role, turn: f32) {
    let k = Style::Kiln.look();
    let (w, h) = role.size();
    let (w, h) = (w as f32, h as f32);
    let iron = mat(0.20, 0.20, 0.21).metal(0.6);
    let panes = k.light.with(Pattern::Panels(0.17));
    let pal = Palette { k, iron, panes };

    match role {
        Role::Yard => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.sub(0.14, 0.60, |b| {
                shed(b, pal, V(0.2, 0.2, 0.05), V(1.7, 1.45, 0.85), 3, true);
            });
            b.sub(0.28, 0.70, |b| chimney(b, pal, 2.35, 0.5, 0.26, 2.05));
            // A travelling crane on trestles over the works.
            let legs = [(0.25, 2.75), (2.75, 2.75), (0.25, 1.95), (2.75, 1.95)];
            b.seq(0.42, 0.64, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.rod(
                    V(x, y, 0.0),
                    V(x, if y > 2.0 { y - 0.35 } else { y + 0.35 }, 1.2),
                    0.05,
                    iron,
                );
            });
            b.step(0.58, 0.78, Motion::Trace, |m| {
                girder(m, iron, V(0.2, 2.36, 1.2), V(2.8, 2.36, 1.2));
            });
            let x = 1.5 + 0.8 * turn.sin();
            b.step(0.72, 0.92, Motion::Slide(V(-0.7, 0.0, 0.0)), |m| {
                m.slab(V(x - 0.17, 2.2, 1.12), V(0.34, 0.32, 0.26), HOUSE);
                m.rod(V(x, 2.36, 0.55), V(x, 2.36, 1.12), 0.015, iron);
                m.slab(V(x - 0.2, 2.26, 0.42), V(0.4, 0.2, 0.14), k.roof);
            });
            b.sub(0.46, 0.66, |b| furnace(b, pal, 0.75, 1.67, 0.5, 0.5));
            b.step(0.76, 0.92, Motion::Pop, |m| {
                heap(m, V(2.4, 1.35, 0.05), 0.3, 0.3, COAL);
            });
        }
        Role::Power => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // Two great boilers lie on brick cradles over their fires.
            b.step(0.14, 0.38, Motion::Rise, |m| {
                m.slab(V(0.2, 0.85, 0.05), V(1.55, 0.88, 0.34), k.wall);
            });
            for (i, x) in [0.58, 1.36].into_iter().enumerate() {
                let (b0, b1, p0, p1) = if i == 0 {
                    (0.42, 0.64, 0.60, 0.78)
                } else {
                    (0.54, 0.76, 0.70, 0.86)
                };
                let q = |y: f32| V(x, y, 0.62);
                b.step(b0, b1, Motion::Drop(0.24), |m| {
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
                });
                b.step(p0, p1, Motion::Trace, |m| {
                    m.rod(V(x, 1.0, 0.90), V(x, 1.0, 1.08), 0.075, k.trim);
                    limb(
                        m,
                        &[V(x, 1.0, 1.06), V(x, 0.72, 1.16), V(x, 0.50, 1.05)],
                        0.060,
                        0.060,
                        k.trim,
                    );
                });
            }
            b.sub(0.22, 0.60, |b| chimney(b, pal, 0.5, 0.45, 0.27, 1.95));
            b.sub(0.30, 0.68, |b| chimney(b, pal, 1.35, 0.45, 0.27, 1.95));
            b.sub(0.72, 0.86, |b| furnace(b, pal, 0.41, 1.72, 0.34, 0.26));
            b.sub(0.78, 0.92, |b| furnace(b, pal, 1.19, 1.72, 0.34, 0.26));
        }
        Role::Refinery => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // A blast furnace fed by an ore conveyor.
            b.step(0.14, 0.40, Motion::Rise, |m| {
                m.cone(V(0.85, 0.85, 0.0), V(0.85, 0.85, 0.55), 0.62, 0.52, k.wall);
            });
            b.step(0.34, 0.64, Motion::Rise, |m| {
                m.cone(
                    V(0.85, 0.85, 0.55),
                    V(0.85, 0.85, 1.45),
                    0.52,
                    0.30,
                    iron.with(Pattern::Ribs(0.14)),
                );
            });
            b.step(0.36, 0.50, Motion::Expand, |m| {
                m.rod(V(0.85, 0.85, 0.52), V(0.85, 0.85, 0.60), 0.56, HOUSE);
            });
            b.step(0.60, 0.74, Motion::Expand, |m| {
                m.rod(V(0.85, 0.85, 1.42), V(0.85, 0.85, 1.50), 0.34, iron);
                m.rod(V(0.85, 0.85, 1.50), V(0.85, 0.85, 1.51), 0.24, k.light);
            });
            b.sub(0.50, 0.70, |b| furnace(b, pal, 0.65, 1.42, 0.36, 0.34));
            b.step(0.20, 0.38, Motion::Expand, |m| {
                m.slab(V(1.75, 0.95, 0.05), V(1.15, 1.05, 0.05), HAZARD);
                m.slab(V(1.83, 1.03, 0.06), V(0.99, 0.89, 0.06), iron);
            });
            b.step(0.58, 0.82, Motion::Trace, |m| {
                girder(m, iron, V(2.1, 0.9, 0.25), V(1.0, 0.85, 1.42));
            });
            b.step(0.66, 0.84, Motion::Drop(0.18), |m| {
                m.taper(
                    V(1.95, 0.35, 0.05),
                    V(0.75, 0.55, 0.4),
                    [-0.1, -0.1, -0.1, -0.1],
                    HOUSE,
                );
            });
            b.step(0.82, 0.94, Motion::Pop, |m| {
                heap(m, V(2.3, 0.62, 0.42), 0.26, 0.18, ORE);
            });
            b.sub(0.26, 0.62, |b| {
                shed(b, pal, V(0.2, 1.95, 0.05), V(1.35, 0.75, 0.55), 2, false);
            });
            b.sub(0.48, 0.76, |b| chimney(b, pal, 1.9, 2.45, 0.2, 1.35));
        }
        Role::Barracks => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // The shift house: a gabled brick hall with a furnace door, clocking
            // posts under an iron gate, and a drill yard of scorched plate.
            b.step(0.14, 0.42, Motion::Rise, |m| {
                m.slab(V(0.18, 0.16, 0.05), V(1.62, 0.86, 0.62), k.wall);
            });
            // A steep gable with a painted ridge and a bell turret.
            b.step(0.40, 0.60, Motion::Drop(0.18), |m| {
                m.taper(
                    V(0.13, 0.10, 0.67),
                    V(1.72, 0.98, 0.50),
                    [0.0, 0.0, 0.47, 0.47],
                    k.roof.with(Pattern::Ribs(0.12)),
                );
            });
            b.step(0.50, 0.64, Motion::Drop(0.14), |m| {
                m.rod(V(0.11, 0.59, 1.17), V(1.87, 0.59, 1.17), 0.06, HOUSE);
            });
            b.step(0.56, 0.72, Motion::Rise, |m| {
                m.slab(V(1.30, 0.42, 0.90), V(0.34, 0.34, 0.46), k.wall);
                m.slab(V(1.36, 0.74, 1.12), V(0.22, 0.04, 0.18), panes);
                m.slab(V(1.62, 0.48, 1.12), V(0.04, 0.22, 0.18), panes);
            });
            b.step(0.68, 0.82, Motion::Drop(0.14), |m| {
                m.taper(
                    V(1.25, 0.37, 1.36),
                    V(0.44, 0.44, 0.34),
                    [0.21, 0.21, 0.21, 0.21],
                    HOUSE,
                );
            });
            b.sub(0.46, 0.66, |b| furnace(b, pal, 0.72, 1.03, 0.52, 0.50));
            b.step(0.36, 0.52, Motion::Pop, |m| {
                m.slab(V(0.28, 1.02, 0.26), V(0.26, 0.04, 0.18), panes);
                m.slab(V(1.42, 1.02, 0.26), V(0.26, 0.04, 0.18), panes);
            });
            b.sub(0.34, 0.68, |b| chimney(b, pal, 0.34, 1.34, 0.15, 1.45));
            b.step(0.22, 0.40, Motion::Expand, |m| {
                m.slab(
                    V(0.62, 1.16, 0.05),
                    V(1.14, 0.64, 0.03),
                    iron.with(Pattern::Panels(0.16)),
                );
                m.slab(V(0.62, 1.16, 0.075), V(1.14, 0.06, 0.015), HAZARD);
            });
            let posts = [0.66, 1.72];
            b.seq(0.62, 0.78, 2, Motion::Rise, |m, i| {
                let x = posts[i];
                m.rod(V(x, 1.82, 0.0), V(x, 1.82, 0.74), 0.045, iron);
                m.ball(V(x, 1.82, 0.80), V(0.065, 0.065, 0.065), k.light);
            });
            b.step(0.74, 0.86, Motion::Drop(0.12), |m| {
                m.slab(V(0.66, 1.79, 0.58), V(1.06, 0.06, 0.14), HOUSE);
            });
            // Lockers and a stack of bunks.
            b.seq(0.76, 0.92, 3, Motion::Pop, |m, i| {
                m.slab(
                    V(1.56, 1.26 + 0.14 * i as f32, 0.07),
                    V(0.16, 0.12, 0.26),
                    k.roof,
                );
            });
        }
        Role::Factory => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.sub(0.14, 0.64, |b| {
                shed(b, pal, V(0.15, 0.6, 0.05), V(2.35, 1.9, 0.95), 4, true);
            });
            b.sub(0.28, 0.68, |b| chimney(b, pal, 0.5, 0.33, 0.21, 2.1));
            b.sub(0.36, 0.76, |b| chimney(b, pal, 1.2, 0.33, 0.21, 1.8));
            b.step(0.52, 0.70, Motion::Rise, |m| {
                m.slab(V(2.46, 0.95, 0.0), V(0.10, 1.2, 0.85), iron);
                m.slab(V(2.52, 1.05, 0.0), V(0.06, 1.0, 0.70), k.dark);
            });
            b.step(0.64, 0.76, Motion::Drop(0.12), |m| {
                m.slab(V(2.53, 1.0, 0.72), V(0.07, 1.1, 0.10), HAZARD);
            });
            // Fire deep in the hall, and iron columns black before it.
            b.step(0.66, 0.80, Motion::Pop, |m| {
                m.slab(V(2.575, 1.12, 0.06), V(0.012, 0.86, 0.30), k.light);
            });
            let cols = [1.24, 1.50, 1.76];
            b.seq(0.68, 0.82, 3, Motion::Rise, |m, i| {
                let y = cols[i];
                m.slab(V(2.585, y, 0.0), V(0.02, 0.09, 0.72), iron);
            });
            b.step(0.74, 0.84, Motion::GrowY, |m| {
                m.slab(V(2.585, 1.10, 0.36), V(0.02, 0.90, 0.07), iron);
            });
            b.step(0.70, 0.84, Motion::GrowX, |m| {
                m.slab(V(2.55, 1.10, 0.05), V(0.38, 0.06, 0.03), iron);
                m.slab(V(2.55, 1.94, 0.05), V(0.38, 0.06, 0.03), iron);
            });
            b.sub(0.68, 0.84, |b| furnace(b, pal, 0.45, 2.52, 0.4, 0.42));
            b.sub(0.74, 0.90, |b| furnace(b, pal, 1.45, 2.52, 0.4, 0.42));
        }
        Role::Radar => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.sub(0.14, 0.46, |b| {
                shed(b, pal, V(0.2, 0.95, 0.05), V(0.85, 0.75, 0.5), 1, false);
            });
            // A lattice mast with a turning slotted array.
            let legs = [(1.0, 0.35), (1.7, 0.35), (1.0, 1.05), (1.7, 1.05)];
            b.seq(0.28, 0.56, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.rod(
                    V(x, y, 0.0),
                    V(1.35 + (x - 1.35) * 0.3, 0.7 + (y - 0.7) * 0.3, 1.45),
                    0.035,
                    iron,
                );
            });
            b.seq(0.44, 0.68, 3, Motion::Expand, |m, i| {
                let z = 0.35 + i as f32 * 0.38;
                let r = 0.33 - z * 0.15;
                m.slab(V(1.35 - r, 0.7 - r, z), V(r * 2.0, r * 2.0, 0.03), iron);
            });
            let c = V(1.35, 0.7, 1.62);
            b.step(0.62, 0.74, Motion::Rise, |m| {
                m.rod(V(1.35, 0.7, 1.4), c, 0.08, iron);
            });
            let u = V(0.78, 0.0, 0.0).yaw(turn);
            b.step(
                0.70,
                0.94,
                Motion::Swing {
                    pivot: c,
                    axis: V(1.0, 0.0, 0.0),
                    from_angle: -1.35,
                },
                |m| {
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
                },
            );
            b.sub(0.24, 0.58, |b| chimney(b, pal, 0.45, 0.5, 0.15, 1.05));
            b.sub(0.42, 0.60, |b| furnace(b, pal, 0.45, 1.72, 0.34, 0.32));
        }
        Role::Lab => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // A foundry hall with a crucible sunk in its roof.
            b.step(0.14, 0.42, Motion::Rise, |m| {
                m.slab(V(0.2, 0.2, 0.05), V(1.6, 1.6, 0.5), k.wall);
            });
            b.step(0.38, 0.58, Motion::Drop(0.16), |m| {
                m.taper(V(0.2, 0.2, 0.55), V(1.6, 1.6, 0.45), [0.3; 4], k.roof);
            });
            b.step(0.52, 0.66, Motion::Rise, |m| {
                m.rod(V(1.0, 1.0, 0.9), V(1.0, 1.0, 1.16), 0.46, iron);
            });
            b.step(0.58, 0.72, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 1.05), V(1.0, 1.0, 1.12), 0.48, HOUSE);
                m.rod(V(1.0, 1.0, 1.15), V(1.0, 1.0, 1.17), 0.37, k.light);
            });
            // A draughtsman's dividers as tall as a house stand over it.
            let top = V(1.0, 1.0, 2.05);
            let sides = [-1.0, 1.0];
            b.seq(0.56, 0.80, 2, Motion::Rise, |m, i| {
                let s = sides[i];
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
            });
            let across = V(1.0, -1.0, 0.0).times(0.36);
            let mid = V(1.0, 1.0, 1.16);
            b.step(0.72, 0.84, Motion::Expand, |m| {
                m.rod(
                    mid - across + V(0.0, 0.0, 0.10),
                    mid + across + V(0.0, 0.0, 0.10),
                    0.032,
                    iron,
                );
            });
            b.step(0.78, 0.94, Motion::Drop(0.14), |m| {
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
            });
            b.sub(0.48, 0.68, |b| furnace(b, pal, 0.8, 1.82, 0.4, 0.4));
        }
        Role::Pad => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.step(0.16, 0.38, Motion::Expand, |m| {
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
            });
            b.seq(0.32, 0.46, 3, Motion::Pop, |m, i| {
                m.taper(
                    V(0.8 + i as f32 * 0.22, 0.85, 0.205),
                    V(0.2, 0.55, 0.012),
                    [0.0, 0.0, 0.0, 0.0],
                    HOUSE,
                );
            });
            // Fuel and bombs along the edges, and a stove-pipe by the cabin.
            let kit = [mat(0.46, 0.17, 0.10), soft(0.40, 0.28, 0.16)];
            b.step(0.66, 0.84, Motion::Trace, |m| {
                stores(m, V(0.62, 0.20, 0.05), V(1.0, 0.0, 0.0), 6, 0.15, kit, 4);
            });
            b.step(0.74, 0.92, Motion::Trace, |m| {
                stores(m, V(0.18, 0.72, 0.05), V(0.0, 1.0, 0.0), 6, 0.15, kit, 7);
            });
            b.step(0.36, 0.64, Motion::Rise, |m| {
                m.rod(V(0.46, 0.12, 0.0), V(0.46, 0.12, 1.42), 0.045, iron);
                m.rod(V(0.46, 0.12, 1.36), V(0.46, 0.12, 1.42), 0.065, k.dark);
            });
            // A control cabin on stilts and a fuel tank.
            let stilts = [(0.14, 0.14), (0.44, 0.14), (0.14, 0.44)];
            b.seq(0.28, 0.50, 3, Motion::Rise, |m, i| {
                let (x, y) = stilts[i];
                m.rod(V(x, y, 0.0), V(x, y, 0.8), 0.03, iron);
            });
            b.step(0.48, 0.66, Motion::Drop(0.14), |m| {
                m.slab(V(0.08, 0.08, 0.8), V(0.44, 0.44, 0.24), k.wall);
                m.slab(V(0.10, 0.5, 0.86), V(0.4, 0.03, 0.12), panes);
            });
            b.step(0.62, 0.76, Motion::Drop(0.12), |m| {
                m.wedge(V(0.05, 0.05, 1.04), V(0.5, 0.5, 0.16), 0.0, 0.25, k.roof);
            });
        }
        Role::Dock => {
            // Timber and iron piers, a slipway and a hammerhead crane.
            let pier = mat(0.40, 0.30, 0.22).with(Pattern::Ribs(0.12));
            b.step(0.00, 0.22, Motion::GrowX, |m| {
                m.slab(V(0.03, 0.03, -0.08), V(2.94, 0.85, 0.28), pier);
            });
            b.step(0.10, 0.30, Motion::GrowY, |m| {
                m.slab(V(0.03, 0.88, -0.08), V(0.62, 2.05, 0.28), pier);
            });
            b.seq(0.16, 0.42, 5, Motion::Rise, |m, i| {
                m.rod(
                    V(0.62, 1.0 + i as f32 * 0.45, -0.1),
                    V(0.62, 1.0 + i as f32 * 0.45, 0.32),
                    0.05,
                    iron,
                );
            });
            b.sub(0.28, 0.62, |b| {
                shed(b, pal, V(0.15, 0.12, 0.20), V(1.5, 0.62, 0.62), 3, true);
            });
            b.sub(0.40, 0.70, |b| chimney(b, pal, 2.0, 0.42, 0.17, 1.5));
            let legs = [(2.3, 0.2), (2.75, 0.2), (2.3, 0.7), (2.75, 0.7)];
            b.seq(0.42, 0.66, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.rod(
                    V(x, y, 0.15),
                    V(2.52 + (x - 2.52) * 0.4, 0.45 + (y - 0.45) * 0.4, 1.45),
                    0.04,
                    iron,
                );
            });
            let c = V(2.52, 0.45, 1.5);
            // The arm turns on a drum that the four legs carry.
            b.step(0.60, 0.74, Motion::Drop(0.12), |m| {
                m.rod(c - V(0.0, 0.0, 0.16), c - V(0.0, 0.0, 0.03), 0.21, iron);
                m.rod(c - V(0.0, 0.0, 0.12), c - V(0.0, 0.0, 0.07), 0.225, HOUSE);
            });
            let u = V(0.0, 1.0, 0.0).yaw(0.35 * turn.sin() + 0.25);
            b.step(
                0.68,
                0.86,
                Motion::Swing {
                    pivot: c,
                    axis: V(0.0, 0.0, 1.0),
                    from_angle: -1.1,
                },
                |m| {
                    girder(m, iron, c - u.times(0.45), c + u.times(1.6));
                    m.slab(
                        c - u.times(0.45) + V(-0.13, -0.13, -0.08),
                        V(0.26, 0.26, 0.26),
                        HOUSE,
                    );
                },
            );
            // The hook is drawn up close under the arm.
            let e = c + u.times(1.4);
            b.step(0.84, 0.94, Motion::Drop(0.15), |m| {
                m.rod(V(e.0, e.1, 1.24), e, 0.030, iron);
                m.slab(V(e.0 - 0.10, e.1 - 0.10, 1.10), V(0.20, 0.20, 0.16), HOUSE);
            });
        }
        Role::Depot => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // An inspection pit between rails under a gantry.
            b.step(0.16, 0.40, Motion::Expand, |m| {
                m.slab(V(0.45, 0.75, 0.05), V(2.1, 1.5, 0.08), iron);
                m.slab(V(0.45, 0.75, 0.12), V(2.1, 0.12, 0.02), HAZARD);
                m.slab(V(0.45, 2.13, 0.12), V(2.1, 0.12, 0.02), HAZARD);
                m.slab(V(0.7, 1.25, 0.12), V(1.6, 0.5, 0.015), k.dark);
                m.slab(V(0.75, 1.45, 0.13), V(1.5, 0.1, 0.01), k.light);
            });
            let legs = [(1.05, 0.6), (1.95, 0.6), (1.05, 2.4), (1.95, 2.4)];
            b.seq(0.38, 0.62, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.rod(V(x, y, 0.0), V(1.5 + (x - 1.5) * 0.35, y, 1.35), 0.05, iron);
            });
            b.step(0.56, 0.76, Motion::Trace, |m| {
                girder(m, iron, V(1.5, 0.55, 1.35), V(1.5, 2.45, 1.35));
            });
            let y = 1.5 + 0.55 * turn.sin();
            b.step(0.70, 0.88, Motion::Slide(V(0.0, -0.6, 0.0)), |m| {
                m.slab(V(1.32, y - 0.15, 1.24), V(0.36, 0.3, 0.26), HOUSE);
                m.rod(V(1.5, y, 0.75), V(1.5, y, 1.25), 0.03, iron);
                m.ball(V(1.5, y, 0.72), V(0.07, 0.07, 0.07), k.light);
            });
            b.sub(0.22, 0.52, |b| {
                shed(b, pal, V(0.15, 0.1, 0.05), V(0.85, 0.42, 0.5), 1, false);
            });
            let kit = [mat(0.46, 0.17, 0.10), soft(0.40, 0.28, 0.16)];
            b.step(0.68, 0.82, Motion::Trace, |m| {
                stores(m, V(1.30, 0.22, 0.05), V(1.0, 0.0, 0.0), 4, 0.17, kit, 9);
            });
            b.step(0.74, 0.88, Motion::Trace, |m| {
                stores(m, V(0.22, 0.85, 0.05), V(0.0, 1.0, 0.0), 6, 0.18, kit, 12);
            });
            b.step(0.80, 0.94, Motion::Trace, |m| {
                stores(m, V(2.78, 1.0, 0.05), V(0.0, 1.0, 0.0), 6, 0.16, kit, 15);
            });
            b.step(0.80, 0.94, Motion::Pop, |m| {
                heap(m, V(2.55, 0.4, 0.05), 0.22, 0.2, mat(0.38, 0.24, 0.17));
            });
        }
        Role::Gun | Role::Flak => {
            if role == Role::Gun {
                b.step(0.00, 0.36, Motion::Rise, |m| {
                    m.taper(V(0.06, 0.06, 0.0), V(0.88, 0.88, 0.30), [0.12; 4], k.wall);
                });
                b.step(0.48, 0.68, Motion::Drop(0.10), |m| {
                    m.slab(V(0.16, 0.16, 0.30), V(0.68, 0.68, 0.05), iron);
                });
                let corners = [(0.06, 0.06), (0.78, 0.06), (0.06, 0.78), (0.78, 0.78)];
                b.seq(0.26, 0.56, 4, Motion::Rise, |m, i| {
                    let (x, y) = corners[i];
                    m.slab(V(x, y, 0.0), V(0.16, 0.16, 0.34), HOUSE);
                });
            } else {
                // The flak stands on the round lid of an old boiler, banded
                // and bolted, with its firebox below.
                let c = |z: f32| V(0.5, 0.5, z);
                b.step(0.00, 0.32, Motion::Rise, |m| {
                    m.cone(c(0.0), c(0.30), 0.46, 0.40, iron);
                });
                b.step(0.16, 0.30, Motion::Expand, |m| {
                    m.rod(c(0.05), c(0.11), 0.47, k.trim);
                });
                b.step(0.24, 0.38, Motion::Expand, |m| {
                    m.rod(c(0.20), c(0.29), 0.44, HOUSE);
                });
                b.step(0.30, 0.44, Motion::Expand, |m| {
                    m.rod(c(0.29), c(0.35), 0.40, k.trim);
                });
                b.seq(0.38, 0.60, 10, Motion::Pop, |m, i| {
                    let a = i as f32 * 0.6283;
                    m.ball(
                        c(0.355) + V(0.35 * a.cos(), 0.35 * a.sin(), 0.0),
                        V(0.03, 0.03, 0.02),
                        iron.dim(1.5),
                    );
                });
            }
            // Sandbags in two courses, a brazier and the ready ammunition.
            let sack = soft(0.52, 0.44, 0.29);
            let (sb_bot, sb_top) = if role == Role::Gun {
                ((0.56, 0.72), (0.68, 0.84))
            } else {
                ((0.52, 0.69), (0.65, 0.82))
            };
            for i in 0..5 {
                for (course, (z, off)) in [(0.05, 0.0), (0.13, 0.07)].into_iter().enumerate() {
                    let (t0, t1) = if course == 0 { sb_bot } else { sb_top };
                    let width = (t1 - t0) / (1.0 + 0.55 * 4.0);
                    let a = t0 + width * 0.55 * i as f32;
                    let c = (a + width).min(t1);
                    b.step(a, c, Motion::Pop, |m| {
                        let u = 0.12 + 0.15 * i as f32 + off;
                        m.ball(V(0.97, u, z), V(0.055, 0.085, 0.045), sack);
                        m.ball(V(u, 0.97, z), V(0.085, 0.055, 0.045), sack);
                    });
                }
            }
            let shells = [0.30, 0.42, 0.54, 0.66];
            b.seq(0.76, 0.94, 4, Motion::Rise, |m, i| {
                let x = shells[i];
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
            });
            b.step(0.74, 0.88, Motion::Pop, |m| {
                m.slab(V(0.86, 0.36, 0.14), V(0.06, 0.28, 0.12), k.light);
            });
            if role == Role::Flak {
                b.step(0.72, 0.86, Motion::Rise, |m| {
                    m.slab(V(0.2, 0.93, 0.05), V(0.6, 0.05, 0.10), HOUSE);
                });
            }
        }
        Role::Heavy => {
            b.step(0.00, 0.28, Motion::Rise, |m| {
                m.slab(V(0.08, 0.08, 0.0), V(0.84, 0.84, 0.22), k.wall);
            });
            let legs = [(0.16, 0.16), (0.76, 0.16), (0.16, 0.76), (0.76, 0.76)];
            b.seq(0.22, 0.56, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.cone(
                    V(x + 0.04, y + 0.04, 0.2),
                    V(0.5, 0.5, 1.35),
                    0.055,
                    0.035,
                    iron,
                );
            });
            b.seq(0.48, 0.80, 4, Motion::Expand, |m, i| {
                let z = 0.42 + i as f32 * 0.2;
                m.rod(
                    V(0.5, 0.5, z),
                    V(0.5, 0.5, z + 0.09),
                    0.27 - i as f32 * 0.045,
                    HOUSE,
                );
            });
            b.step(0.74, 0.88, Motion::Drop(0.14), |m| {
                m.rod(V(0.5, 0.5, 1.28), V(0.5, 0.5, 1.36), 0.24, iron);
            });
            b.step(0.82, 0.94, Motion::Pop, |m| {
                m.ball(V(0.5, 0.5, 1.46), V(0.13, 0.13, 0.13), k.light);
            });
        }
        Role::Strike => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.step(0.14, 0.34, Motion::Rise, |m| {
                m.cone(V(1.05, 1.05, 0.0), V(1.05, 1.05, 0.40), 0.82, 0.66, k.wall);
            });
            b.step(0.28, 0.42, Motion::Expand, |m| {
                m.rod(V(1.05, 1.05, 0.38), V(1.05, 1.05, 0.46), 0.70, iron);
                m.rod(V(1.05, 1.05, 0.45), V(1.05, 1.05, 0.47), 0.54, k.light);
            });
            b.step(0.46, 0.74, Motion::Slide(V(0.0, 0.0, -0.85)), |m| {
                m.rod(
                    V(1.05, 1.05, 0.3),
                    V(1.05, 1.05, 1.35),
                    0.27,
                    mat(0.33, 0.32, 0.33).with(Pattern::Panels(0.17)),
                );
            });
            // A black iron shell with a riveted belt, warning stripes and a
            // painted nose.
            b.step(0.74, 0.90, Motion::Drop(0.22), |m| {
                m.cone(V(1.05, 1.05, 1.35), V(1.05, 1.05, 1.62), 0.27, 0.16, HOUSE);
                m.cone(V(1.05, 1.05, 1.62), V(1.05, 1.05, 1.86), 0.16, 0.02, iron);
            });
            b.step(0.68, 0.80, Motion::Pop, |m| {
                m.rod(
                    V(1.05, 1.05, 1.12),
                    V(1.05, 1.05, 1.24),
                    0.285,
                    mat(0.95, 0.70, 0.12).with(Pattern::Hazard(0.16)),
                );
            });
            let belts = [0.62, 0.92, 1.34];
            b.seq(0.68, 0.82, 3, Motion::Pop, |m, i| {
                let z = belts[i];
                m.rod(V(1.05, 1.05, z), V(1.05, 1.05, z + 0.05), 0.295, iron);
            });
            b.seq(0.70, 0.84, 4, Motion::Pop, |m, i| {
                let a = i as f32 * 1.5708 + 0.785;
                let c = V(1.05, 1.05, 0.0);
                m.cone(
                    c + V(0.44, 0.0, 0.46).yaw(a),
                    c + V(0.22, 0.0, 0.98).yaw(a),
                    0.09,
                    0.03,
                    mat(0.55, 0.26, 0.14),
                );
            });
            b.step(0.30, 0.42, Motion::Snap, |m| {
                m.vent(V(0.55, 1.45, 0.5), 0.9);
                m.vent(V(1.45, 0.55, 0.5), 0.9);
            });
            let uprights = [(0.3, 0.55), (0.55, 0.3)];
            b.seq(0.26, 0.52, 2, Motion::Rise, |m, i| {
                let (x, y) = uprights[i];
                m.rod(V(x, y, 0.0), V(x, y, 1.75), 0.04, iron);
            });
            b.seq(0.38, 0.64, 5, Motion::Trace, |m, i| {
                let z = 0.3 + i as f32 * 0.33;
                m.rod(V(0.3, 0.55, z), V(0.55, 0.3, z + 0.16), 0.025, iron);
            });
            b.step_at(0.82, 0.94, V(0.42, 0.42, 1.25), Motion::Pop, |m| {
                m.rod(V(0.42, 0.42, 1.25), V(0.95, 0.95, 1.25), 0.04, iron);
            });
        }
        Role::Support => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            // Four field coils around an anvil.
            for (idx, (x, y)) in [(0.42, 0.42), (1.58, 0.42), (0.42, 1.58), (1.58, 1.58)]
                .into_iter()
                .enumerate()
            {
                let t0 = 0.28 + idx as f32 * 0.08;
                let t1 = t0 + 0.36;
                b.sub(t0, t1, |b| {
                    b.step(0.00, 0.30, Motion::Rise, |m| {
                        m.slab(V(x - 0.2, y - 0.2, 0.0), V(0.4, 0.4, 0.22), k.wall);
                    });
                    b.step(0.22, 0.62, Motion::Rise, |m| {
                        m.rod(V(x, y, 0.2), V(x, y, 1.05), 0.10, iron);
                    });
                    b.seq(0.50, 0.86, 3, Motion::Expand, |m, i| {
                        let z = 0.32 + i as f32 * 0.22;
                        m.rod(V(x, y, z), V(x, y, z + 0.11), 0.19, HOUSE);
                    });
                    b.step(0.78, 1.00, Motion::Pop, |m| {
                        m.ball(V(x, y, 1.14), V(0.13, 0.13, 0.13), k.light);
                    });
                });
            }
            b.step(0.16, 0.34, Motion::Rise, |m| {
                m.taper(V(0.72, 0.72, 0.05), V(0.56, 0.56, 0.35), [0.14; 4], iron);
            });
            b.step(0.30, 0.44, Motion::Drop(0.16), |m| {
                m.taper(
                    V(0.60, 0.70, 0.40),
                    V(0.80, 0.60, 0.22),
                    [-0.08, -0.08, 0.0, 0.0],
                    iron,
                );
            });
        }
        Role::Mint => {
            b.sub(0.00, 0.18, |b| plot(b, pal, w, h));
            b.sub(0.14, 0.54, |b| {
                shed(b, pal, V(0.2, 0.25, 0.05), V(0.95, 0.9, 0.7), 2, true);
            });
            // Ingot stacks under a hopper.
            let courses = [(0.66, 0.80), (0.76, 0.88), (0.84, 0.94)];
            for (i, &(t0, t1)) in courses.iter().enumerate() {
                b.seq(t0, t1, 3 - i, Motion::Pop, |m, j| {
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
                });
            }
            b.step(0.54, 0.74, Motion::Drop(0.20), |m| {
                m.taper(V(1.32, 0.3, 0.55), V(0.55, 0.55, 0.45), [-0.12; 4], HOUSE);
            });
            let legs = [(1.36, 0.34), (1.82, 0.34), (1.36, 0.8), (1.82, 0.8)];
            b.seq(0.38, 0.60, 4, Motion::Rise, |m, i| {
                let (x, y) = legs[i];
                m.rod(V(x, y, 0.0), V(x, y, 0.6), 0.035, iron);
            });
            b.step(0.72, 0.84, Motion::Pop, |m| {
                heap(m, V(1.55, 0.57, 0.98), 0.26, 0.18, ORE);
            });
            b.sub(0.32, 0.68, |b| chimney(b, pal, 1.62, 1.5, 0.18, 1.35));
        }
    }
}
