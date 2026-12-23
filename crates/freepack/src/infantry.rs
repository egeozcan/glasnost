//! The infantry: posed figures drawn from eight sides.
//!
//! A figure is built with x forward, y left and z up, its feet at the
//! origin and one unit tall, then scaled to the map.

use crate::buildings::limb;
use crate::solid::{HOUSE, Lens, Mat, Model, Picture, V, glow, mat};
use crate::sprite;

const WHITE: Mat = mat(0.80, 0.84, 0.90);
const PALE: Mat = mat(0.62, 0.68, 0.74);
const GLASS: Mat = mat(0.14, 0.38, 0.56);
const CYAN: Mat = glow(0.35, 1.0, 0.95);
/// The Compact's undersuit.
const NAVY: Mat = mat(0.16, 0.26, 0.40);
const GOLD: Mat = mat(0.95, 0.76, 0.26);
const COAT: Mat = mat(0.50, 0.33, 0.20);
const SOOT: Mat = mat(0.17, 0.16, 0.16);
const STEEL: Mat = mat(0.46, 0.47, 0.50);
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const SAFETY: Mat = mat(0.98, 0.78, 0.12);
const SKIN: Mat = mat(0.78, 0.56, 0.42);
const ROBE: Mat = mat(0.34, 0.20, 0.52);
const OCHRE: Mat = mat(0.80, 0.58, 0.20);
const TAN: Mat = mat(0.74, 0.55, 0.34);
const BONE: Mat = mat(0.80, 0.72, 0.53);
const LEAF: Mat = mat(0.26, 0.55, 0.26);
const SAP: Mat = glow(0.45, 1.0, 0.30);

/// What the arms do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Arms {
    /// Hold the weapon across the body.
    Carry,
    /// Point it ahead, thrown back by the given recoil.
    Aim(f32),
    /// Raise both arms, waving with the given phase.
    Up(f32),
}

/// A pose.
#[derive(Clone, Copy, Debug)]
struct Pose {
    /// Pitch of the whole body: 0 upright, positive forward.
    pitch: f32,
    /// Leg swing.
    stride: f32,
    /// Knee bend that lowers the body.
    crouch: f32,
    /// Turn of the upper body.
    twist: f32,
    /// Height above the ground.
    lift: f32,
    arms: Arms,
    /// The muzzle flash is lit.
    flash: bool,
}

const STAND: Pose = Pose {
    pitch: 0.0,
    stride: 0.0,
    crouch: 0.0,
    twist: 0.0,
    lift: 0.0,
    arms: Arms::Carry,
    flash: false,
};

/// Builds a figure through a pose's transform.
struct Rig<'a> {
    m: &'a mut Model,
    pose: Pose,
    /// How broad the figure is; 1 is an ordinary build.
    girth: f32,
    /// How far the shoulders and head hang forward.
    stoop: f32,
}

impl Rig<'_> {
    /// A body point: bent at the knees, twisted, then pitched on the feet.
    fn p(&self, v: V) -> V {
        let k = 1.0 - 0.28 * self.pose.crouch;
        let over = (v.2 - 0.46).max(0.0);
        let mut q = V(
            v.0 + self.stoop * over,
            v.1 * self.girth,
            (v.2 - 0.5 * self.stoop * self.stoop * over) * k,
        );
        if v.2 > 0.45 {
            q = q.yaw(self.pose.twist);
        }
        let (s, c) = self.pose.pitch.sin_cos();
        // Lying down, the body rests on the ground around its middle.
        let back = V(-0.45 * s, 0.0, 0.10 * s.abs() + self.pose.lift);
        V(q.0 * c + q.2 * s, q.1, q.2 * c - q.0 * s) + back
    }

    fn rod(&mut self, a: V, b: V, r: f32, m: Mat) {
        let (a, b) = (self.p(a), self.p(b));
        self.m.rod(a, b, r * self.girth, m);
    }

    fn cone(&mut self, a: V, b: V, r0: f32, r1: f32, m: Mat) {
        let (a, b) = (self.p(a), self.p(b));
        self.m.cone(a, b, r0 * self.girth, r1 * self.girth, m);
    }

    fn ball(&mut self, c: V, r: f32, m: Mat) {
        let c = self.p(c);
        let r = r * self.girth;
        self.m.ball(c, V(r, r, r), m);
    }

    fn limb(&mut self, points: &[V], r0: f32, r1: f32, m: Mat) {
        let points: Vec<V> = points.iter().map(|&v| self.p(v)).collect();
        limb(self.m, &points, r0 * self.girth, r1 * self.girth, m);
    }

    /// Two legs in trousers `m` and boots `b`.
    fn legs(&mut self, r: f32, m: Mat, b: Mat) {
        for s in [-1.0, 1.0] {
            let u = self.pose.stride * s;
            let hip = V(0.0, 0.085 * s, 0.46);
            let knee = V(u * 0.20 + 0.05, 0.095 * s, 0.25);
            let foot = V(u * 0.33, 0.095 * s, 0.05 + 0.08 * (-u).max(0.0));
            self.limb(&[hip, knee, foot], r, r * 0.8, m);
            self.limb(&[foot, foot + V(0.08, 0.0, -0.01)], r * 0.95, r * 0.8, b);
        }
    }

    /// Arms in sleeves `m`; returns the hands' points, right and left.
    fn arms(&mut self, r: f32, m: Mat, hand: Mat) -> (V, V) {
        let (sr, sl) = (V(0.0, -0.18, 0.74), V(0.0, 0.18, 0.74));
        let (hr, hl) = match self.pose.arms {
            Arms::Carry => {
                let u = 0.07 * self.pose.stride;
                (V(0.13 + u, -0.14, 0.50), V(0.20 + u, 0.08 + 0.5 * u, 0.58))
            }
            Arms::Aim(k) => (V(0.14 - k, -0.10, 0.70), V(0.32 - k, 0.02, 0.71)),
            Arms::Up(t) => (
                V(0.04, -0.24 - 0.05 * t, 1.10),
                V(0.04, 0.24 - 0.05 * t, 1.10),
            ),
        };
        for (s, h, side) in [(sr, hr, -1.0), (sl, hl, 1.0)] {
            let elbow = (s + h).times(0.5) + V(-0.03, 0.06 * side, -0.05);
            self.limb(&[s, elbow, h], r, r * 0.85, m);
            self.ball(h, r * 1.05, hand);
        }
        (hr, hl)
    }

    /// The direction the weapon points.
    fn aim(&self) -> V {
        match self.pose.arms {
            Arms::Carry => V(0.72, 0.55, 0.28).unit(),
            Arms::Aim(_) => V(1.0, 0.0, 0.0),
            Arms::Up(_) => V(0.15, 0.25, 1.0).unit(),
        }
    }

    fn flash(&mut self, at: V, d: V, m: Mat) {
        if self.pose.flash {
            self.ball(at + d.times(0.07), 0.075, m);
            self.cone(at + d.times(0.05), at + d.times(0.30), 0.06, 0.01, m);
        }
    }
}

/// Every infantry type of the pack.
pub const IDS: [&str; 18] = [
    "MEWARD", "MEARC", "MEWRIGHT", "MEAEGIS", "MEAUREL", //
    "KISTOKE", "KIBOIL", "KIFITTER", "KIBURN", "KIFOREM", //
    "VCACOLY", "VCSPIT", "VCGRAFT", "VCHOUND", "VCCANTOR", //
    "CVMAN", "CVWOMAN", "CVWORK",
];

fn figure(id: &str, pose: Pose) -> Model {
    let mut model = Model::new();
    if id == "VCHOUND" {
        hound(&mut model, pose);
        return model;
    }
    let mut g = Rig {
        m: &mut model,
        pose,
        // Slim Compact, broad Combine, bent Choir.
        girth: match &id[..2] {
            "ME" => 0.95,
            "KI" => 1.13,
            _ => 1.0,
        },
        stoop: match id {
            "VCSPIT" => 0.55,
            "VCACOLY" | "VCGRAFT" => 0.30,
            _ => 0.0,
        },
    };
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    // A round Compact helmet with its glowing visor.
    let helmet = |g: &mut Rig<'_>, m: Mat| {
        g.ball(v(0.0, 0.0, 0.96), 0.145, m);
        g.limb(
            &[
                v(0.11, -0.07, 0.95),
                v(0.135, 0.0, 0.95),
                v(0.11, 0.07, 0.95),
            ],
            0.04,
            0.04,
            CYAN,
        );
    };
    let hard_hat = |g: &mut Rig<'_>, m: Mat| {
        g.ball(v(0.01, 0.0, 0.91), 0.105, SKIN);
        g.cone(v(-0.01, 0.0, 0.95), v(-0.01, 0.0, 1.06), 0.13, 0.085, m);
        g.cone(v(0.015, 0.0, 0.935), v(0.015, 0.0, 0.96), 0.175, 0.16, m);
    };
    // A skirt to the ground instead of legs.
    let robe = |g: &mut Rig<'_>, m: Mat| {
        let u = g.pose.stride;
        g.cone(v(0.0, 0.0, 0.56), v(0.0, 0.0, 0.03), 0.12, 0.22, m);
        for s in [-1.0, 1.0] {
            g.ball(v(0.10 * u * s + 0.12, 0.08 * s, 0.05), 0.065, BONE);
        }
    };
    let d = g.aim();
    match id {
        "MEWARD" => {
            g.legs(0.070, NAVY, WHITE);
            g.rod(v(0.0, 0.0, 0.43), v(0.0, 0.0, 0.48), 0.135, NAVY);
            g.cone(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.80), 0.125, 0.165, HOUSE);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.19 * s, 0.79), 0.085, WHITE);
            }
            helmet(&mut g, WHITE);
            // A small sun disc between the shoulders.
            g.rod(v(-0.17, 0.0, 0.66), v(-0.21, 0.0, 0.66), 0.115, WHITE);
            g.rod(v(-0.20, 0.0, 0.66), v(-0.225, 0.0, 0.66), 0.075, CYAN);
            let (r, _) = g.arms(0.055, WHITE, NAVY);
            let e = r + d.times(0.50);
            g.rod(r - d.times(0.14), e, 0.035, WHITE);
            g.rod(r - d.times(0.16), r + d.times(0.10), 0.055, NAVY);
            g.ball(e, 0.045, CYAN);
            g.flash(e, d, CYAN);
        }
        "MEARC" => {
            g.legs(0.085, NAVY, WHITE);
            g.rod(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.47), 0.15, NAVY);
            // A power pack on the back and heavy shoulders carry the tube.
            g.rod(v(-0.20, 0.0, 0.50), v(-0.20, 0.0, 0.82), 0.12, NAVY);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.22 * s, 0.80), 0.105, HOUSE);
            }
            g.cone(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.80), 0.13, 0.17, WHITE);
            g.rod(v(0.0, 0.0, 0.56), v(0.0, 0.0, 0.66), 0.155, HOUSE);
            helmet(&mut g, HOUSE);
            g.arms(0.065, WHITE, NAVY);
            // A long tube over the shoulder.
            let up = if matches!(pose.arms, Arms::Aim(_)) {
                0.24
            } else {
                0.62
            };
            let d = v(1.0, 0.0, up).unit();
            let c = v(0.0, -0.21, 0.94);
            g.rod(c - d.times(0.42), c + d.times(0.52), 0.095, WHITE);
            g.rod(c + d.times(0.36), c + d.times(0.46), 0.115, HOUSE);
            g.rod(c + d.times(0.50), c + d.times(0.54), 0.065, CYAN);
            g.flash(c + d.times(0.52), d, CYAN);
        }
        "MEWRIGHT" => {
            g.legs(0.065, WHITE, NAVY);
            g.rod(v(0.0, 0.0, 0.43), v(0.0, 0.0, 0.48), 0.13, NAVY);
            g.cone(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.80), 0.12, 0.155, GOLD);
            g.rod(v(0.0, 0.0, 0.68), v(0.0, 0.0, 0.76), 0.16, HOUSE);
            helmet(&mut g, GOLD);
            g.ball(v(-0.19, 0.0, 0.70), 0.15, GLASS);
            let (r, _) = g.arms(0.055, WHITE, PALE);
            // A mending hoop.
            for i in 0..10 {
                let a = i as f32 * 0.6283;
                let o = v(0.13, 0.13 * a.cos(), 0.13 * a.sin() - 0.02);
                g.ball(r + o, 0.035, CYAN);
            }
        }
        "MEAEGIS" => {
            g.legs(0.095, NAVY, WHITE);
            g.rod(v(0.0, 0.0, 0.41), v(0.0, 0.0, 0.47), 0.18, NAVY);
            g.cone(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.82), 0.17, 0.22, WHITE);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.25 * s, 0.82), 0.12, HOUSE);
            }
            helmet(&mut g, WHITE);
            let (r, l) = g.arms(0.075, WHITE, PALE);
            // A tall glass shield before the body.
            let c = l + v(0.13, 0.10, -0.10);
            for (dz, w) in [
                (-0.36, 0.13),
                (-0.18, 0.18),
                (0.0, 0.20),
                (0.18, 0.18),
                (0.36, 0.13),
            ] {
                g.rod(
                    c + v(0.0, -w, dz),
                    c + v(0.0, w, dz),
                    0.095,
                    mat(0.24, 0.58, 0.74),
                );
                for s in [-1.0, 1.0] {
                    g.ball(c + v(0.0, s * (w + 0.05), dz), 0.065, CYAN);
                }
            }
            g.rod(
                c + v(0.05, 0.0, -0.40),
                c + v(0.05, 0.0, 0.40),
                0.085,
                HOUSE,
            );
            let e = r + d.times(0.34);
            g.rod(r, e, 0.06, PALE);
            g.ball(e, 0.06, CYAN);
            g.flash(e, d, CYAN);
        }
        "MEAUREL" => {
            // The champion: a cape, a glaive and a halo.
            g.legs(0.070, WHITE, GOLD);
            g.cone(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.82), 0.115, 0.16, GOLD);
            g.cone(
                v(-0.11, 0.0, 0.84),
                v(-0.25 - 0.05 * pose.stride.abs(), 0.0, 0.12),
                0.14,
                0.24,
                HOUSE,
            );
            g.ball(v(0.02, 0.0, 0.95), 0.12, SKIN);
            g.ball(v(-0.03, 0.0, 0.99), 0.135, WHITE);
            for i in 0..14 {
                let a = i as f32 * 0.4488;
                g.ball(v(-0.07, 0.24 * a.cos(), 1.06 + 0.24 * a.sin()), 0.045, CYAN);
            }
            let (r, _) = g.arms(0.055, WHITE, GOLD);
            let e = r + d.times(0.62);
            g.rod(r - d.times(0.40), e, 0.032, GOLD);
            g.cone(e, e + d.times(0.28), 0.09, 0.01, CYAN);
            g.flash(e + d.times(0.2), d, CYAN);
        }
        "KISTOKE" => {
            g.legs(0.080, COAT, SOOT);
            g.cone(v(0.0, 0.0, 0.32), v(0.0, 0.0, 0.80), 0.185, 0.165, TAN);
            g.rod(v(0.0, 0.0, 0.50), v(0.0, 0.0, 0.56), 0.187, SOOT);
            hard_hat(&mut g, HOUSE);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.18 * s, 0.79), 0.075, HOUSE);
            }
            let (r, _) = g.arms(0.065, TAN, SOOT);
            let e = r + d.times(0.44);
            g.rod(r - d.times(0.22), r, 0.05, COAT);
            g.rod(r, e, 0.048, SOOT);
            g.flash(e, d, EMBER);
        }
        "KIBOIL" => {
            // A pale leather suit under the iron.
            const HIDE: Mat = mat(0.58, 0.54, 0.47);
            g.legs(0.085, HIDE, SOOT);
            g.cone(v(0.0, 0.0, 0.38), v(0.0, 0.0, 0.80), 0.18, 0.17, HIDE);
            g.rod(v(0.02, 0.0, 0.66), v(0.02, 0.0, 0.76), 0.175, STEEL);
            g.rod(v(0.0, 0.0, 0.52), v(0.0, 0.0, 0.62), 0.19, HOUSE);
            hard_hat(&mut g, STEEL);
            g.arms(0.070, HIDE, SOOT);
            // A stovepipe as long as a man on the shoulder, a finned rocket
            // showing at its mouth.
            let up = if matches!(pose.arms, Arms::Aim(_)) {
                0.22
            } else {
                0.60
            };
            let d = v(1.0, 0.0, up).unit();
            let c = v(-0.02, -0.21, 0.92);
            g.rod(c - d.times(0.50), c + d.times(0.46), 0.105, SOOT);
            for k in [-0.44, -0.10, 0.40] {
                g.rod(c + d.times(k), c + d.times(k + 0.06), 0.125, STEEL);
            }
            g.rod(c + d.times(0.10), c + d.times(0.24), 0.12, HOUSE);
            g.cone(c + d.times(0.44), c + d.times(0.72), 0.095, 0.01, HOUSE);
            if g.pose.flash && g.pose.pitch.abs() < 0.5 {
                for i in 1..4 {
                    let k = i as f32;
                    g.ball(c - d.times(0.45 + 0.13 * k), 0.06 + 0.03 * k, SAFETY_FIRE);
                }
            }
            g.flash(c + d.times(0.66), d, EMBER);
        }
        "KIFITTER" => {
            g.legs(0.075, mat(0.24, 0.32, 0.45), SOOT);
            g.cone(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.80), 0.155, 0.16, SAFETY);
            g.rod(v(0.0, 0.0, 0.60), v(0.0, 0.0, 0.68), 0.168, HOUSE);
            // A scorched leather apron, a toolbox and a smoking brazier on
            // the back: a man of the works, not of the town.
            g.cone(v(0.07, 0.0, 0.26), v(0.05, 0.0, 0.66), 0.15, 0.13, COAT);
            g.rod(v(-0.21, 0.0, 0.46), v(-0.21, 0.0, 0.74), 0.125, SOOT);
            g.rod(v(-0.21, 0.0, 0.73), v(-0.21, 0.0, 0.76), 0.095, EMBER);
            g.rod(v(-0.27, 0.06, 0.74), v(-0.27, 0.06, 1.02), 0.035, STEEL);
            hard_hat(&mut g, SAFETY);
            for s in [-1.0, 1.0] {
                g.ball(v(0.11, 0.05 * s, 0.925), 0.036, EMBER);
            }
            let (r, _) = g.arms(0.060, SAFETY, SOOT);
            // A wrench as long as the fitter.
            let d = if matches!(pose.arms, Arms::Up(_)) {
                d
            } else {
                v(0.35, 0.15, 1.0).unit()
            };
            let e = r + d.times(0.52);
            g.rod(r - d.times(0.30), e, 0.045, STEEL);
            for s in [-1.0, 1.0] {
                g.limb(
                    &[e, e + v(0.0, 0.11 * s, 0.06), e + v(0.0, 0.08 * s, 0.17)],
                    0.05,
                    0.04,
                    STEEL,
                );
            }
        }
        "KIBURN" => {
            g.legs(0.100, SOOT, SOOT);
            g.cone(v(0.0, 0.0, 0.30), v(0.0, 0.0, 0.82), 0.22, 0.21, SOOT);
            g.cone(v(0.08, 0.0, 0.30), v(0.08, 0.0, 0.74), 0.16, 0.15, COAT);
            // A broad welding helmet with a burning visor.
            g.ball(v(0.0, 0.0, 0.96), 0.175, STEEL);
            g.rod(v(0.0, 0.0, 0.90), v(0.0, 0.0, 0.93), 0.215, SOOT);
            g.limb(
                &[
                    v(0.15, -0.08, 0.99),
                    v(0.165, 0.0, 0.99),
                    v(0.15, 0.08, 0.99),
                ],
                0.045,
                0.045,
                EMBER,
            );
            // Two great fuel bottles and the hose to the lance.
            for s in [-0.14, 0.14] {
                g.rod(v(-0.27, s, 0.40), v(-0.27, s, 0.92), 0.135, HOUSE);
                g.ball(v(-0.27, s, 0.92), 0.13, HOUSE);
                g.rod(v(-0.27, s, 0.62), v(-0.27, s, 0.68), 0.142, SAFETY);
                g.rod(v(-0.27, s, 1.02), v(-0.27, s, 1.10), 0.04, STEEL);
            }
            let (r, _) = g.arms(0.080, SOOT, COAT);
            g.limb(
                &[v(-0.22, -0.24, 0.50), v(-0.02, -0.34, 0.42), r],
                0.038,
                0.038,
                SAFETY,
            );
            let e = r + d.times(0.50);
            g.rod(r - d.times(0.1), e, 0.040, STEEL);
            // The pilot flame never goes out.
            g.ball(e + d.times(0.03), 0.065, SAFETY_FIRE);
            g.cone(e, e + d.times(0.18), 0.06, 0.01, EMBER);
            if g.pose.flash {
                for i in 1..6 {
                    let k = i as f32;
                    g.ball(
                        e + d.times(0.13 * k),
                        0.05 + 0.028 * k,
                        if i < 4 { SAFETY_FIRE } else { EMBER },
                    );
                }
            }
        }
        "KIFOREM" => {
            // The champion: a giant with a stovepipe hat and a sledge.
            g.legs(0.110, SOOT, SOOT);
            g.cone(v(0.0, 0.0, 0.36), v(0.0, 0.0, 0.84), 0.23, 0.25, SOOT);
            g.cone(
                v(-0.02, 0.0, 0.60),
                v(-0.02, 0.0, 0.86),
                0.255,
                0.262,
                HOUSE,
            );
            g.cone(v(0.10, 0.0, 0.40), v(0.10, 0.0, 0.72), 0.15, 0.15, COAT);
            g.ball(v(0.0, 0.0, 0.97), 0.125, SKIN);
            g.ball(v(0.06, 0.0, 0.92), 0.10, mat(0.82, 0.80, 0.76));
            g.rod(v(0.0, 0.0, 1.05), v(0.0, 0.0, 1.075), 0.20, SOOT);
            g.rod(v(0.0, 0.0, 1.07), v(0.0, 0.0, 1.34), 0.125, SOOT);
            g.rod(v(0.0, 0.0, 1.09), v(0.0, 0.0, 1.14), 0.135, EMBER);
            let (r, _) = g.arms(0.095, SOOT, SKIN);
            let d = match pose.arms {
                Arms::Aim(k) => v(1.0, 0.0, 1.0 - 8.0 * k).unit(),
                _ => v(0.25, 0.30, 1.0).unit(),
            };
            let e = r + d.times(0.58);
            g.rod(r - d.times(0.25), e, 0.045, COAT);
            let across = V(0.0, 1.0, 0.0).cross(d).unit();
            g.rod(e - across.times(0.17), e + across.times(0.17), 0.11, STEEL);
            g.flash(e, d, EMBER);
        }
        "VCACOLY" => {
            // A soldier of the Choir: bare green legs under a short mantle,
            // bone ribs over the chest, a thorn lance held level.
            g.legs(0.056, ROBE, BONE);
            g.cone(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.80), 0.145, 0.125, HOUSE);
            ribs(&mut g, 0.135);
            g.ball(v(0.0, 0.0, 0.92), 0.130, ROBE);
            g.cone(v(-0.04, 0.0, 0.96), v(-0.20, 0.0, 1.10), 0.10, 0.015, ROBE);
            g.ball(v(0.09, 0.0, 0.92), 0.060, SAP);
            let (r, _) = g.arms(0.055, ROBE, BONE);
            let d = if matches!(pose.arms, Arms::Carry) {
                v(0.88, 0.42, 0.22).unit()
            } else {
                d
            };
            let e = r + d.times(0.52);
            g.cone(r - d.times(0.34), e, 0.045, 0.036, BONE);
            g.ball(r + d.times(0.10), 0.075, LEAF);
            g.cone(e, e + d.times(0.18), 0.075, 0.01, SAP);
            g.flash(e + d.times(0.10), d, SAP);
        }
        "VCSPIT" => {
            // Bent under a living mortar.
            g.legs(0.060, ROBE, BONE);
            g.limb(
                &[v(-0.02, 0.0, 0.46), v(0.02, 0.0, 0.66), v(0.14, 0.0, 0.76)],
                0.14,
                0.13,
                ROBE,
            );
            ribs(&mut g, 0.16);
            g.ball(v(0.24, 0.0, 0.80), 0.10, ROBE);
            g.ball(v(0.31, 0.05, 0.82), 0.035, SAP);
            g.ball(v(0.31, -0.05, 0.82), 0.035, SAP);
            let up = if matches!(pose.arms, Arms::Aim(_)) {
                0.35
            } else {
                0.75
            };
            let d = v(1.0 - up * 0.6, 0.0, up).unit();
            // The gland rides high on one shoulder, clear of the head.
            let c = v(-0.10, -0.10, 0.92);
            g.ball(c, 0.23, ROBE);
            g.ball(c + v(0.0, 0.0, 0.10), 0.17, HOUSE);
            for s in [-1.0, 1.0] {
                g.ball(c + v(-0.12, 0.17 * s, -0.03), 0.075, SAP);
            }
            g.cone(c, c + d.times(0.52), 0.13, 0.12, HOUSE);
            for i in 0..5 {
                let a = i as f32 * 1.2566;
                let side = V(0.0, 1.0, 0.0);
                let o = side.times(a.cos() * 0.12) + side.cross(d).times(a.sin() * 0.12);
                g.cone(c + d.times(0.46), c + d.times(0.62) + o, 0.06, 0.025, BONE);
            }
            g.ball(c + d.times(0.52), 0.07, SAP);
            g.flash(c + d.times(0.55), d, SAP);
            g.arms(0.045, ROBE, BONE);
        }
        "VCGRAFT" => {
            // A gardener under a toadstool cap: apron of leaves, ribs, a
            // satchel of cuttings and a long grafting hook.
            g.legs(0.060, ROBE, BONE);
            g.cone(v(0.0, 0.0, 0.40), v(0.0, 0.0, 0.84), 0.17, 0.13, OCHRE);
            ribs(&mut g, 0.15);
            let c = g.p(v(0.0, 0.0, 0.93));
            g.m.ball(c, V(0.21, 0.21, 0.14), HOUSE);
            for i in 0..5 {
                let a = i as f32 * 1.2566;
                g.ball(v(0.16 * a.cos(), 0.16 * a.sin(), 1.02), 0.042, BONE);
            }
            g.ball(v(0.09, 0.0, 0.83), 0.055, SAP);
            // The satchel.
            g.ball(v(-0.12, 0.23, 0.48), 0.15, SAFETY_LEAF);
            g.limb(
                &[
                    v(-0.10, 0.20, 0.58),
                    v(0.10, 0.0, 0.76),
                    v(0.0, -0.15, 0.82),
                ],
                0.03,
                0.03,
                SAFETY_LEAF,
            );
            for k in 0..3 {
                let y = 0.14 + 0.06 * k as f32;
                g.rod(v(-0.10, y, 0.56), v(-0.13, y, 0.74), 0.022, SAP);
            }
            let (r, _) = g.arms(0.050, OCHRE, BONE);
            let d = if matches!(pose.arms, Arms::Up(_)) {
                d
            } else {
                v(0.35, -0.10, 1.0).unit()
            };
            let e = r + d.times(0.58);
            g.rod(r - d.times(0.36), e, 0.036, BONE);
            g.limb(
                &[
                    e,
                    e + v(0.10, 0.0, 0.15),
                    e + v(0.30, 0.0, 0.13),
                    e + v(0.36, 0.0, -0.08),
                ],
                0.058,
                0.026,
                BONE,
            );
        }
        "VCCANTOR" => {
            // The champion: antlers, a long robe, a floating orb.
            robe(&mut g, ROBE);
            g.cone(v(0.0, 0.0, 0.48), v(0.0, 0.0, 0.88), 0.14, 0.19, HOUSE);
            for s in [-1.0, 1.0] {
                g.cone(
                    v(-0.02, 0.10 * s, 0.86),
                    v(-0.08, 0.34 * s, 0.98),
                    0.08,
                    0.02,
                    HOUSE,
                );
            }
            ribs(&mut g, 0.19);
            g.ball(v(0.0, 0.0, 1.02), 0.115, BONE);
            g.ball(v(0.09, 0.045, 1.03), 0.035, SAP);
            g.ball(v(0.09, -0.045, 1.03), 0.035, SAP);
            for s in [-1.0, 1.0] {
                g.limb(
                    &[
                        v(-0.02, 0.06 * s, 1.10),
                        v(-0.06, 0.20 * s, 1.24),
                        v(0.0, 0.26 * s, 1.44),
                    ],
                    0.040,
                    0.018,
                    BONE,
                );
                g.limb(
                    &[v(-0.06, 0.20 * s, 1.24), v(0.06, 0.34 * s, 1.32)],
                    0.030,
                    0.015,
                    BONE,
                );
            }
            let (r, l) = g.arms(0.055, ROBE, BONE);
            let c = (r + l).times(0.5) + v(0.17, 0.0, 0.06);
            g.ball(c, 0.105, SAP);
            g.flash(c, d, SAP);
        }
        "CVMAN" | "CVWOMAN" | "CVWORK" => {
            let (coat, legs, hair) = match id {
                "CVMAN" => (
                    mat(0.30, 0.42, 0.58),
                    mat(0.36, 0.32, 0.28),
                    mat(0.25, 0.16, 0.10),
                ),
                "CVWOMAN" => (
                    mat(0.30, 0.50, 0.46),
                    mat(0.22, 0.22, 0.30),
                    mat(0.40, 0.17, 0.09),
                ),
                _ => (mat(0.56, 0.56, 0.52), mat(0.26, 0.30, 0.38), SAFETY),
            };
            g.legs(0.060, legs, SOOT);
            if id == "CVWOMAN" {
                g.cone(v(0.0, 0.0, 0.55), v(0.0, 0.0, 0.26), 0.11, 0.18, coat);
            }
            g.cone(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.80), 0.12, 0.14, coat);
            match id {
                // An open jacket over a white shirt and a belt.
                "CVMAN" => {
                    g.cone(
                        v(0.045, 0.0, 0.52),
                        v(0.055, 0.0, 0.80),
                        0.095,
                        0.105,
                        mat(0.84, 0.82, 0.76),
                    );
                    g.rod(v(0.0, 0.0, 0.45), v(0.0, 0.0, 0.49), 0.128, SOOT);
                }
                // A pale blouse above the skirt.
                "CVWOMAN" => {
                    g.cone(
                        v(0.0, 0.0, 0.58),
                        v(0.0, 0.0, 0.81),
                        0.118,
                        0.145,
                        mat(0.86, 0.80, 0.70),
                    );
                }
                // A safety vest.
                _ => {
                    g.cone(v(0.0, 0.0, 0.54), v(0.0, 0.0, 0.76), 0.140, 0.150, SAFETY);
                    g.rod(
                        v(0.0, 0.0, 0.61),
                        v(0.0, 0.0, 0.65),
                        0.156,
                        mat(0.9, 0.9, 0.86),
                    );
                }
            }
            g.ball(v(0.01, 0.0, 0.92), 0.10, SKIN);
            g.ball(v(-0.03, 0.0, 0.96), 0.105, hair);
            g.arms(0.050, coat, SKIN);
        }
        _ => panic!("no infantry {id}"),
    }
    model
}

const SAFETY_FIRE: Mat = glow(1.0, 0.72, 0.18);
const SAFETY_LEAF: Mat = mat(0.44, 0.27, 0.56);

/// The bone ribs that every walker of the Choir wears, with thorns on the
/// shoulders; `r` is the girth of the chest.
fn ribs(g: &mut Rig<'_>, r: f32) {
    for (z, k) in [(0.58, 0.95), (0.70, 1.0)] {
        for s in [-1.0, 1.0] {
            g.limb(
                &[
                    V(-r * 0.4, r * 1.02 * s * k, z + 0.03),
                    V(r * 0.72, r * 0.82 * s * k, z),
                    V(r * 1.12, r * 0.18 * s, z - 0.03),
                ],
                0.030,
                0.024,
                BONE,
            );
        }
    }
    for s in [-1.0, 1.0] {
        g.cone(
            V(-0.02, 0.15 * s, 0.80),
            V(-0.10, 0.31 * s, 0.98),
            0.055,
            0.012,
            BONE,
        );
    }
}

/// The Choir's hunting beast.
fn hound(m: &mut Model, pose: Pose) {
    let u = pose.stride;
    let low = 0.12 * pose.crouch + 0.16 * pose.pitch.abs().min(1.0);
    let z = |h: f32| h - low + pose.lift;
    let lunge = if let Arms::Aim(k) = pose.arms {
        0.10 + k
    } else {
        0.0
    };
    m.ball(V(-0.10, 0.0, z(0.44)), V(0.34, 0.16, 0.17), HOUSE);
    m.ball(V(0.18, 0.0, z(0.47)), V(0.18, 0.21, 0.19), ROBE);
    // The head hangs low before the shoulders, so that the back shows over
    // it from ahead.
    m.ball(V(0.46 + lunge, 0.0, z(0.40)), V(0.16, 0.12, 0.11), ROBE);
    // A brow of bone and a wide jaw show from ahead.
    m.ball(V(0.48 + lunge, 0.0, z(0.49)), V(0.11, 0.10, 0.045), BONE);
    for s in [-1.0, 1.0] {
        m.cone(
            V(0.14, 0.18 * s, z(0.56)),
            V(0.02, 0.36 * s, z(0.76)),
            0.055,
            0.010,
            BONE,
        );
    }
    for s in [-1.0, 1.0] {
        m.ball(
            V(0.58 + lunge, 0.075 * s, z(0.44)),
            V(0.036, 0.036, 0.036),
            SAP,
        );
        limb(
            m,
            &[
                V(0.52 + lunge, 0.10 * s, z(0.34)),
                V(0.70 + lunge, 0.06 * s, z(0.29)),
            ],
            0.035,
            0.012,
            BONE,
        );
        for (x, k) in [(0.22, 1.0), (-0.22, -1.0)] {
            let w = u * s * k;
            limb(
                m,
                &[
                    V(x, 0.12 * s, z(0.42)),
                    V(x + 0.10 * w - 0.03, 0.22 * s, z(0.24).max(0.05)),
                    V(x + 0.20 * w, 0.24 * s, 0.04 + pose.lift),
                ],
                0.060,
                0.035,
                ROBE,
            );
        }
    }
    // A crest of thorns and a whip tail.
    for i in 0..5 {
        let x = 0.28 - 0.14 * i as f32;
        m.cone(
            V(x, 0.0, z(0.52)),
            V(x - 0.10, 0.0, z(0.80)),
            0.045,
            0.008,
            BONE,
        );
    }
    limb(
        m,
        &[
            V(-0.30, 0.0, z(0.42)),
            V(-0.52, 0.08 + 0.04 * u, z(0.66)),
            V(-0.66, 0.20 + 0.12 * u, z(0.92)),
            V(-0.58, 0.34 + 0.12 * u, z(1.02)),
        ],
        0.05,
        0.015,
        LEAF,
    );
    if pose.flash {
        m.ball(V(0.72 + lunge, 0.0, z(0.48)), V(0.08, 0.10, 0.10), SAP);
    }
}

/// How tall a figure stands, in cells.
fn height(id: &str) -> f32 {
    match id {
        "MEAUREL" | "VCCANTOR" => 0.80,
        "KIFOREM" => 0.84,
        "MEAEGIS" | "KIBURN" => 0.76,
        _ if id.starts_with("ME") => 0.75,
        _ if id.starts_with("KI") => 0.70,
        _ => 0.72,
    }
}

/// A block of the sprite: its sequence key, stages, whether it is drawn
/// from eight sides, and the pose of a stage from 0 to 1.
type Block = (&'static str, usize, bool, fn(f32) -> Pose);

const LIE: f32 = 1.45;

fn walk(t: f32) -> Pose {
    let a = t * std::f32::consts::TAU;
    Pose {
        stride: a.sin(),
        crouch: 0.16 * a.cos().abs(),
        pitch: 0.10,
        twist: 0.12 * a.sin(),
        ..STAND
    }
}

/// How the people of each side fidget and fall in their own way.
fn manner(id: &str, key: &str, t: f32, pose: Pose) -> Pose {
    let a = t * std::f32::consts::TAU;
    let rise = (t * std::f32::consts::PI).sin();
    match (&id[..2], key) {
        // Raise the weapon and look along it.
        ("ME", "Idle2") => Pose {
            arms: Arms::Aim(0.0),
            twist: 0.5 * a.sin(),
            crouch: 0.0,
            pitch: 0.0,
            ..pose
        },
        // Stamp warm.
        ("KI", "Idle1") => Pose {
            stride: 0.5 * (2.0 * a).sin(),
            crouch: 0.2 * (2.0 * a).sin().abs(),
            twist: 0.15 * (2.0 * a).sin(),
            ..pose
        },
        // Sway in a trance, then raise the arms.
        ("VC", "Idle1") => Pose {
            twist: 0.45 * a.sin(),
            pitch: 0.14 * (a * 2.0).sin(),
            ..pose
        },
        ("VC", "Idle2") => Pose {
            arms: if rise > 0.4 {
                Arms::Up((a * 2.0).sin())
            } else {
                Arms::Carry
            },
            crouch: 0.0,
            pitch: -0.18 * rise,
            ..pose
        },
        // Sink to the knees first, then topple.
        ("KI", "Die1") => Pose {
            crouch: (t * 3.0).min(1.0),
            pitch: LIE * ((t - 0.35) * 2.2).clamp(0.0, 1.0).powf(1.6),
            arms: Arms::Carry,
            ..pose
        },
        // Spin down.
        ("VC", "Die2") => Pose {
            twist: 5.0 * t * (1.0 - 0.5 * t),
            ..pose
        },
        _ => pose,
    }
}

/// The blocks in file order.
const BLOCKS: [Block; 16] = [
    ("Ready", 1, true, |_| STAND),
    ("Walk", 8, true, walk),
    ("FireUp", 6, true, |t| Pose {
        arms: Arms::Aim(0.10 * (1.0 - t) * f32::from(u8::from(t > 0.1))),
        // One foot ahead, the weight behind the shot.
        crouch: 0.22,
        stride: 0.55,
        pitch: 0.09 - 0.12 * (1.0 - t) * f32::from(u8::from(t > 0.1)),
        twist: 0.16,
        flash: t < 0.34,
        ..STAND
    }),
    ("Prone", 1, true, |_| Pose {
        pitch: LIE,
        arms: Arms::Aim(0.0),
        ..STAND
    }),
    ("Down", 2, true, |t| Pose {
        pitch: 0.5 + 1.2 * t,
        crouch: 0.6,
        ..STAND
    }),
    ("Up", 2, true, |t| Pose {
        pitch: 1.1 - 1.2 * t,
        crouch: 0.6,
        ..STAND
    }),
    ("Crawl", 6, true, |t| Pose {
        pitch: LIE,
        stride: 0.8 * (t * std::f32::consts::TAU).sin(),
        twist: 0.18 * (t * std::f32::consts::TAU).cos(),
        arms: Arms::Aim(0.0),
        ..STAND
    }),
    ("FireProne", 6, true, |t| Pose {
        pitch: LIE,
        arms: Arms::Aim(0.08 * (1.0 - t) * f32::from(u8::from(t > 0.1))),
        flash: t < 0.34,
        ..STAND
    }),
    ("Idle1", 12, false, |t| Pose {
        twist: 0.7 * (t * std::f32::consts::TAU).sin(),
        ..STAND
    }),
    ("Idle2", 12, false, |t| Pose {
        crouch: 0.8 * (t * std::f32::consts::PI).sin(),
        pitch: 0.16 * (t * std::f32::consts::PI).sin(),
        ..STAND
    }),
    ("Die1", 12, false, |t| Pose {
        pitch: -LIE * (t * 1.7).min(1.0).powf(1.6),
        stride: 0.5 * t,
        arms: Arms::Up(t),
        ..STAND
    }),
    ("Die2", 12, false, |t| Pose {
        pitch: LIE * (t * 1.5).min(1.0).powf(1.8),
        crouch: (t * 2.0).min(1.0),
        twist: 0.8 * t,
        ..STAND
    }),
    ("Die3", 12, false, |t| Pose {
        // Thrown up by a blast.
        pitch: -LIE * (t * 1.3).min(1.0),
        lift: (1.4 * (t * 1.25).min(1.0) * std::f32::consts::PI)
            .sin()
            .max(0.0)
            * 0.55,
        stride: (t * 9.0).sin() * (1.0 - t),
        arms: Arms::Up(0.0),
        ..STAND
    }),
    ("Cheer", 8, false, |t| Pose {
        arms: Arms::Up((t * std::f32::consts::TAU).sin()),
        lift: 0.10 * (t * std::f32::consts::TAU).sin().max(0.0),
        ..STAND
    }),
    ("Paradrop", 1, false, |_| Pose {
        arms: Arms::Up(0.0),
        stride: 0.3,
        ..STAND
    }),
    ("Panic", 6, true, |t| Pose {
        arms: Arms::Up((t * std::f32::consts::TAU).sin()),
        ..walk(t)
    }),
];

/// The art section's sequence entries.
// spec: S-0107 Import mapping (start, count, multiplier, direction)
pub fn sequence() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (key, n, sides, _) in BLOCKS {
        out.push((
            key.to_string(),
            if sides {
                format!("{start},{n},{n}")
            } else {
                format!("{start},{n},0,S")
            },
        ));
        start += if sides { n * 8 } else { n };
    }
    // The other deaths and the free fall share these.
    let find = |k: &str| {
        out.iter()
            .find(|e| e.0 == k)
            .map(|e| e.1.clone())
            .unwrap_or_default()
    };
    let more = [
        ("Guard", find("Ready")),
        ("Die4", find("Die1")),
        ("Die5", find("Die2")),
        ("Tumble", find("Die3")),
        ("Hover", find("Ready")),
        ("Fly", find("Ready")),
        ("Deployed", find("Prone")),
        ("DeployedFire", find("FireProne")),
        ("DeployedIdle", find("Prone")),
        ("Deploy", find("Down")),
        ("Undeploy", find("Up")),
    ];
    out.extend(more.map(|(k, v)| (k.to_string(), v)));
    out
}

const W: i32 = 120;
const H: i32 = 96;

/// Turns a figure built ahead of +x to face the block `g`.
// spec: S-0107 (block g = 7 is north, falling clockwise)
fn turned(m: &Model, g: usize) -> Model {
    let a = (7 - g) as f32 * std::f32::consts::FRAC_PI_4;
    m.mirror_y().yaw(a - std::f32::consts::FRAC_PI_2)
}

fn views(id: &str) -> Vec<Model> {
    let k = height(id);
    let mut out = Vec::new();
    for (key, n, sides, pose) in BLOCKS {
        let stage = |i: usize| {
            let t = i as f32 / n as f32;
            figure(id, manner(id, key, t, pose(t))).scale(k)
        };
        for g in if sides { 0..8 } else { 0..1 } {
            // One-sided blocks face the viewer.
            let g = if sides { g } else { 4 };
            out.extend((0..n).map(|i| turned(&stage(i), g)));
        }
    }
    out
}

/// The sprite of an infantry type: bodies, then shadows.
pub fn sprite(id: &str) -> Vec<u8> {
    let lens = Lens::centred(W, H);
    let views = views(id);
    let bodies = views.iter().map(|m| lens.body(m)).collect();
    let shadows = views.iter().map(|m| lens.shadow(m)).collect();
    sprite::shp_shadowed(bodies, shadows)
}

/// The standing figure facing the viewer half sideways, for its icon.
pub fn portrait(id: &str) -> Model {
    let pose = Pose {
        arms: if id == "VCHOUND" {
            Arms::Carry
        } else {
            Arms::Aim(0.0)
        },
        ..STAND
    };
    turned(&figure(id, pose), 5)
}

/// A few pictures of a type: standing, walking, firing, prone, dying.
pub fn look(id: &str) -> Vec<Picture> {
    let lens = Lens::centred(W, H);
    let k = height(id);
    let mut out = Vec::new();
    let mut one = |pose: Pose, g: usize| {
        let m = turned(&figure(id, pose).scale(k), g);
        let mut p = lens.shadow(&m);
        p.paste(&lens.body(&m), 0, 0);
        out.push(p);
    };
    one(STAND, 4);
    one(STAND, 5);
    one(STAND, 1);
    one(walk(0.25), 3);
    one((BLOCKS[2].3)(0.0), 5);
    one((BLOCKS[7].3)(0.0), 5);
    one((BLOCKS[10].3)(0.9), 4);
    one((BLOCKS[13].3)(0.2), 4);
    out
}

/// How a figure of the death animations looks at time `t` from 0 to 1.
pub fn victim(kind: &str, t: f32, facing: usize) -> Model {
    let base = "CVMAN";
    let pose = match kind {
        "BURNMAN" => Pose {
            arms: Arms::Up((t * std::f32::consts::TAU).sin()),
            ..walk(t)
        },
        "SHOCKED" => Pose {
            arms: Arms::Up((t * 40.0).sin()),
            pitch: 0.25 * (t * 31.0).sin() * (1.0 - t) + LIE * ((t - 0.75) * 4.0).clamp(0.0, 1.0),
            ..STAND
        },
        "PSYMAN" => Pose {
            arms: Arms::Up(0.4),
            lift: 0.55 * t,
            twist: t * 3.0,
            ..STAND
        },
        "POPMAN" => Pose {
            pitch: -LIE * t.min(1.0),
            lift: 1.1 * t * (1.0 - t),
            arms: Arms::Up(0.2),
            ..STAND
        },
        _ => Pose {
            crouch: 0.6 * t,
            pitch: 0.4 * t,
            ..STAND
        },
    };
    turned(&figure(base, pose).scale(height(base)), facing)
}
