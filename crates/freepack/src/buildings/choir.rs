//! Verdant Choir buildings and their multi-step construction.

use super::{HOUSE, Look, ORE, Role, Style, X, Y, Z, crystals, limb, ring};
use crate::buildup::{Build, Motion};
use crate::solid::{Mat, Model, Pattern, V, mat};

#[inline]
fn up(z: f32) -> V {
    V(0.0, 0.0, z)
}

#[derive(Clone, Copy)]
struct Kit {
    k: Look,
    cx: f32,
    cy: f32,
    brass: Mat,
    copper: Mat,
    steel: Mat,
    paint: Mat,
}

impl Kit {
    /// An eight-sided deck of iron plate with a kerb, bolted down at its
    /// corners, pipes running out from under it.
    fn deck(&self, b: &mut Build<'_>) {
        b.step(0.00, 0.62, Motion::Expand, |m| {
            for (g, z, tone) in [(0.0, 0.06, self.steel), (0.07, 0.085, self.k.floor)] {
                let r = self.cx * 0.94 - g;
                let n = 0.41 * r;
                m.slab(
                    V(self.cx - r, self.cy - n, 0.0),
                    V(2.0 * r, 2.0 * n, z),
                    tone,
                );
                m.slab(
                    V(self.cx - n, self.cy - r, 0.0),
                    V(2.0 * n, 2.0 * r, z),
                    tone,
                );
                for i in 0..8 {
                    // Fill the slanted corners in strips.
                    let t = (i as f32 + 0.5) / 8.0;
                    let y = n + (r - n) * t;
                    let x = r - (r - n) * t;
                    let d = (r - n) / 8.0;
                    m.slab(
                        V(self.cx - x, self.cy + y - d / 2.0, 0.0),
                        V(2.0 * x, d, z),
                        tone,
                    );
                    m.slab(
                        V(self.cx - x, self.cy - y - d / 2.0, 0.0),
                        V(2.0 * x, d, z),
                        tone,
                    );
                }
            }
        });
        b.seq(0.48, 1.00, 8, Motion::Rise, |m, i| {
            let p = V(self.cx, self.cy, 0.0)
                + V(self.cx * 0.90, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.3927);
            m.rod(p, p + up(0.12), 0.055, self.brass);
        });
    }

    /// A tube through points with collars at its bends.
    fn pipe(&self, b: &mut Build<'_>, line: &[V], r: f32, tone: Mat) {
        b.step(0.00, 0.82, Motion::Trace, |m| {
            limb(m, line, r, r, tone);
        });
        b.seq(0.12, 1.00, line.len(), Motion::Pop, |m, i| {
            m.ball(line[i], V(r * 1.45, r * 1.45, r * 1.45), self.brass);
        });
    }

    /// A riveted dome on a drum, hooped in brass, a cowl on its crown.
    fn boiler(&self, b: &mut Build<'_>, x: f32, y: f32, r: f32, h: f32, tone: Mat) {
        let c = V(x, y, 0.0);
        b.step(0.00, 0.28, Motion::Expand, |m| {
            m.rod(c, c + up(h * 0.12), r * 1.08, self.steel);
        });
        b.step(0.16, 0.56, Motion::Rise, |m| {
            m.rod(c, c + up(h * 0.52), r, tone);
        });
        b.step(0.44, 0.76, Motion::Drop(0.16), |m| {
            m.ball(c + up(h * 0.52), V(r, r, h * 0.48), tone);
        });
        b.seq(0.50, 0.78, 2, Motion::Expand, |m, i| {
            let z = [0.14, 0.50][i];
            m.rod(c + up(h * z), c + up(h * z + 0.05), r * 1.035, self.brass);
        });
        let n = (r * 7.0) as i32 + 3;
        b.seq(0.66, 0.94, n as usize, Motion::Trace, |m, i| {
            let a = i as f32 * std::f32::consts::TAU / n as f32 + 0.3;
            let rib: Vec<V> = (0..5)
                .map(|j| {
                    let b = j as f32 * 0.35;
                    c + V(r * 1.01 * b.cos(), 0.0, h * (0.52 + 0.485 * b.sin())).yaw(a)
                })
                .collect();
            limb(m, &rib, 0.030, 0.024, self.brass);
        });
        b.step(0.86, 1.00, Motion::Pop, |m| {
            m.rod(c + up(h * 0.97), c + up(h + 0.05), r * 0.22, self.brass);
        });
    }

    /// A glass vat of acid between brass caps.
    fn vat(&self, b: &mut Build<'_>, x: f32, y: f32, r: f32, h: f32) {
        let c = V(x, y, 0.05);
        b.step(0.00, 0.32, Motion::Expand, |m| {
            m.rod(c, c + up(h * 0.16), r * 1.2, self.brass);
        });
        let acid = self
            .k
            .light
            .with(Pattern::Vat(c.2 + h * 0.16, c.2 + h * 0.86));
        b.step(0.42, 0.82, Motion::Rise, |m| {
            m.rod(c + up(h * 0.16), c + up(h * 0.86), r, acid);
        });
        b.step(0.36, 0.64, Motion::Expand, |m| {
            m.rod(c + up(h * 0.47), c + up(h * 0.54), r * 1.08, self.brass);
        });
        b.seq(0.22, 0.62, 4, Motion::Rise, |m, i| {
            let q = V(r * 1.05, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.3);
            m.rod(c + q, c + q + up(h * 0.9), r * 0.10, self.brass);
        });
        b.step(0.74, 1.00, Motion::Drop(0.14), |m| {
            m.rod(c + up(h * 0.86), c + up(h * 0.94), r * 1.2, self.brass);
            m.ball(
                c + up(h * 0.94),
                V(r * 1.05, r * 1.05, h * 0.14),
                self.copper,
            );
        });
    }

    /// A lens in a deep brass socket, looking along `d`.
    fn lens(&self, b: &mut Build<'_>, c: V, d: V, r: f32) {
        b.step_at(0.00, 0.65, c, Motion::Pop, |m| {
            m.cone(c - d.times(r * 1.2), c, r * 0.9, r * 1.3, self.copper);
            m.cone(c, c + d.times(r * 0.35), r * 1.3, r * 1.2, self.brass);
        });
        b.step_at(0.55, 1.00, c, Motion::Pop, |m| {
            m.rod(c + d.times(r * 0.30), c + d.times(r * 0.37), r, self.k.dark);
            m.ball(
                c + d.times(r * 0.25),
                V(r * 0.8, r * 0.8, r * 0.8),
                self.k.light,
            );
        });
    }

    /// A bowed, jointed leg that props a machine, as on the Choir's walkers.
    fn prop(&self, b: &mut Build<'_>, foot: V, knee: V, top: V, r: f32) {
        b.step_at(0.00, 0.40, foot, Motion::Expand, |m| {
            m.cone(foot, foot + up(r * 0.9), r * 2.2, r * 1.2, self.brass);
        });
        b.step_at(0.24, 0.66, foot, Motion::Pop, |m| {
            m.cone(foot, knee, r * 0.75, r * 1.05, self.steel);
        });
        b.step_at(0.54, 0.94, knee, Motion::Pop, |m| {
            m.cone(knee, top, r * 1.35, r * 1.1, self.k.wall);
        });
        b.step_at(0.50, 0.72, knee, Motion::Pop, |m| {
            m.ball(knee, V(r * 1.6, r * 1.6, r * 1.6), self.brass);
        });
        b.step_at(0.80, 1.00, top, Motion::Pop, |m| {
            m.ball(top, V(r * 1.5, r * 1.5, r * 1.5), self.brass);
        });
    }

    /// A copper flue pipe with a brass ring and trumpet rim.
    fn flue(&self, b: &mut Build<'_>, x: f32, y: f32, z: f32, h: f32, r: f32) {
        let c = V(x, y, z);
        b.step_at(0.00, 0.70, c, Motion::Rise, |m| {
            m.rod(c, c + up(h), r, self.copper);
            m.rod(
                c + up(h * 0.5),
                c + up(h * 0.5 + 0.05),
                r * 1.25,
                self.brass,
            );
        });
        b.step_at(0.64, 1.00, c + up(h - 0.06), Motion::Pop, |m| {
            m.cone(c + up(h - 0.10), c + up(h), r * 1.1, r * 1.6, self.brass);
            m.rod(c + up(h - 0.01), c + up(h + 0.005), r * 1.2, self.k.dark);
        });
    }

    /// A round hatch of iris blades, facing `n`.
    fn iris(&self, b: &mut Build<'_>, c: V, n: V, r: f32) {
        let s = n.cross(Z).unit();
        b.step(0.00, 0.55, Motion::Trace, |m| {
            ring(m, c, (s, Z), r, r * 0.13, self.paint);
        });
        b.step_at(0.45, 0.82, c, Motion::Pop, |m| {
            m.rod(c - n.times(0.05), c, r * 0.98, self.k.dark);
            // Something glows down the throat.
            m.rod(c, c + n.times(0.008), r * 0.36, self.k.light);
        });
        b.seq(0.55, 1.00, 6, Motion::Pop, |m, i| {
            let a = i as f32 * 1.0472 + 0.2;
            let p = c + s.times(r * 0.95 * a.cos()) + up(r * 0.95 * a.sin());
            let q = c + s.times(r * 0.42 * (a + 0.9).cos()) + up(r * 0.42 * (a + 0.9).sin());
            m.rod(p, q, r * 0.05, self.steel);
        });
    }
}

/// The Verdant Choir: machines that look alive. Riveted domes of green
/// copper on bowed brass legs, retorts, organ pipes and glass vats of acid.
pub(super) fn build(b: &mut Build<'_>, role: Role, turn: f32) {
    let k = Style::Choir.look();
    let (w, h) = role.size();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let brass = mat(0.56, 0.43, 0.21).metal(0.9);
    let copper = mat(0.46, 0.25, 0.14).metal(0.8);
    let steel = mat(0.22, 0.24, 0.25).metal(0.8);
    let paint = HOUSE.with(Pattern::Hull(0.30));
    let kit = Kit {
        k,
        cx,
        cy,
        brass,
        copper,
        steel,
        paint,
    };
    let front = V(0.7071, 0.7071, 0.0);
    match role {
        Role::Yard => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The mother machine, settled on its deck: the same boiler and
            // the same petals as the walker, now folded open.
            b.sub(0.14, 0.52, |b| {
                kit.boiler(b, 1.32, 1.32, 0.90, 1.15, k.wall)
            });
            for i in 0..8 {
                let a = i as f32 * 0.7854 + 0.3;
                let c = V(1.32, 1.32, 0.0);
                let o = 0.04 * turn.sin();
                let t0 = 0.56 + 0.022 * i as f32;
                let t1 = t0 + 0.165;
                b.step(
                    t0,
                    t1,
                    Motion::Swing {
                        pivot: V(1.32, 1.32, 1.05),
                        axis: V(-a.sin(), a.cos(), 0.0),
                        from_angle: -0.85,
                    },
                    |m| {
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
                    },
                );
            }
            b.sub(0.48, 0.76, |b| kit.vat(b, 1.32, 1.32, 0.17, 1.55));
            b.sub(0.52, 0.70, |b| kit.iris(b, V(2.0, 2.0, 0.42), front, 0.40));
            b.step(0.46, 0.62, Motion::Expand, |m| {
                m.slab(V(2.02, 1.72, 0.06), V(0.62, 0.62, 0.05), k.trim);
            });
            // Workshops, vats and the crane leg that hands out what is made.
            b.sub(0.32, 0.62, |b| {
                kit.boiler(b, 0.55, 2.32, 0.36, 0.62, copper)
            });
            b.sub(0.58, 0.78, |b| kit.vat(b, 1.10, 2.55, 0.13, 0.55));
            b.sub(0.64, 0.82, |b| kit.vat(b, 1.42, 2.62, 0.13, 0.55));
            b.sub(0.36, 0.66, |b| kit.flue(b, 0.62, 0.52, 0.0, 1.75, 0.10));
            b.sub(0.42, 0.68, |b| kit.flue(b, 0.40, 0.80, 0.0, 1.45, 0.08));
            b.step(0.64, 0.66, Motion::Snap, |m| {
                m.vent(V(0.62, 0.52, 1.75), 0.8);
            });
            b.sub(0.54, 0.72, |b| {
                kit.pipe(
                    b,
                    &[V(0.55, 2.0, 0.5), V(0.45, 1.6, 0.6), V(0.62, 1.4, 0.6)],
                    0.06,
                    copper,
                );
            });
            let a = 0.35 * turn.sin() - 0.6;
            let c = V(2.52, 0.62, 0.0);
            b.step(0.68, 0.80, Motion::Rise, |m| {
                m.rod(c, c + up(0.36), 0.20, k.wall);
                m.rod(c + up(0.32), c + up(0.40), 0.23, paint);
            });
            let e = c + up(1.25) + V(0.10, 0.0, 0.0).yaw(a);
            let f = c + V(-0.62, 0.0, 0.95).yaw(a);
            b.step(0.76, 0.90, Motion::Trace, |m| {
                limb(m, &[c + up(0.4), e], 0.09, 0.08, k.wall);
                limb(m, &[e, f], 0.07, 0.05, brass);
                m.ball(e, V(0.12, 0.12, 0.12), brass);
            });
            b.step_at(0.86, 0.94, f, Motion::Pop, |m| {
                for s in [-1.0, 1.0] {
                    m.cone(f, f + V(-0.10, 0.09 * s, -0.24).yaw(a), 0.04, 0.01, steel);
                }
            });
        }
        Role::Power => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // One huge cell of acid in a brass cage between two dynamos.
            b.sub(0.28, 0.72, |b| kit.vat(b, 0.95, 0.95, 0.40, 1.45));
            b.step(0.72, 0.84, Motion::Expand, |m| {
                m.rod(V(0.95, 0.95, 1.38), V(0.95, 0.95, 1.48), 0.44, paint);
            });
            b.step(0.78, 0.90, Motion::Rise, |m| {
                m.cone(V(0.95, 0.95, 1.50), V(0.95, 0.95, 1.82), 0.10, 0.04, copper);
            });
            b.step(0.86, 0.94, Motion::Pop, |m| {
                m.ball(V(0.95, 0.95, 1.86), V(0.09, 0.09, 0.09), k.light);
            });
            for i in 0..4 {
                let a = i as f32 * 1.5708;
                let c = V(0.95, 0.95, 0.0);
                let t0 = 0.16 + 0.045 * i as f32;
                b.sub(t0, t0 + 0.205, |b| {
                    kit.prop(
                        b,
                        c + V(0.80, 0.0, 0.05).yaw(a),
                        c + V(0.78, 0.0, 0.80).yaw(a),
                        c + V(0.44, 0.0, 1.22).yaw(a),
                        0.055,
                    );
                });
            }
            for (idx, (x, y)) in [(1.52, 0.42), (0.42, 1.52)].into_iter().enumerate() {
                let base = 0.48 + 0.06 * idx as f32;
                b.step(base, base + 0.16, Motion::Rise, |m| {
                    m.rod(V(x, y, 0.05), V(x, y, 0.42), 0.21, copper);
                });
                b.seq(base + 0.08, base + 0.20, 3, Motion::Expand, |m, i| {
                    let z = [0.12, 0.22, 0.32][i];
                    m.rod(V(x, y, z), V(x, y, z + 0.04), 0.235, brass);
                });
                b.step(base + 0.14, base + 0.22, Motion::Pop, |m| {
                    m.rod(V(x, y, 0.42), V(x, y, 0.48), 0.13, paint);
                });
                b.sub(base + 0.14, base + 0.26, |b| {
                    kit.pipe(
                        b,
                        &[V(x, y, 0.52), V((x + 0.95) / 2.0, (y + 0.95) / 2.0, 0.60)],
                        0.045,
                        copper,
                    );
                });
            }
            b.step(0.64, 0.78, Motion::Rise, |m| {
                m.slab(V(1.40, 1.40, 0.05), V(0.28, 0.28, 0.24), k.wall);
            });
            b.step(0.74, 0.82, Motion::Pop, |m| {
                m.slab(V(1.44, 1.68, 0.12), V(0.20, 0.015, 0.10), k.light);
            });
            b.step(0.88, 0.90, Motion::Snap, |m| {
                m.vent(V(0.95, 0.95, 1.55), 0.9);
            });
        }
        Role::Refinery => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // Three copper retorts in a row, necks bent into one main.
            for (i, x) in [0.55, 1.20, 1.85].into_iter().enumerate() {
                let base = 0.16 + 0.09 * i as f32;
                b.step(base, base + 0.10, Motion::Rise, |m| {
                    m.cone(V(x, 0.72, 0.0), V(x, 0.72, 0.30), 0.34, 0.28, steel);
                });
                b.step(base + 0.06, base + 0.16, Motion::Pop, |m| {
                    m.ball(V(x, 0.72, 0.62), V(0.36, 0.42, 0.42), copper);
                });
                b.step(base + 0.12, base + 0.20, Motion::Trace, |m| {
                    ring(m, V(x, 0.72, 0.62), (X, Y), 0.40, 0.035, paint);
                });
                b.step(base + 0.16, base + 0.23, Motion::Rise, |m| {
                    m.cone(V(x, 0.72, 0.95), V(x, 0.80, 1.25), 0.16, 0.09, copper);
                });
                b.sub(base + 0.18, base + 0.28, |b| {
                    kit.pipe(
                        b,
                        &[V(x, 0.80, 1.25), V(x, 1.12, 1.32), V(x, 1.42, 1.02)],
                        0.075,
                        copper,
                    );
                });
                b.step(base + 0.18, base + 0.26, Motion::Pop, |m| {
                    m.slab(V(x - 0.09, 1.10, 0.10), V(0.18, 0.05, 0.13), k.light);
                });
                if i == 1 {
                    b.step(base + 0.22, base + 0.24, Motion::Snap, |m| {
                        m.vent(V(x, 0.72, 1.1), 0.7);
                    });
                }
            }
            b.sub(0.54, 0.74, |b| {
                kit.pipe(
                    b,
                    &[V(0.35, 1.45, 0.98), V(2.05, 1.45, 0.98), V(2.05, 1.45, 0.3)],
                    0.10,
                    brass,
                );
            });
            b.sub(0.50, 0.74, |b| kit.vat(b, 0.50, 1.95, 0.20, 0.85));
            b.sub(0.56, 0.78, |b| kit.vat(b, 0.98, 2.05, 0.20, 0.85));
            b.step(0.58, 0.72, Motion::Rise, |m| {
                m.slab(V(0.32, 2.38, 0.05), V(0.95, 0.30, 0.26), k.wall);
            });
            b.step(0.68, 0.78, Motion::Drop(0.08), |m| {
                m.slab(V(0.30, 2.36, 0.30), V(0.99, 0.34, 0.04), paint);
            });
            // The dock, and the trunk that empties the harvester.
            b.step(0.22, 0.40, Motion::Expand, |m| {
                m.rod(V(2.20, 2.15, 0.05), V(2.20, 2.15, 0.12), 0.56, k.trim);
                m.rod(V(2.20, 2.15, 0.10), V(2.20, 2.15, 0.13), 0.42, k.floor);
            });
            let c = V(2.62, 0.95, 0.0);
            b.step(0.58, 0.74, Motion::Rise, |m| {
                m.rod(c, c + up(0.75), 0.15, k.wall);
                m.rod(c + up(0.70), c + up(0.80), 0.18, paint);
            });
            b.sub(0.68, 0.84, |b| {
                kit.pipe(
                    b,
                    &[c + up(0.80), V(2.62, 1.20, 1.18), V(2.42, 1.72, 1.02)],
                    0.085,
                    brass,
                );
            });
            b.step(0.78, 0.88, Motion::Drop(0.14), |m| {
                m.cone(V(2.42, 1.72, 1.02), V(2.34, 1.86, 0.66), 0.08, 0.24, paint);
            });
            b.step(0.78, 0.94, Motion::Trace, |m| {
                crystals(m, V(1.45, 2.42, 0.08), 0.42, ORE, 12);
            });
        }
        Role::Barracks => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The vat house, where soldiers wait in glass.
            b.step(0.14, 0.38, Motion::Rise, |m| {
                m.slab(V(0.22, 0.28, 0.05), V(1.42, 0.72, 0.42), k.wall);
            });
            b.step(0.28, 0.48, Motion::GrowX, |m| {
                m.rod(V(0.20, 0.64, 0.45), V(1.66, 0.64, 0.45), 0.37, k.wall);
            });
            b.seq(0.38, 0.62, 4, Motion::Trace, |m, i| {
                let x = [0.20, 0.66, 1.14, 1.60][i];
                ring(m, V(x, 0.64, 0.45), (Y, Z), 0.375, 0.040, brass);
            });
            b.step(0.52, 0.68, Motion::Drop(0.12), |m| {
                m.slab(V(0.30, 0.52, 0.80), V(1.26, 0.24, 0.06), paint);
            });
            b.sub(0.58, 0.78, |b| kit.iris(b, V(1.69, 0.64, 0.36), X, 0.26));
            for (i, x) in [0.42, 0.86, 1.30].into_iter().enumerate() {
                let base = 0.44 + 0.09 * i as f32;
                b.sub(base, base + 0.18, |b| kit.vat(b, x, 1.32, 0.17, 0.80));
                // A dark shape in the light.
                b.step(base + 0.08, base + 0.16, Motion::Rise, |m| {
                    m.cone(
                        V(x + 0.10, 1.44, 0.22),
                        V(x + 0.08, 1.42, 0.50),
                        0.055,
                        0.07,
                        k.dark,
                    );
                    m.ball(V(x + 0.08, 1.43, 0.57), V(0.05, 0.05, 0.055), k.dark);
                });
                b.sub(base + 0.12, base + 0.20, |b| {
                    kit.pipe(b, &[V(x, 1.20, 0.86), V(x, 0.98, 0.74)], 0.040, copper);
                });
            }
            b.step(0.68, 0.84, Motion::GrowX, |m| {
                m.slab(V(0.20, 1.52, 0.06), V(1.34, 0.12, 0.10), paint);
            });
            b.sub(0.62, 0.88, |b| kit.flue(b, 0.32, 0.40, 0.6, 0.72, 0.07));
            b.step(0.86, 0.88, Motion::Snap, |m| {
                m.vent(V(0.32, 0.40, 1.32), 0.5);
            });
        }
        Role::Factory => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // A hall built like the louse it hatches: hoops of armour, an
            // iris for a mouth, legs along its flanks.
            b.seq(0.16, 0.56, 6, Motion::Expand, |m, i| {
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
            });
            b.sub(0.60, 0.80, |b| kit.iris(b, V(2.46, 1.5, 0.42), X, 0.60));
            b.step(0.56, 0.70, Motion::Rise, |m| {
                m.slab(V(2.42, 1.02, 0.0), V(0.08, 0.96, 0.40), k.dark);
            });
            b.step(0.56, 0.74, Motion::GrowX, |m| {
                m.slab(V(2.50, 1.04, 0.07), V(0.38, 0.92, 0.03), k.trim);
            });
            for (si, s) in [-1.0, 1.0].into_iter().enumerate() {
                for (xi, x) in [0.62, 1.32, 2.02].into_iter().enumerate() {
                    let t0 = 0.38 + 0.07 * xi as f32 + 0.035 * si as f32;
                    b.sub(t0, t0 + 0.145, |b| {
                        kit.prop(
                            b,
                            V(x, 1.5 + 1.28 * s, 0.05),
                            V(x, 1.5 + 1.18 * s, 0.72),
                            V(x, 1.5 + 0.70 * s, 0.82),
                            0.060,
                        );
                    });
                }
                let lt0 = 0.72 + 0.05 * si as f32;
                b.sub(lt0, lt0 + 0.13, |b| {
                    kit.lens(b, V(2.32, 1.5 + 0.52 * s, 1.05), V(0.94, 0.0, -0.34), 0.11);
                });
            }
            for (fi, x) in [0.55, 0.95].into_iter().enumerate() {
                let ft0 = 0.66 + 0.06 * fi as f32;
                b.sub(ft0, ft0 + 0.20, |b| kit.flue(b, x, 1.5, 1.0, 0.72, 0.09));
            }
            b.step(0.84, 0.86, Motion::Snap, |m| {
                m.vent(V(0.55, 1.5, 1.72), 0.8);
            });
            b.step(0.90, 0.92, Motion::Snap, |m| {
                m.vent(V(0.95, 1.5, 1.72), 0.6);
            });
        }
        Role::Radar => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The listening horn: a great brass trumpet on a turning post.
            b.sub(0.16, 0.48, |b| {
                kit.boiler(b, 0.58, 1.38, 0.36, 0.55, k.wall)
            });
            b.step(0.22, 0.46, Motion::Rise, |m| {
                m.cone(V(1.15, 0.80, 0.0), V(1.15, 0.80, 0.95), 0.32, 0.15, k.wall);
            });
            b.step(0.34, 0.48, Motion::Expand, |m| {
                m.rod(V(1.15, 0.80, 0.42), V(1.15, 0.80, 0.52), 0.28, paint);
            });
            b.step(0.42, 0.54, Motion::Expand, |m| {
                m.rod(V(1.15, 0.80, 0.93), V(1.15, 0.80, 1.02), 0.20, brass);
            });
            let d = V(0.62, 0.42, 0.42).yaw(turn).unit();
            let c = V(1.15, 0.80, 1.20);
            let p = |t: f32| c + d.times(t);
            let side = d.cross(Z).unit();
            let over = side.cross(d).unit();
            b.step(
                0.54,
                0.82,
                Motion::Swing {
                    pivot: c,
                    axis: side,
                    from_angle: -0.95,
                },
                |m| {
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
                    m.cone(p(0.60), p(0.695), 0.16, 0.56, k.dark);
                },
            );
            b.step(0.81, 0.92, Motion::Trace, |m| {
                ring(m, p(0.69), (side, over), 0.61, 0.045, paint);
            });
            b.step(0.85, 0.94, Motion::Pop, |m| {
                m.ball(p(0.62), V(0.12, 0.12, 0.12), k.light);
            });
            b.sub(0.48, 0.66, |b| {
                kit.pipe(b, &[V(0.70, 1.25, 0.50), V(1.0, 0.95, 0.60)], 0.05, copper);
            });
            b.sub(0.36, 0.64, |b| kit.vat(b, 1.52, 1.48, 0.12, 0.50));
        }
        Role::Lab => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // A sphere of glass around a great induction coil.
            b.step(0.14, 0.36, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.0), V(1.0, 1.0, 0.42), 0.74, 0.56, k.wall);
            });
            b.step(0.30, 0.42, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 0.36), V(1.0, 1.0, 0.46), 0.62, paint);
            });
            let c = V(1.0, 1.0, 0.98);
            b.step_at(0.40, 0.64, V(1.0, 1.0, 0.46), Motion::Pop, |m| {
                m.ball(c, V(0.52, 0.52, 0.54), mat(0.05, 0.12, 0.09).metal(1.0));
            });
            // The coil shows through as bright turns on the dark.
            b.seq(0.50, 0.74, 5, Motion::Trace, |m, i| {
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
            });
            b.seq(0.60, 0.86, 6, Motion::Trace, |m, i| {
                let a = i as f32 * 1.0472 + 0.2;
                let rib: Vec<V> = (0..8)
                    .map(|j| {
                        let b = -0.95 + j as f32 * 0.36;
                        c + V(0.57 * b.cos(), 0.0, 0.59 * b.sin()).yaw(a)
                    })
                    .collect();
                limb(m, &rib, 0.034, 0.034, brass);
            });
            b.step(0.78, 0.86, Motion::Expand, |m| {
                m.rod(c + up(0.52), c + up(0.66), 0.18, brass);
            });
            b.step(0.82, 0.91, Motion::Rise, |m| {
                m.cone(c + up(0.66), c + up(1.0), 0.07, 0.03, copper);
            });
            b.step(0.88, 0.94, Motion::Pop, |m| {
                m.ball(c + up(1.02), V(0.10, 0.10, 0.10), k.light);
            });
            b.seq(0.28, 0.58, 3, Motion::Rise, |m, i| {
                let (x, y) = [(0.34, 1.62), (1.62, 0.34), (1.62, 1.62)][i];
                m.rod(V(x, y, 0.05), V(x, y, 0.55), 0.10, copper);
                for z in [0.18, 0.30, 0.42] {
                    m.rod(V(x, y, z), V(x, y, z + 0.05), 0.145, brass);
                }
                m.ball(V(x, y, 0.62), V(0.08, 0.08, 0.08), k.light);
            });
        }
        Role::Pad => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            b.step(0.16, 0.36, Motion::Expand, |m| {
                m.rod(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.18), 0.74, k.wall);
                m.rod(V(1.0, 1.0, 0.17), V(1.0, 1.0, 0.195), 0.62, k.trim);
            });
            b.step(0.28, 0.42, Motion::Trace, |m| {
                ring(m, V(1.0, 1.0, 0.19), (X, Y), 0.72, 0.045, paint);
            });
            b.step(0.32, 0.44, Motion::Trace, |m| {
                ring(m, V(1.0, 1.0, 0.195), (X, Y), 0.36, 0.022, brass);
            });
            b.seq(0.38, 0.64, 4, Motion::Pop, |m, i| {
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
            });
            b.step(0.56, 0.66, Motion::Pop, |m| {
                m.rod(V(1.0, 1.0, 0.19), V(1.0, 1.0, 0.21), 0.10, k.light);
            });
            // A watching eye on a bent mast, and the acid pumps.
            b.step(0.44, 0.68, Motion::Trace, |m| {
                limb(
                    m,
                    &[V(0.28, 0.34, 0.0), V(0.18, 0.24, 0.62), V(0.34, 0.40, 1.02)],
                    0.07,
                    0.05,
                    k.wall,
                );
            });
            b.sub(0.62, 0.78, |b| {
                kit.lens(b, V(0.42, 0.48, 1.04), V(0.60, 0.60, -0.53).unit(), 0.13);
            });
            // Tall vats at two corners feed it through bowed mains.
            for (idx, (x, y)) in [(1.72f32, 0.30f32), (0.30, 1.72)].into_iter().enumerate() {
                let base = 0.52 + 0.08 * idx as f32;
                b.sub(base, base + 0.20, |b| kit.vat(b, x, y, 0.15, 0.72));
                let (i, j) = if x > y { (-1.0, 0.0) } else { (0.0, -1.0) };
                b.step(base + 0.14, base + 0.32, Motion::Trace, |m| {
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
                });
            }
        }
        Role::Dock => {
            // Caissons in a horseshoe, joined by mains; jointed arms over
            // the slip.
            b.seq(0.00, 0.38, 11, Motion::Rise, |m, i| {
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
            });
            b.sub(0.26, 0.58, |b| {
                kit.boiler(b, 0.72, 0.72, 0.52, 0.95, copper)
            });
            b.step(0.46, 0.58, Motion::Expand, |m| {
                m.rod(V(0.72, 0.72, 0.22), V(0.72, 0.72, 0.34), 0.55, paint);
            });
            b.sub(0.54, 0.68, |b| {
                kit.lens(b, V(1.02, 1.02, 0.62), front, 0.15);
            });
            b.sub(0.48, 0.74, |b| kit.flue(b, 0.40, 1.42, 0.15, 1.05, 0.08));
            b.step(0.72, 0.74, Motion::Snap, |m| {
                m.vent(V(0.40, 1.42, 1.2), 0.6);
            });
            for (idx, (x, y, a)) in [(2.45, 0.78, 2.6f32), (0.78, 2.45, -1.0)]
                .into_iter()
                .enumerate()
            {
                let base = 0.56 + 0.07 * idx as f32;
                let c = V(x, y, 0.18);
                b.step(base, base + 0.10, Motion::Rise, |m| {
                    m.rod(c, c + up(0.24), 0.17, paint);
                });
                let e = c + V(0.05, 0.0, 0.95).yaw(a);
                let f = c + V(0.72, 0.0, 0.88 + 0.06 * turn.sin()).yaw(a);
                b.step(base + 0.08, base + 0.23, Motion::Trace, |m| {
                    limb(m, &[c + up(0.2), e], 0.10, 0.08, k.wall);
                    limb(m, &[e, f], 0.075, 0.05, brass);
                    m.ball(e, V(0.13, 0.13, 0.13), brass);
                    m.rod(
                        c + V(0.12, 0.0, 0.35).yaw(a),
                        c + V(0.38, 0.0, 0.88).yaw(a),
                        0.026,
                        steel,
                    );
                });
                b.step_at(base + 0.21, base + 0.29, f, Motion::Pop, |m| {
                    for s in [-1.0, 1.0] {
                        m.cone(f, f + V(0.04, 0.10 * s, -0.28).yaw(a), 0.045, 0.010, steel);
                    }
                });
            }
            b.sub(0.52, 0.76, |b| kit.vat(b, 1.70, 0.42, 0.13, 0.55));
        }
        Role::Depot => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The mending frame: a pit of tools under a spider's body.
            b.step(0.16, 0.32, Motion::Expand, |m| {
                m.rod(V(1.5, 1.5, 0.06), V(1.5, 1.5, 0.13), 0.86, k.wall);
                m.rod(V(1.5, 1.5, 0.12), V(1.5, 1.5, 0.15), 0.74, k.trim);
            });
            b.step(0.26, 0.38, Motion::Trace, |m| {
                ring(m, V(1.5, 1.5, 0.14), (X, Y), 0.82, 0.045, paint);
                ring(m, V(1.5, 1.5, 0.15), (X, Y), 0.45, 0.022, brass);
            });
            let c = V(0.92, 0.92, 1.50);
            for (i, (x, y, kx, ky)) in [
                (0.30, 1.75, 0.22, 1.40),
                (1.75, 0.30, 1.40, 0.22),
                (0.30, 0.30, 0.30, 0.30),
            ]
            .into_iter()
            .enumerate()
            {
                let t0 = 0.26 + 0.07 * i as f32;
                b.sub(t0, t0 + 0.20, |b| {
                    kit.prop(b, V(x, y, 0.05), V(kx, ky, 1.42), c, 0.085);
                });
            }
            b.step(0.52, 0.68, Motion::Drop(0.16), |m| {
                m.ball(c, V(0.34, 0.34, 0.22), k.wall);
                m.ball(c + up(0.10), V(0.24, 0.24, 0.20), paint);
            });
            b.sub(0.62, 0.74, |b| {
                kit.lens(b, c + V(0.18, 0.18, -0.10), V(0.6, 0.6, -0.53).unit(), 0.11);
            });
            b.seq(0.66, 0.92, 4, Motion::Trace, |m, i| {
                let a = 0.785 + (i as f32 - 1.5) * 0.55 + 0.12 * (turn + i as f32).sin();
                let e = c + V(0.58, 0.0, -0.10).yaw(a);
                let f = c + V(0.80, 0.0, -0.72).yaw(a);
                limb(m, &[c + V(0.20, 0.0, -0.04).yaw(a), e], 0.055, 0.045, brass);
                limb(m, &[e, f], 0.045, 0.022, steel);
                m.ball(e, V(0.075, 0.075, 0.075), brass);
                m.ball(f, V(0.045, 0.045, 0.045), k.light);
            });
            b.sub(0.58, 0.80, |b| kit.vat(b, 2.45, 0.75, 0.14, 0.60));
            b.sub(0.64, 0.84, |b| kit.vat(b, 0.75, 2.45, 0.14, 0.60));
            b.step(0.72, 0.86, Motion::Rise, |m| {
                m.slab(V(2.25, 2.25, 0.05), V(0.30, 0.30, 0.22), copper);
            });
        }
        Role::Gun | Role::Flak => {
            let base_end = if role == Role::Gun { 0.28 } else { 0.26 };
            b.step(0.00, base_end, Motion::Expand, |m| {
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.10), 0.46, 0.42, steel);
            });
            if role == Role::Gun {
                b.step(0.22, 0.54, Motion::Rise, |m| {
                    m.cone(V(0.5, 0.5, 0.08), V(0.5, 0.5, 0.36), 0.36, 0.24, k.wall);
                });
                b.step(0.40, 0.58, Motion::Trace, |m| {
                    ring(m, V(0.5, 0.5, 0.13), (X, Y), 0.35, 0.045, paint);
                });
                b.step(0.70, 0.90, Motion::Drop(0.10), |m| {
                    m.rod(V(0.5, 0.5, 0.33), V(0.5, 0.5, 0.41), 0.25, brass);
                });
                b.seq(0.48, 0.78, 6, Motion::Trace, |m, i| {
                    let a = i as f32 * 1.0472 + 0.4;
                    let c = V(0.5, 0.5, 0.0);
                    m.rod(
                        c + V(0.40, 0.0, 0.08).yaw(a),
                        c + V(0.26, 0.0, 0.34).yaw(a),
                        0.032,
                        brass,
                    );
                });
            } else {
                for i in 0..3 {
                    let a = i as f32 * 2.0944 + 0.785;
                    let c = V(0.5, 0.5, 0.0);
                    let lt0 = 0.20 + 0.08 * i as f32;
                    b.sub(lt0, lt0 + 0.20, |b| {
                        kit.prop(
                            b,
                            c + V(0.42, 0.0, 0.06).yaw(a),
                            c + V(0.38, 0.0, 0.32).yaw(a),
                            c + V(0.10, 0.0, 0.36).yaw(a),
                            0.045,
                        );
                    });
                    let vt0 = 0.46 + 0.07 * i as f32;
                    b.sub(vt0, vt0 + 0.18, |b| {
                        kit.vat(
                            b,
                            0.5 + 0.30 * (a + 1.047).cos(),
                            0.5 + 0.30 * (a + 1.047).sin(),
                            0.075,
                            0.30,
                        );
                    });
                }
                b.step(0.70, 0.90, Motion::Drop(0.10), |m| {
                    m.rod(V(0.5, 0.5, 0.26), V(0.5, 0.5, 0.40), 0.17, paint);
                });
            }
        }
        Role::Heavy => {
            // A coil that sings: copper turns up a tapering post, a caged
            // cell at the top.
            b.step(0.00, 0.24, Motion::Expand, |m| {
                m.cone(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.18), 0.45, 0.36, steel);
            });
            b.step(0.18, 0.56, Motion::Rise, |m| {
                m.cone(V(0.5, 0.5, 0.16), V(0.5, 0.5, 1.15), 0.24, 0.12, k.wall);
            });
            b.seq(0.44, 0.76, 4, Motion::Trace, |m, i| {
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
            });
            b.seq(0.68, 0.88, 3, Motion::Trace, |m, i| {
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
            });
            b.step(0.62, 0.74, Motion::Expand, |m| {
                m.rod(V(0.5, 0.5, 1.12), V(0.5, 0.5, 1.18), 0.19, brass);
            });
            b.step(0.78, 0.94, Motion::Pop, |m| {
                m.ball(V(0.5, 0.5, 1.36), V(0.16, 0.16, 0.19), k.light);
            });
        }
        Role::Strike => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The great organ: a fan of brass pipes that breathe poison.
            b.step(0.14, 0.32, Motion::Rise, |m| {
                m.slab(V(0.30, 0.30, 0.05), V(1.40, 1.40, 0.30), k.wall);
            });
            b.step(0.26, 0.38, Motion::Expand, |m| {
                m.slab(V(0.26, 0.26, 0.32), V(1.48, 1.48, 0.06), paint);
            });
            b.step(0.30, 0.42, Motion::Rise, |m| {
                m.taper(V(0.42, 0.42, 0.38), V(1.05, 1.05, 0.24), [0.06; 4], k.wall);
            });
            for i in 0..9 {
                let dist = (i as isize - 4).unsigned_abs() as f32;
                let t0 = 0.34 + 0.065 * dist;
                b.step(t0, t0 + 0.18, Motion::Rise, |m| {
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
                });
            }
            // A shorter rank before it, the bellows and the vats.
            b.seq(0.58, 0.84, 6, Motion::Rise, |m, i| {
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
            });
            b.sub(0.72, 0.88, |b| {
                kit.lens(b, V(1.42, 1.42, 0.46), front, 0.12);
            });
            b.sub(0.64, 0.86, |b| kit.vat(b, 1.72, 0.78, 0.12, 0.55));
            b.sub(0.70, 0.92, |b| kit.vat(b, 0.78, 1.72, 0.12, 0.55));
        }
        Role::Support => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // The bell whose voice carries armies: hung in a brass hoop.
            b.seq(0.14, 0.42, 2, Motion::Rise, |m, i| {
                let (x, y) = [(0.38, 1.62), (1.62, 0.38)][i];
                m.taper(
                    V(x - 0.22, y - 0.22, 0.05),
                    V(0.44, 0.44, 0.42),
                    [0.08; 4],
                    k.wall,
                );
                m.slab(V(x - 0.18, y - 0.18, 0.34), V(0.36, 0.36, 0.06), paint);
            });
            let u = V(0.7071, -0.7071, 0.0);
            b.step(0.36, 0.70, Motion::Trace, |m| {
                ring(m, V(1.0, 1.0, 1.0), (u, Z), 0.86, 0.075, brass);
            });
            let a = 0.16 * turn.sin();
            let d = V(0.7071 * a.sin(), 0.7071 * a.sin(), -a.cos());
            let top = V(1.0, 1.0, 1.66);
            let p = |t: f32| top + d.times(t);
            b.step(
                0.62,
                0.88,
                Motion::Swing {
                    pivot: V(1.0, 1.0, 1.84),
                    axis: u,
                    from_angle: 0.45,
                },
                |m| {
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
                },
            );
            b.step(0.84, 0.94, Motion::Pop, |m| {
                m.ball(p(0.90), V(0.15, 0.15, 0.15), k.light);
            });
            b.step(0.18, 0.42, Motion::Rise, |m| {
                m.cone(V(1.0, 1.0, 0.05), V(1.0, 1.0, 0.28), 0.42, 0.30, k.wall);
            });
            b.step(0.74, 0.88, Motion::Pop, |m| {
                m.rod(V(1.0, 1.0, 0.27), V(1.0, 1.0, 0.30), 0.22, k.light);
            });
            b.sub(0.74, 0.94, |b| kit.vat(b, 1.60, 1.60, 0.12, 0.48));
        }
        Role::Mint => {
            b.sub(0.00, 0.18, |b| kit.deck(b));
            // Ore grown in glass under heat lamps.
            b.step(0.14, 0.38, Motion::Rise, |m| {
                m.rod(V(0.82, 0.82, 0.05), V(0.82, 0.82, 0.34), 0.56, k.wall);
            });
            b.step(0.30, 0.44, Motion::Expand, |m| {
                m.rod(V(0.82, 0.82, 0.26), V(0.82, 0.82, 0.36), 0.60, paint);
            });
            b.step(0.56, 0.88, Motion::Trace, |m| {
                crystals(m, V(0.82, 0.82, 0.34), 0.72, ORE, 21);
            });
            b.seq(0.36, 0.68, 4, Motion::Trace, |m, i| {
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
            });
            b.step(0.60, 0.78, Motion::Drop(0.16), |m| {
                m.cone(V(0.82, 0.82, 1.22), V(0.82, 0.82, 1.40), 0.34, 0.12, copper);
                m.rod(V(0.82, 0.82, 1.20), V(0.82, 0.82, 1.225), 0.28, k.light);
            });
            b.sub(0.50, 0.76, |b| kit.vat(b, 1.62, 0.55, 0.15, 0.80));
            b.sub(0.58, 0.82, |b| kit.vat(b, 0.55, 1.62, 0.15, 0.80));
            b.step(0.64, 0.80, Motion::Rise, |m| {
                m.taper(V(1.38, 1.38, 0.05), V(0.36, 0.36, 0.26), [-0.05; 4], steel);
            });
            b.step(0.76, 0.88, Motion::Pop, |m| {
                m.ball(V(1.56, 1.56, 0.30), V(0.17, 0.17, 0.10), ORE);
            });
            b.sub(0.76, 0.92, |b| {
                kit.pipe(b, &[V(1.20, 1.20, 0.22), V(1.42, 1.42, 0.20)], 0.05, copper);
            });
        }
    }
}
