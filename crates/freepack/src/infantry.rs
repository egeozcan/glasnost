//! The infantry: posed figures drawn from eight sides.
//!
//! A figure is built with x forward, y left and z up, its feet at the
//! origin and one unit tall, then scaled to the map.

use crate::buildings::limb;
use crate::palette;
use crate::solid::{HOUSE, Lens, Mat, Model, Picture, V, glow, mat, soft};
use crate::sprite;

/// Gloss paint in the owner's colour.
const PAINT: Mat = HOUSE.metal(0.6);
const STEEL: Mat = mat(0.398, 0.428, 0.469).metal(0.8);
const GUNMETAL: Mat = mat(0.17, 0.18, 0.20).metal(0.9);
const CHROME: Mat = mat(0.44, 0.47, 0.50).metal(1.0);
const IRON: Mat = mat(0.40, 0.39, 0.38).metal(0.7);
const OXIDE: Mat = mat(0.38, 0.21, 0.14);
const BRASS: Mat = mat(0.528, 0.395, 0.19).metal(0.9);
/// The polished masks of the Choir.
const GILT: Mat = mat(0.58, 0.45, 0.21).metal(0.9);
const COPPER: Mat = mat(0.37, 0.215, 0.13).metal(0.8);
const PATINA: Mat = mat(0.206, 0.319, 0.28).metal(0.6);
const GLASS: Mat = mat(0.07, 0.14, 0.20).metal(1.0);
const CYAN: Mat = glow(0.35, 1.0, 0.95);
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const SAP: Mat = glow(0.45, 1.0, 0.30);
/// The Compact's battledress and webbing.
const NAVY: Mat = soft(0.36, 0.44, 0.53);
/// The dark overalls of its launcher crews.
const SLATE: Mat = soft(0.30, 0.36, 0.425);
const DRILL: Mat = soft(0.52, 0.56, 0.57);
/// The white overalls of the Compact's builders.
const WHITE: Mat = soft(0.80, 0.80, 0.74);
/// The Combine's greatcoats.
const COAT: Mat = soft(0.53, 0.37, 0.27);
/// Straps, pouches and holsters.
const LEATHER: Mat = soft(0.58, 0.44, 0.27);
/// The Choir's oiled rubber.
const SLIME: Mat = soft(0.29, 0.36, 0.30).metal(0.25);
/// Oilskin gone pale: the common soldiers of the Choir.
const BONE: Mat = soft(0.56, 0.53, 0.42);
const OCHRE: Mat = soft(0.60, 0.44, 0.18);
const HIDE: Mat = soft(0.44, 0.34, 0.23);
/// Pale tarred canvas, for the Combine's rocketeers.
const CANVAS: Mat = soft(0.40, 0.33, 0.29);
const WOOD: Mat = soft(0.36, 0.21, 0.12);
const SOOT: Mat = soft(0.11, 0.10, 0.10);
/// The Foreman's sheepskin.
const SHEEP: Mat = soft(0.33, 0.285, 0.26);
/// Worn boots and grimy trousers, light enough to show a stride.
const BOOT: Mat = soft(0.302, 0.267, 0.229);
const SOOTY: Mat = soft(0.40, 0.35, 0.31);
const RUBBER: Mat = soft(0.09, 0.10, 0.10);
const GLOVE: Mat = soft(0.15, 0.14, 0.14);
const SKIN: Mat = soft(0.68, 0.47, 0.35);

/// What the arms do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Arms {
    /// Hold the weapon across the body.
    Carry,
    /// Point it ahead, thrown back by the given recoil.
    Aim(f32),
    /// Raise both arms, waving with the given phase.
    Up(f32),
    /// Punch the weapon into the air, the other fist at the hip.
    Hail(f32),
    /// Flung wide, one arm high and one low, turning with the given phase.
    Flung(f32),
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
    /// Weight on the rear knee while firing from the ground.
    kneel: f32,
    /// Turn of the upper body.
    twist: f32,
    /// Height above the ground.
    lift: f32,
    arms: Arms,
    /// The muzzle flash is lit.
    flash: bool,
}

/// At ease: the weight on the hind leg, the shoulders a little turned.
const STAND: Pose = Pose {
    pitch: 0.02,
    stride: 0.30,
    crouch: 0.05,
    kneel: 0.0,
    twist: 0.10,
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
            q = q.yaw(self.pose.twist * (1.0 - 0.75 * self.limp()));
        }
        let (s, c) = self.pose.pitch.sin_cos();
        // Lying down, the body rests on the ground around its middle.
        let back = V(-0.45 * s, 0.0, 0.10 * s.abs() + self.pose.lift);
        let lean = |q: V, (s, c): (f32, f32)| V(q.0 * c + q.2 * s, q.1, q.2 * c - q.0 * s);
        let prop = self.prone() * PROP;
        if self.pose.kneel > 0.0 {
            // Pull one foot forward along the ground. Pivot only the
            // chest, so the trailing boot stays down through the rise.
            let rise = self.pose.kneel;
            let hip = 0.46 * k - 0.13;
            q.2 -= 0.13 * (1.0 - (v.2 - 0.46).abs() / 0.24).max(0.0);
            let low = |z| 0.10 + rise * (z - 0.10);
            if v.2 <= 0.46 {
                return V((v.2 - 0.46) * (1.0 - rise) + q.0 * rise, q.1, low(q.2));
            }
            return V(0.0, 0.0, low(hip))
                + lean(q - V(0.0, 0.0, hip), (self.pose.pitch - prop).sin_cos());
        }
        if prop > 0.0 && v.2 > 0.46 {
            // Who aims from the ground props the chest up on the elbows.
            let waist = V(0.0, 0.0, 0.46 * k);
            return lean(waist, (s, c))
                + lean(q - waist, (self.pose.pitch - prop).sin_cos())
                + back;
        }
        lean(q, (s, c)) + back
    }

    /// How far down the body is, 0 to 1.
    fn down(&self) -> f32 {
        if self.pose.kneel > 0.0 {
            return 1.0 - self.pose.kneel;
        }
        ((self.pose.pitch.abs() - 0.95) / 0.45).clamp(0.0, 1.0)
    }

    /// The same if it still aims.
    fn prone(&self) -> f32 {
        if matches!(self.pose.arms, Arms::Aim(_)) {
            self.down()
        } else {
            0.0
        }
    }

    /// A direction ahead (x) and up (z) as the chest sees it: a weapon stays
    /// level when its bearer lies down.
    fn level(&self, d: V) -> V {
        let (s, c) = (self.prone() * (LIE - PROP)).sin_cos();
        V(d.0 * c - d.2 * s, d.1, d.0 * s + d.2 * c)
    }

    /// How far the body has gone limp on the ground, 0 to 1.
    fn limp(&self) -> f32 {
        self.down() - self.prone()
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

    /// A block between a rectangle about `a` and one about `b`, given by
    /// their half depths and widths.
    fn slab(&mut self, a: V, b: V, s0: (f32, f32), s1: (f32, f32), m: Mat) {
        let mid = (a + b).times(0.5);
        let o = self.p(mid);
        let x = (self.p(mid + V(0.01, 0.0, 0.0)) - o).unit();
        let y = (self.p(mid + V(0.0, 0.01, 0.0)) - o).unit();
        let (g, a, b) = (self.girth, self.p(a), self.p(b));
        let k = |s: (f32, f32)| (s.0 * g, s.1 * g);
        self.m.block((a, b), (x, y), k(s0), k(s1), m);
    }

    /// A body part with flat faces, about as thick as a cone of these radii.
    fn trunk(&mut self, a: V, b: V, r0: f32, r1: f32, m: Mat) {
        // Cloth below the belt falls flat on the ground.
        let flat = |z: f32| {
            0.74 * if z < 0.45 {
                1.0 - 0.55 * self.down()
            } else {
                1.0
            }
        };
        let (d0, d1) = (r0 * flat(a.2), r1 * flat(b.2));
        self.slab(a, b, (d0, r0 * 1.02), (d1, r1 * 1.02), m);
    }

    /// The skirts of a coat from the belt at `z1` to the hem at `z0`, split
    /// before and behind so that they swing with the legs.
    fn skirts(&mut self, z0: f32, z1: f32, r0: f32, r1: f32, m: Mat) {
        for s in [-1.0, 1.0] {
            let u = self.pose.stride * s;
            let shift = 0.24 * u * (z1 - z0) / 0.35;
            self.slab(
                V(-0.02 + shift, 0.54 * r0 * s, z0),
                V(0.0, 0.50 * r1 * s, z1),
                (r0 * 0.80 * (1.0 - 0.55 * self.down()), r0 * 0.44),
                (r1 * 0.74, r1 * 0.48),
                m,
            );
        }
    }

    fn limb(&mut self, points: &[V], r0: f32, r1: f32, m: Mat) {
        let points: Vec<V> = points.iter().map(|&v| self.p(v)).collect();
        limb(self.m, &points, r0 * self.girth, r1 * self.girth, m);
    }

    /// Two legs in trousers `m` and boots `b`.
    fn legs(&mut self, r: f32, m: Mat, b: Mat) {
        for s in [-1.0, 1.0] {
            let u = self.pose.stride * s;
            // On the ground they fall apart, one drawn up.
            let l = self.limp();
            let u = u * (1.0 - l);
            let hip = V(0.0, 0.088 * s, 0.46);
            let (knee, foot) = if self.pose.kneel > 0.0 {
                let (x, z) = if s > 0.0 {
                    (0.25, 0.31)
                } else {
                    (-0.08, 0.075)
                };
                (V(x, 0.14 * s, z), V(0.34 * s, 0.16 * s, 0.05))
            } else {
                let up = if s > 0.0 { l } else { 0.0 };
                let knee = V(
                    u * 0.19 + 0.05 * (1.0 - l),
                    (0.109 + 0.09 * l + 0.10 * up) * s,
                    0.25 + 0.07 * up,
                );
                let foot = V(
                    u * 0.33 + 0.041 * s * (1.0 - u.abs()) * (1.0 - l),
                    (0.133 + 0.13 * l - 0.03 * up) * s,
                    0.05 + 0.08 * (-u - 0.35).max(0.0) + 0.07 * up,
                );
                (knee, foot)
            };
            // The hind leg lies in shade, so that the two stay apart.
            let near = 1.28 + 0.23 * u;
            let (m, b) = (m.dim(near), b.dim(1.22 * near));
            // A full thigh, a leaner calf in a tall boot.
            self.cone(hip, knee, r * 1.22, r * 0.94, m);
            self.ball(knee, r * 0.96, m);
            self.cone(knee, foot, r * 0.92, r * 0.74, m);
            let shin = foot + (knee - foot).times(0.58);
            self.cone(foot, shin, r * 0.86, r * 1.04, b);
            // A cuff and toe cap break up the black edge against the shadow.
            self.cone(
                shin,
                shin + (knee - foot).times(0.158),
                r * 1.13,
                r * 1.1,
                b.dim(1.28),
            );
            let (at, top) = (foot + V(0.045, 0.0, -0.05), foot + V(0.02, 0.0, 0.05));
            self.slab(at, top, (r * 1.55, r * 0.92), (r * 0.90, r * 0.80), b);
            self.cone(
                foot + V(r * 0.84, 0.0, -0.016),
                foot + V(r * 1.95, 0.0, -0.016),
                r * 0.719,
                r * 0.512,
                b.dim(1.21),
            );
        }
    }

    /// Arms in sleeves `m`; returns the hands' points, right and left.
    fn arms(&mut self, r: f32, m: Mat, hand: Mat) -> (V, V) {
        self.sleeves(r, m, hand, None)
    }

    /// Two grips underneath the tube of a shoulder weapon. The forward
    /// hand supports the barrel through the change of elevation.
    fn launcher(&mut self, c: V, d: V, sleeve: Mat) {
        let under = self.level(V(0.0, 0.0, -1.0));
        let grip = |t| c + d.times(t) + under.times(0.122);
        for t in [0.087, 0.311] {
            self.rod(c + d.times(t), grip(t), 0.033, GUNMETAL);
        }
        self.sleeves(0.058, sleeve, GLOVE, Some((grip(0.087), grip(0.311))));
    }

    fn sleeves(&mut self, r: f32, m: Mat, hand: Mat, grips: Option<(V, V)>) -> (V, V) {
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
            Arms::Hail(t) => (V(0.06, -0.24, 1.06 + 0.07 * t), V(0.08, 0.19, 0.50)),
            Arms::Flung(t) => (
                V(-0.06, -0.42, 0.84 + 0.12 * t),
                V(0.10, 0.40, 0.62 - 0.12 * t),
            ),
        };
        // The fallen lie with one arm thrown up and one out.
        let l = self.limp();
        // Those who aim from the ground hold the weapon before the chin.
        let g = self.prone();
        let k = match self.pose.arms {
            Arms::Aim(k) => k,
            _ => 0.0,
        };
        let hr = hr.times(1.0 - g) + V(0.20 - 0.6 * k, -0.11, 0.84 - 0.8 * k).times(g);
        let hl = hl.times(1.0 - g) + V(0.28 - 0.6 * k, 0.06, 0.95 - 0.8 * k).times(g);
        let (hr, hl) = match self.pose.arms {
            Arms::Carry | Arms::Aim(_) => grips.unwrap_or((hr, hl)),
            _ => (hr, hl),
        };
        let hr = hr.times(1.0 - l) + V(0.02, -0.36, 1.02).times(l);
        let hl = hl.times(1.0 - l) + V(0.02, 0.44, 0.60).times(l);
        for (s, h, side) in [(sr, hr, -1.0), (sl, hl, 1.0)] {
            let elbow = (s + h).times(0.5) + V(-0.04, 0.07 * side, -0.06);
            self.ball(s, r * 1.32, m);
            self.cone(s, elbow, r * 1.16, r * 0.92, m);
            self.ball(elbow, r * 0.92, m);
            self.cone(elbow, h, r * 0.92, r * 0.78, m);
            // A gauntlet to the middle of the forearm.
            self.cone((elbow + h).times(0.5), h, r * 1.06, r * 0.86, hand);
            self.ball(h, r * 1.10, hand);
        }
        (hr, hl)
    }

    /// The direction the weapon points.
    fn aim(&self) -> V {
        let l = self.limp();
        let d = match self.pose.arms {
            Arms::Carry => V(0.72, 0.55, 0.28).unit(),
            Arms::Aim(_) => self.level(V(1.0, 0.0, 0.0)),
            Arms::Up(_) => V(0.15, 0.25, 1.0).unit(),
            Arms::Hail(_) => V(0.45, 0.10, 1.0).unit(),
            Arms::Flung(_) => V(0.30, -0.80, 0.20).unit(),
        };
        // A dropped weapon lies flat beside its owner.
        (d.times(1.0 - l) + V(0.0, -0.62, -0.78).times(l)).unit()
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

/// Crossed straps with pouches and a buckle over a chest of half-width `r`.
fn belts(g: &mut Rig, r: f32) {
    g.rod(V(0.0, 0.0, 0.52), V(0.0, 0.0, 0.57), r * 1.04, SOOT);
    g.slab(
        V(r * 0.80, 0.0, 0.51),
        V(r * 0.80, 0.0, 0.58),
        (0.03, 0.04),
        (0.03, 0.04),
        BRASS,
    );
    for s in [-0.11, 0.11] {
        g.slab(
            V(r * 0.74, s, 0.43),
            V(r * 0.74, s, 0.52),
            (0.045, 0.040),
            (0.045, 0.040),
            LEATHER,
        );
    }
}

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
            "ME" => 1.0,
            "KI" => 1.14,
            _ => 1.02,
        },
        stoop: match id {
            "VCSPIT" => 0.45,
            "VCACOLY" => 0.47 * (1.0 - 0.72 * (pose.pitch.abs() / LIE).min(1.0)),
            "VCGRAFT" => 0.18,
            _ => 0.0,
        },
    };
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    let d = g.aim();
    let aiming = matches!(pose.arms, Arms::Aim(_));
    let raised = !aiming && pose.arms != Arms::Carry;
    match id {
        "MEWARD" => {
            // The rifleman: flak vest, closed helmet, a carbine with a
            // cooling jacket as thick as his arm.
            trousers(&mut g, 0.066, NAVY);
            vest(&mut g, PAINT, DRILL, 0.125);
            helmet(&mut g, CHROME, CYAN);
            // A band of glass wraps all the way round the cheek plates.
            let brow = [
                v(0.003, -0.144, 0.961),
                v(0.145, -0.094, 0.964),
                v(0.145, 0.094, 0.964),
                v(0.003, 0.144, 0.961),
            ];
            g.limb(&brow, 0.057, 0.057, GUNMETAL);
            g.limb(&brow.map(|p| p + v(0.036, 0.0, 0.006)), 0.036, 0.036, CYAN);
            // The Compact's dome, small enough to carry: it feeds the gun.
            g.rod(v(-0.12, 0.0, 0.64), v(-0.18, 0.0, 0.64), 0.120, GUNMETAL);
            g.rod(v(-0.165, 0.0, 0.64), v(-0.185, 0.0, 0.64), 0.126, CYAN);
            g.ball(v(-0.185, 0.0, 0.64), 0.108, STEEL);
            // Carried high across the vest, supported by the forward hand.
            let grip = v(0.165, -0.142, 0.615 + 0.028 * pose.stride);
            let carry = (pose.arms == Arms::Carry).then_some((grip, grip + d.times(0.31)));
            let (r, _) = g.sleeves(0.055, NAVY, GLOVE, carry);
            // Layered domes echo the armour of a Halo Tank.
            for s in [-1.0, 1.0] {
                let c = v(0.0, 0.198 * s, 0.746);
                g.cone(c - v(0.0, 0.0, 0.048), c, 0.116, 0.125, GUNMETAL);
                g.cone(c, c + v(0.0, 0.0, 0.077), 0.126, 0.103, PAINT);
                g.ball(v(0.0, 0.191 * s, 0.80), 0.095, STEEL);
            }
            let e = r + d.times(0.59);
            g.rod(r - d.times(0.24), r + d.times(0.14), 0.066, GUNMETAL);
            g.rod(r + d.times(0.12), r + d.times(0.48), 0.066, STEEL);
            g.rod(r + d.times(0.28), r + d.times(0.35), 0.071, GUNMETAL);
            g.rod(r + d.times(0.46), e, 0.036, GUNMETAL);
            g.ball(e, 0.040, CYAN);
            g.rod(
                r + d.times(0.02),
                r + d.times(0.04) - v(0.0, 0.0, 0.12),
                0.030,
                GUNMETAL,
            );
            g.flash(e, d, CYAN);
        }
        "MEARC" => {
            // The tank hunter: a launcher as long as she is tall.
            trousers(&mut g, 0.070, SLATE);
            vest(&mut g, PAINT, SLATE, 0.138);
            g.rod(v(0.0, 0.0, 0.56), v(0.0, 0.0, 0.63), 0.150, PAINT);
            helmet(&mut g, PAINT, CYAN);
            g.rod(v(-0.19, 0.06, 0.46), v(-0.19, 0.06, 0.80), 0.090, GUNMETAL);
            // Keep the face clear on the march, with the coil end raised.
            let (side, up, c) = if aiming {
                (0.0, 0.17, v(0.0, -0.218, 0.829))
            } else {
                (0.025, 0.86, v(0.025, -0.232, 0.818))
            };
            let d = g.level(v(1.0, side, up).unit());
            g.launcher(c, d, SLATE);
            g.rod(c - d.times(0.427), c + d.times(0.58), 0.076, STEEL);
            for k in [-0.43, -0.10] {
                g.rod(c + d.times(k), c + d.times(k + 0.068), 0.091, GUNMETAL);
            }
            g.rod(c + d.times(0.02), c + d.times(0.22), 0.085, PAINT);
            // Coils that light the arc.
            for k in [0.268, 0.369, 0.47] {
                g.rod(c + d.times(k), c + d.times(k + 0.05), 0.096, GUNMETAL);
                g.rod(c + d.times(k + 0.05), c + d.times(k + 0.09), 0.089, CYAN);
            }
            g.rod(c + d.times(0.56), c + d.times(0.628), 0.121, STEEL);
            g.ball(c + d.times(0.631), 0.085, CYAN);
            g.rod(
                c + d.times(0.02) + v(0.0, 0.10, 0.06),
                c + d.times(0.16) + v(0.0, 0.10, 0.06),
                0.030,
                GUNMETAL,
            );
            g.flash(c + d.times(0.62), d, CYAN);
        }
        "MEWRIGHT" => {
            // The engineer: white coveralls, a yellow helmet, a wireless on
            // the back and a chest of tools in the owner's colour.
            trousers(&mut g, 0.068, WHITE);
            vest(&mut g, WHITE, PAINT, 0.120);
            for s in [-1.0, 1.0] {
                // Braces.
                g.slab(
                    v(0.098, 0.07 * s, 0.50),
                    v(0.112, 0.07 * s, 0.80),
                    (0.012, 0.020),
                    (0.012, 0.020),
                    PAINT,
                );
            }
            helmet(&mut g, SAFETY, GLASS);
            g.slab(
                v(-0.17, 0.0, 0.50),
                v(-0.17, 0.0, 0.76),
                (0.055, 0.105),
                (0.050, 0.100),
                PAINT,
            );
            g.rod(v(-0.17, 0.08, 0.74), v(-0.22, 0.08, 1.20), 0.015, GUNMETAL);
            g.ball(v(-0.225, 0.08, 1.21), 0.032, CYAN);
            let (r, l) = g.arms(0.052, WHITE, GLOVE);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.182 * s, 0.761), 0.084, PAINT);
            }
            if !raised {
                let c = l + v(0.02, 0.16, -0.30);
                let (deep, wide) = (0.165, 0.080);
                g.slab(c, c + v(0.0, 0.0, 0.13), (deep, wide), (deep, wide), PAINT);
                g.slab(
                    c + v(0.0, 0.0, 0.13),
                    c + v(0.0, 0.0, 0.18),
                    (deep, wide),
                    (deep * 0.8, wide * 0.4),
                    STEEL,
                );
                g.rod(
                    c + v(-0.07, 0.0, 0.22),
                    c + v(0.07, 0.0, 0.22),
                    0.020,
                    GUNMETAL,
                );
            }
            // A welding iron.
            let e = r + v(0.45, 0.10, 0.70).unit().times(0.30);
            g.rod(r - v(0.0, 0.0, 0.05), e, 0.032, STEEL);
            g.ball(e, 0.050, CYAN);
        }
        "MEAEGIS" => {
            // The shield bearer: a door of ship's plate with a sight slit.
            trousers(&mut g, 0.082, NAVY);
            vest(&mut g, STEEL, DRILL, 0.155);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.21 * s, 0.78), 0.095, PAINT);
            }
            helmet(&mut g, STEEL, CYAN);
            let (r, l) = g.arms(0.062, NAVY, GLOVE);
            let c = l + v(0.11, 0.13, -0.17);
            // Rimmed in blue light, its middle in the owner's paint, and dark
            // behind.
            g.slab(
                c + v(-0.045, 0.0, -0.45),
                c + v(-0.045, 0.0, 0.45),
                (0.034, 0.24),
                (0.034, 0.24),
                GUNMETAL,
            );
            // Ribs and a padded strap on its back.
            for z in [-0.30, 0.02, 0.34] {
                g.slab(
                    c + v(-0.085, 0.0, z - 0.03),
                    c + v(-0.085, 0.0, z + 0.03),
                    (0.026, 0.20),
                    (0.026, 0.20),
                    STEEL,
                );
            }
            g.slab(
                c + v(-0.105, 0.0, -0.18),
                c + v(-0.105, 0.0, 0.22),
                (0.024, 0.055),
                (0.024, 0.055),
                LEATHER,
            );
            for (h, w, x, tone) in [
                (0.47, 0.255, 0.0, CYAN),
                (0.44, 0.225, 0.028, STEEL),
                (0.25, 0.170, 0.056, PAINT),
            ] {
                g.slab(
                    c + v(x, 0.0, -h),
                    c + v(x, 0.0, h),
                    (0.030, w),
                    (0.030, w),
                    tone,
                );
            }
            g.slab(
                c + v(0.07, 0.0, 0.29),
                c + v(0.07, 0.0, 0.35),
                (0.030, 0.14),
                (0.030, 0.14),
                SOOT,
            );
            // The Compact's ring stands on it as a boss, over a dark bar.
            g.slab(
                c + v(0.074, 0.0, -0.25),
                c + v(0.074, 0.0, 0.25),
                (0.020, 0.035),
                (0.020, 0.035),
                STEEL,
            );
            g.rod(
                c + v(0.05, 0.0, -0.02),
                c + v(0.100, 0.0, -0.02),
                0.135,
                CHROME,
            );
            g.rod(
                c + v(0.06, 0.0, -0.02),
                c + v(0.108, 0.0, -0.02),
                0.088,
                SOOT,
            );
            g.ball(c + v(0.09, 0.0, -0.02), 0.055, CYAN);
            let e = r + d.times(0.26);
            g.rod(r - d.times(0.06), e, 0.040, GUNMETAL);
            g.ball(e, 0.034, CYAN);
            g.flash(e, d, CYAN);
        }
        "MEAUREL" => {
            // The champion: an officer's greatcoat in the owner's colour, a
            // collar of radar and a rifle meant for ships.
            g.legs(0.064, NAVY, BOOT);
            g.skirts(0.13, 0.52, 0.20, 0.135, DRILL);
            g.trunk(v(0.0, 0.0, 0.46), v(0.0, 0.0, 0.80), 0.115, 0.160, PAINT);
            g.rod(v(0.0, 0.0, 0.50), v(0.0, 0.0, 0.55), 0.138, GUNMETAL);
            // Dark lapels, a strap across and a white collar.
            for s in [-1.0, 1.0] {
                g.limb(
                    &[v(0.125, 0.015 * s, 0.56), v(0.150, 0.085 * s, 0.79)],
                    0.020,
                    0.044,
                    NAVY,
                );
            }
            g.limb(
                &[
                    v(0.150, -0.11, 0.56),
                    v(0.172, 0.02, 0.68),
                    v(0.12, 0.14, 0.80),
                ],
                0.024,
                0.024,
                GUNMETAL,
            );
            for s in [-1.0, 1.0] {
                g.cone(
                    v(0.02, 0.15 * s, 0.80),
                    v(-0.02, 0.28 * s, 0.84),
                    0.085,
                    0.050,
                    CHROME,
                );
            }
            g.ball(v(0.037, 0.0, 0.917), 0.098, SKIN);
            g.ball(v(-0.02, 0.0, 0.96), 0.11, soft(0.61, 0.208, 0.071));
            g.rod(v(0.121, -0.099, 0.958), v(0.121, 0.099, 0.958), 0.033, CYAN);
            let halo = |i: usize| {
                let a = -0.4 + i as f32 * 0.49;
                v(-0.13, 0.22 * a.cos(), 0.92 + 0.22 * a.sin())
            };
            for i in 0..8 {
                g.rod(halo(i), halo(i + 1), 0.032, CHROME);
            }
            for i in [0, 4, 8] {
                g.ball(halo(i), 0.046, CYAN);
            }
            let (r, _) = g.arms(0.054, PAINT, GLOVE);
            let e = r + d.times(0.86);
            g.rod(r - d.times(0.30), r + d.times(0.16), 0.052, GUNMETAL);
            g.rod(r + d.times(0.14), e, 0.032, CHROME);
            for k in [0.30, 0.46, 0.62] {
                g.rod(r + d.times(k), r + d.times(k + 0.06), 0.054, GUNMETAL);
            }
            g.ball(e, 0.050, CYAN);
            g.flash(e, d, CYAN);
        }
        "KISTOKE" => {
            // The stoker: a long coat, a pot helmet and a drum shotgun.
            g.legs(0.081, SOOTY, BOOT);
            coat(&mut g, COAT, 0.164);
            g.trunk(v(0.0, 0.0, 0.66), v(0.0, 0.0, 0.82), 0.170, 0.150, PAINT);
            pot(&mut g, PAINT, None);
            // A scarf over the mouth, as in his portrait, and two spare
            // drums on the back of a boxy leather ammunition pack.
            g.cone(
                v(0.03, 0.0, 0.806),
                v(0.052, 0.0, 0.913),
                0.153,
                0.138,
                PAINT,
            );
            g.slab(
                v(-0.19, 0.0, 0.476),
                v(-0.21, 0.0, 0.822),
                (0.102, 0.154),
                (0.082, 0.134),
                LEATHER,
            );
            for z in [0.568, 0.744] {
                let at = |y| v(-0.273, y, z);
                g.rod(at(-0.153), at(0.153), 0.091, SOOT);
                g.rod(at(-0.105), at(0.105), 0.094, OXIDE);
                for s in [-1.0, 1.0] {
                    g.rod(at(0.151 * s), at(0.16 * s), 0.069, IRON);
                }
            }
            belts(&mut g, 0.158);
            // The shotgun hangs low and level, clear of the helmet.
            let d = if pose.arms == Arms::Carry {
                v(0.801, 0.613, 0.04).unit()
            } else {
                d
            };
            let grip = v(0.147, -0.146, 0.548 + 0.036 * pose.stride);
            let carry = (pose.arms == Arms::Carry).then_some((grip, grip + d.times(0.374)));
            let (r, _) = g.sleeves(0.075, COAT, SOOT, carry);
            for s in [-1.0, 1.0] {
                let a = v(0.0, 0.201 * s, 0.68);
                g.slab(
                    a,
                    a + v(0.0, 0.0, 0.16),
                    (0.112, 0.091),
                    (0.08, 0.068),
                    PAINT,
                );
                g.rod(a, a + v(0.0, 0.0, 0.032), 0.119, OXIDE);
            }
            let e = r + d.times(0.673);
            g.rod(r - d.times(0.30), r - d.times(0.02), 0.066, WOOD);
            g.rod(r - d.times(0.04), e, 0.062, GUNMETAL);
            g.rod(
                r + d.times(0.10) - v(0.0, 0.0, 0.05),
                r + d.times(0.18) - v(0.0, 0.0, 0.05),
                0.130,
                STEEL,
            );
            g.rod(e - d.times(0.132), e, 0.086, IRON);
            g.rod(e, e + d.times(0.017), 0.062, SOOT);
            g.flash(e, d, EMBER);
        }
        "KIBOIL" => {
            // The rocketeer: a stovepipe as long as a man, a finned rocket
            // showing at its mouth.
            g.legs(0.078, SOOTY, BOOT);
            coat(&mut g, CANVAS, 0.150);
            belts(&mut g, 0.158);
            g.rod(v(0.02, 0.0, 0.60), v(0.02, 0.0, 0.76), 0.160, IRON);
            pot(&mut g, IRON, Some(EMBER));
            let up = if aiming { 0.17 } else { 0.40 };
            let (side, c) = if aiming {
                (0.0, v(-0.02, -0.208, 0.833))
            } else {
                (-0.041, v(-0.018, -0.228, 0.808))
            };
            let d = g.level(v(1.0, side, up).unit());
            g.launcher(c, d, CANVAS);
            g.ball(v(0.0, 0.19, 0.769), 0.105, PAINT);
            g.rod(c - d.times(0.41), c + d.times(0.44), 0.082, STEEL);
            for k in [-0.43, -0.12, 0.38] {
                g.rod(c + d.times(k), c + d.times(k + 0.066), 0.098, GUNMETAL);
            }
            g.rod(c + d.times(0.01), c + d.times(0.267), 0.089, PAINT);
            g.rod(c + d.times(0.435), c + d.times(0.49), 0.085, BRASS);
            g.cone(c + d.times(0.475), c + d.times(0.667), 0.089, 0.008, PAINT);
            // Spare rockets on the back.
            g.slab(
                v(-0.22, 0.04, 0.36),
                v(-0.22, 0.04, 0.60),
                (0.09, 0.20),
                (0.09, 0.20),
                LEATHER,
            );
            for s in [-0.09, 0.04, 0.17] {
                g.rod(v(-0.22, s, 0.44), v(-0.24, s, 0.84), 0.060, OXIDE);
                g.cone(v(-0.24, s, 0.84), v(-0.25, s, 1.00), 0.060, 0.006, PAINT);
            }
            if g.pose.flash && g.pose.pitch.abs() < 0.5 {
                // A cone of fire that frays into smoke.
                for i in 0..12 {
                    let k = i as f32 / 11.0;
                    let q = |j: i32| crate::solid::noise(i, j, 83) - 0.5;
                    let off = v(0.0, 0.34 * k * q(1), 0.34 * k * q(2));
                    let r = (0.045 + 0.075 * k) * (0.7 + 0.7 * (q(3) + 0.5));
                    let tone = match i {
                        0..4 => FLARE,
                        4..8 => EMBER,
                        _ => IRON,
                    };
                    g.ball(c - d.times(0.45 + 0.50 * k) + off, r, tone);
                }
            }
            g.flash(c + d.times(0.66), d, EMBER);
        }
        "KIFITTER" => {
            // The engineer: a leather apron, a chimney on the back and a
            // wrench as long as the fitter.
            g.legs(0.072, soft(0.20, 0.23, 0.27), BOOT);
            g.trunk(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.80), 0.140, 0.150, HIVIS);
            g.rod(v(0.0, 0.0, 0.66), v(0.0, 0.0, 0.76), 0.162, PAINT);
            g.trunk(v(0.07, 0.0, 0.24), v(0.05, 0.0, 0.64), 0.140, 0.118, HIDE);
            // Tools in the apron's pocket.
            for s in [-0.06, 0.0, 0.06] {
                g.rod(v(0.17, s, 0.42), v(0.17, s, 0.56), 0.022, STEEL);
            }
            g.rod(v(-0.20, 0.0, 0.44), v(-0.20, 0.0, 0.76), 0.115, PAINT);
            g.rod(v(-0.20, 0.0, 0.695), v(-0.20, 0.0, 0.768), 0.121, IRON);
            g.rod(v(-0.20, 0.0, 0.755), v(-0.20, 0.0, 0.775), 0.080, EMBER);
            g.rod(v(-0.27, 0.06, 0.72), v(-0.27, 0.06, 1.08), 0.034, GUNMETAL);
            pot(&mut g, HIVIS, Some(EMBER));
            let (r, _) = g.arms(0.056, HIVIS, SOOT);
            for s in [-1.0, 1.0] {
                g.ball(v(0.0, 0.183 * s, 0.765), 0.082, PAINT);
            }
            let d = if raised {
                d
            } else {
                v(0.602, -0.072, 1.0).unit()
            };
            let e = r + d.times(0.61);
            g.rod(r - d.times(0.26), e, 0.048, CHROME);
            g.rod(r - d.times(0.27), r + d.times(0.115), 0.048, PAINT);
            for s in [-1.0, 1.0] {
                g.limb(
                    &[e, e + v(0.0, 0.12 * s, 0.06), e + v(0.02, 0.097 * s, 0.19)],
                    0.049,
                    0.040,
                    CHROME,
                );
            }
        }
        "KIBURN" => {
            // The burner: a furnaceman's suit between two great bottles.
            g.legs(0.090, SOOTY, BOOT);
            g.trunk(v(0.0, 0.0, 0.30), v(0.0, 0.0, 0.82), 0.200, 0.185, SOOT);
            g.trunk(v(0.07, 0.0, 0.28), v(0.08, 0.0, 0.72), 0.150, 0.130, HIDE);
            g.rod(v(0.0, 0.0, 0.72), v(0.0, 0.0, 0.82), 0.200, IRON);
            // A welder's mask with a burning slit.
            g.ball(v(0.0, 0.0, 0.94), 0.140, IRON);
            g.cone(v(0.05, 0.0, 0.84), v(0.07, 0.0, 1.00), 0.10, 0.12, GUNMETAL);
            g.limb(
                &[
                    v(0.17, -0.07, 0.95),
                    v(0.19, 0.0, 0.95),
                    v(0.17, 0.07, 0.95),
                ],
                0.028,
                0.028,
                EMBER,
            );
            for s in [-0.13, 0.13] {
                g.rod(v(-0.26, s, 0.38), v(-0.26, s, 0.94), 0.118, PAINT);
                g.ball(v(-0.26, s, 0.94), 0.115, PAINT);
                g.rod(v(-0.26, s, 0.60), v(-0.26, s, 0.66), 0.128, GUNMETAL);
                g.rod(v(-0.26, s, 1.03), v(-0.26, s, 1.12), 0.035, BRASS);
            }
            let (r, _) = g.arms(0.070, SOOT, HIDE);
            for s in [-1.0, 1.0] {
                g.ball(v(-0.02, 0.19 * s, 0.734), 0.109, PAINT);
                g.ball(v(-0.026, 0.19 * s, 0.81), 0.074, IRON);
            }
            g.limb(
                &[v(-0.22, -0.24, 0.50), v(-0.02, -0.32, 0.42), r],
                0.032,
                0.032,
                RUBBER,
            );
            let e = r + d.times(0.54);
            g.rod(r - d.times(0.1), e, 0.038, GUNMETAL);
            g.cone(e - d.times(0.08), e, 0.040, 0.075, BRASS);
            // The pilot flame never goes out.
            g.ball(e + d.times(0.03), 0.045, FLARE);
            if g.pose.flash {
                // A jet that licks and tears, and rolls up in smoke.
                for i in 1..15 {
                    let k = i as f32 / 14.0;
                    let q = |j: i32| crate::solid::noise(i, j, 77) - 0.5;
                    let off = v(0.0, 0.30 * k * q(1), 0.30 * k * q(2) + 0.16 * k * k);
                    let r = (0.030 + 0.115 * k) * (0.75 + 0.7 * (q(3) + 0.5));
                    let tone = match i {
                        0..5 => FLARE,
                        5..11 => EMBER,
                        _ => SOOT,
                    };
                    g.ball(e + d.times(0.72 * k) + off, r, tone);
                }
            }
        }
        "KIFOREM" => {
            // The champion: a giant in a greatcoat with a steam hammer.
            g.legs(0.100, SOOTY, BOOT);
            g.skirts(0.17, 0.54, 0.265, 0.215, SHEEP);
            g.trunk(v(0.0, 0.0, 0.42), v(0.0, 0.0, 0.70), 0.175, 0.225, SHEEP);
            g.ball(v(0.0, 0.0, 0.70), 0.215, SHEEP);
            // A breastplate with a gauge in it.
            g.slab(
                v(0.13, 0.0, 0.58),
                v(0.15, 0.0, 0.78),
                (0.055, 0.12),
                (0.045, 0.14),
                STEEL,
            );
            g.rod(v(0.0, 0.0, 0.50), v(0.0, 0.0, 0.57), 0.222, SOOT);
            // Shoulder boards of plate over a fur collar, a bandolier and a
            // brass buckle.
            for s in [-1.0, 1.0] {
                let (a, b) = (v(0.0, 0.23 * s, 0.76), v(0.0, 0.22 * s, 0.88));
                g.slab(a, b, (0.115, 0.085), (0.090, 0.065), PAINT);
                g.slab(
                    a - v(0.0, 0.0, 0.03),
                    a,
                    (0.12, 0.09),
                    (0.12, 0.09),
                    GUNMETAL,
                );
            }
            g.rod(v(0.0, 0.0, 0.82), v(0.0, 0.0, 0.88), 0.150, HIDE);
            g.limb(
                &[
                    v(0.16, 0.14, 0.80),
                    v(0.19, 0.0, 0.68),
                    v(0.165, -0.15, 0.56),
                ],
                0.026,
                0.026,
                LEATHER,
            );
            g.slab(
                v(0.165, 0.0, 0.49),
                v(0.165, 0.0, 0.58),
                (0.025, 0.05),
                (0.025, 0.05),
                BRASS,
            );
            // A furnace door glows in the breastplate.
            g.slab(
                v(0.185, 0.0, 0.63),
                v(0.190, 0.0, 0.73),
                (0.020, 0.062),
                (0.020, 0.062),
                EMBER,
            );
            g.ball(v(0.056, 0.0, 0.955), 0.122, SKIN.dim(1.19));
            g.ball(v(0.07, 0.0, 0.90), 0.075, soft(0.16, 0.11, 0.08));
            // A peaked cap with a badge.
            g.cone(v(-0.01, 0.0, 1.01), v(-0.03, 0.0, 1.10), 0.112, 0.150, SOOT);
            g.rod(v(-0.01, 0.0, 1.005), v(-0.01, 0.0, 1.030), 0.118, PAINT);
            g.rod(v(0.05, 0.0, 1.005), v(0.06, 0.0, 1.015), 0.110, GUNMETAL);
            g.ball(v(0.124, 0.0, 1.065), 0.042, GILT);
            // The hammer's boiler smokes on the back.
            g.rod(v(-0.28, 0.0, 0.42), v(-0.28, 0.0, 0.84), 0.13, IRON);
            g.rod(v(-0.28, 0.0, 0.518), v(-0.28, 0.0, 0.665), 0.141, PAINT);
            g.rod(v(-0.30, 0.08, 0.80), v(-0.30, 0.08, 1.16), 0.040, GUNMETAL);
            g.rod(v(-0.30, 0.08, 1.095), v(-0.30, 0.08, 1.16), 0.056, BRASS);
            let (r, _) = g.arms(0.085, SHEEP, GLOVE);
            let d = match pose.arms {
                Arms::Aim(k) => g.level(v(1.0, 0.0, 1.0 - 8.0 * k).unit()),
                _ => v(0.54, -0.51, 0.925).unit(),
            };
            let e = r + d.times(0.60);
            g.rod(r - d.times(0.25), e, 0.042, GUNMETAL);
            let across = V(0.0, 1.0, 0.0).cross(d).unit();
            g.rod(
                e - across.times(0.245),
                e + across.times(0.245),
                0.121,
                IRON,
            );
            g.rod(
                e - across.times(0.069),
                e + across.times(0.069),
                0.132,
                PAINT,
            );
            for s in [-1.0, 1.0] {
                g.rod(
                    e + across.times(0.19 * s),
                    e + across.times(0.26 * s),
                    0.14,
                    GUNMETAL,
                );
                g.rod(
                    e + across.times(0.155 * s),
                    e + across.times(0.19 * s),
                    0.137,
                    BRASS,
                );
                g.rod(
                    e + across.times(0.258 * s),
                    e + across.times(0.278 * s),
                    0.109,
                    STEEL,
                );
            }
            g.flash(e, d, EMBER);
        }
        "VCACOLY" => {
            // The soldier of the Choir: a rubber coat, a hood over a mask
            // with two green eyes, and a lance with an ampoule of acid.
            g.legs(0.060, BONE, BOOT);
            g.skirts(0.155, 0.54, 0.202, 0.121, PATINA);
            g.skirts(0.275, 0.54, 0.182, 0.138, PAINT);
            g.trunk(v(0.0, 0.0, 0.46), v(0.0, 0.0, 0.80), 0.124, 0.146, BONE);
            g.trunk(v(0.04, 0.0, 0.54), v(0.04, 0.0, 0.80), 0.108, 0.124, PAINT);
            g.rod(v(0.0, 0.0, 0.50), v(0.0, 0.0, 0.545), 0.136, BRASS);
            // A heavy cowl falls to a point between the shoulder blades.
            // A brass edge sets the opening off from the dark mask.
            g.cone(
                v(-0.048, 0.0, 0.914),
                v(-0.357, 0.0, 1.034),
                0.166,
                0.024,
                PATINA,
            );
            g.cone(
                v(-0.132, 0.0, 0.925),
                v(-0.302, 0.0, 0.712),
                0.151,
                0.074,
                SOOT,
            );
            g.rod(v(-0.02, 0.0, 0.914), v(0.043, 0.0, 0.924), 0.169, BONE);
            mask(&mut g, PATINA);
            // A pale guard on the lance arm. Its dark rim isolates the hood
            // when the cloth and the ground are both green.
            g.cone(
                v(-0.035, 0.0, 0.76),
                v(0.0, 0.0, 0.865),
                0.19,
                0.133,
                RUBBER,
            );
            for s in [-1.0, 1.0] {
                let shoulder = v(0.0, 0.18 * s, 0.769);
                g.ball(shoulder, 0.101, PAINT);
                if s < 0.0 {
                    g.ball(shoulder + v(-0.01, -0.024, 0.038), 0.098, BONE.dim(1.39));
                }
            }
            pack(&mut g, PATINA, 0.095);
            // The lance rides upright at the side. It drops level to fire.
            let d = if pose.arms == Arms::Carry {
                v(0.34, 0.34, 0.90).unit()
            } else {
                d
            };
            let grip = v(0.213, -0.168, 0.474 + 0.021 * pose.stride);
            let carry = (pose.arms == Arms::Carry).then_some((grip, grip + d.times(0.244)));
            let (r, _) = g.sleeves(0.055, BONE, SOOT, carry);
            let e = r + d.times(0.63);
            g.rod(r - d.times(0.36), e, 0.041, COPPER);
            g.rod(r + d.times(0.16), r + d.times(0.40), 0.074, SAP);
            for k in [0.13, 0.39] {
                g.rod(r + d.times(k), r + d.times(k + 0.05), 0.086, BRASS);
            }
            g.cone(e - d.times(0.077), e + d.times(0.20), 0.075, 0.006, BONE);
            g.flash(e + d.times(0.10), d, SAP);
        }
        "VCSPIT" => {
            // The acid mortar: a copper still on the back, its throat over
            // one shoulder.
            g.legs(0.066, SLIME, BOOT);
            g.trunk(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.78), 0.130, 0.145, SLIME);
            g.rod(v(0.0, 0.0, 0.58), v(0.0, 0.0, 0.765), 0.150, PAINT);
            mask(&mut g, PATINA);
            let up = if aiming { 0.35 } else { 0.75 };
            // At rest the horn stands up beside the head.
            let d = if aiming {
                g.level(v(1.0 - up * 0.6, 0.0, up).unit())
            } else {
                v(-0.22, -0.5, 0.92).unit()
            };
            let c = v(-0.144, -0.139, 0.799);
            g.ball(c, 0.162, COPPER);
            g.rod(c - v(0.0, 0.0, 0.076), c + v(0.0, 0.0, 0.048), 0.17, PAINT);
            g.rod(
                c + v(-0.02, 0.24, -0.26),
                c + v(-0.02, 0.24, 0.10),
                0.082,
                SAP,
            );
            for z in [-0.28, -0.08, 0.10] {
                g.rod(
                    c + v(-0.02, 0.24, z),
                    c + v(-0.02, 0.24, z + 0.04),
                    0.096,
                    BRASS,
                );
            }
            g.cone(c, c + d.times(0.395), 0.094, 0.075, GUNMETAL);
            g.rod(c + d.times(0.194), c + d.times(0.253), 0.113, BRASS);
            g.cone(c + d.times(0.33), c + d.times(0.553), 0.083, 0.139, COPPER);
            g.rod(c + d.times(0.468), c + d.times(0.562), 0.146, PAINT);
            g.rod(c + d.times(0.55), c + d.times(0.577), 0.109, SOOT);
            g.ball(c + d.times(0.554), 0.068, SAP);
            g.flash(c + d.times(0.60), d, SAP);
            g.arms(0.050, SLIME, SOOT);
        }
        "VCGRAFT" => {
            // The engineer: a diver's copper helmet and two extra arms of
            // steel that fold over the shoulders.
            g.legs(0.068, OCHRE, BOOT);
            g.trunk(v(0.0, 0.0, 0.40), v(0.0, 0.0, 0.80), 0.140, 0.152, OCHRE);
            g.trunk(v(0.05, 0.0, 0.26), v(0.05, 0.0, 0.60), 0.130, 0.110, PAINT);
            g.rod(v(0.0, 0.0, 0.78), v(0.0, 0.0, 0.83), 0.150, BRASS);
            g.ball(v(0.0, 0.0, 0.94), 0.140, COPPER);
            g.rod(v(0.10, 0.0, 0.94), v(0.15, 0.0, 0.94), 0.085, BRASS);
            g.rod(v(0.14, 0.0, 0.94), v(0.155, 0.0, 0.94), 0.060, SAP);
            for s in [-1.0, 1.0] {
                g.rod(
                    v(0.02, 0.11 * s, 0.95),
                    v(0.03, 0.15 * s, 0.95),
                    0.045,
                    BRASS,
                );
            }
            g.rod(v(-0.20, 0.0, 0.46), v(-0.20, 0.0, 0.82), 0.118, PATINA);
            g.rod(v(-0.20, 0.0, 0.56), v(-0.20, 0.0, 0.73), 0.124, PAINT);
            let (_, l) = g.arms(0.054, OCHRE, SOOT);
            // A chest of grafts and vials in the left hand.
            let c = l + v(0.02, 0.05, -0.20);
            g.slab(
                c - v(0.0, 0.0, 0.09),
                c + v(0.0, 0.0, 0.09),
                (0.19, 0.085),
                (0.19, 0.085),
                PAINT,
            );
            g.slab(
                c - v(0.0, 0.0, 0.02),
                c + v(0.0, 0.0, 0.03),
                (0.195, 0.092),
                (0.195, 0.092),
                GUNMETAL,
            );
            let wave = if raised { 0.10 } else { 0.0 };
            for s in [-1.0, 1.0] {
                let a = v(-0.22, 0.10 * s, 0.80);
                // One is raised to look, the other low with a needle in it.
                let (low, on) = if s > 0.0 { (0.0, 0.0) } else { (0.34, 0.14) };
                let b = v(-0.16, 0.36 * s, 1.20 + wave - 0.6 * low);
                let c = v(0.26 + on, 0.32 * s, 1.16 + 2.0 * wave - low);
                let e = v(0.40 + on, 0.24 * s, 0.92 + 3.0 * wave - 0.9 * low);
                g.limb(&[a, b, c], 0.074, 0.062, BRASS);
                g.rod(c, e, 0.062, PATINA);
                for p in [b, c] {
                    g.ball(p, 0.084, PATINA);
                }
                g.ball(e, 0.074, if s > 0.0 { SAP } else { CHROME });
                if s > 0.0 {
                    // The jaws of a great spanner.
                    for t in [-1.0, 1.0] {
                        g.limb(
                            &[
                                e,
                                e + v(0.08, 0.10 * t, -0.03),
                                e + v(0.22, 0.07 * t, -0.08),
                            ],
                            0.044,
                            0.036,
                            CHROME,
                        );
                    }
                }
                if s < 0.0 {
                    g.rod(e, e + v(0.20, 0.0, -0.02), 0.052, SAP);
                    g.cone(
                        e + v(0.20, 0.0, -0.02),
                        e + v(0.42, 0.0, -0.05),
                        0.030,
                        0.006,
                        CHROME,
                    );
                }
            }
        }
        "VCCANTOR" => {
            // The champion: a tall mask under a cowl, organ pipes on the
            // back, a bell on a staff.
            g.trunk(v(-0.02, 0.0, 0.03), v(0.0, 0.0, 0.56), 0.225, 0.13, SLIME);
            g.trunk(v(0.10, 0.0, 0.08), v(0.05, 0.0, 0.80), 0.150, 0.10, PAINT);
            // A stole with dark folds, edged in brass.
            for (y, r, tone) in [
                (-0.115, 0.022, BRASS),
                (0.0, 0.026, SLIME),
                (0.115, 0.022, BRASS),
            ] {
                g.rod(v(0.235, y * 1.15, 0.09), v(0.150, 0.75 * y, 0.80), r, tone);
            }
            g.trunk(v(0.0, 0.0, 0.50), v(0.0, 0.0, 0.88), 0.130, 0.175, PAINT);
            for s in [-1.0, 1.0] {
                g.cone(
                    v(-0.01, 0.12 * s, 0.86),
                    v(-0.05, 0.32 * s, 0.90),
                    0.100,
                    0.040,
                    BRASS,
                );
            }
            g.ball(v(0.0, 0.0, 1.02), 0.115, SLIME);
            g.cone(
                v(-0.02, 0.0, 1.06),
                v(-0.10, 0.0, 1.30),
                0.105,
                0.015,
                PATINA,
            );
            g.cone(v(0.07, 0.0, 0.84), v(0.08, 0.0, 1.10), 0.050, 0.112, GILT);
            g.ball(v(0.07, 0.0, 1.11), 0.112, GILT);
            for s in [-1.0, 1.0] {
                g.ball(v(0.175, 0.050 * s, 1.08), 0.032, SAP);
            }
            for i in 0..5 {
                let y = 0.105 * (i as f32 - 2.0);
                let h = 1.42 - 0.16 * (i as f32 - 2.0).abs();
                g.rod(v(-0.215, y, 0.60), v(-0.225, y, 0.92), 0.058, PAINT);
                g.rod(v(-0.20, y, 0.62), v(-0.24, y, h), 0.046, BRASS);
                g.rod(v(-0.237, y, h - 0.04), v(-0.24, y, h), 0.058, COPPER);
            }
            let (r, l) = g.arms(0.054, SLIME, SOOT);
            let d = if aiming {
                g.level(v(0.9, 0.0, 0.5).unit())
            } else {
                v(0.225, -0.26, 1.0).unit()
            };
            let e = r + d.times(0.70);
            g.rod(r - d.times(0.40), e, 0.034, BRASS);
            g.cone(e, e - v(0.0, 0.0, 0.20), 0.05, 0.116, COPPER);
            g.rod(e - v(0.0, 0.0, 0.142), e - v(0.0, 0.0, 0.196), 0.124, GILT);
            g.ball(e - v(0.0, 0.0, 0.228), 0.063, SAP);
            g.ball(l + v(0.10, 0.0, 0.05), 0.066, SAP);
            g.flash(e, d, SAP);
        }
        "CVMAN" | "CVWOMAN" | "CVWORK" => {
            let (top, legs, hair) = match id {
                "CVMAN" => (
                    soft(0.30, 0.36, 0.45),
                    soft(0.20, 0.22, 0.27),
                    soft(0.18, 0.12, 0.08),
                ),
                "CVWOMAN" => (
                    soft(0.33, 0.38, 0.27),
                    soft(0.18, 0.17, 0.16),
                    soft(0.32, 0.17, 0.09),
                ),
                _ => (soft(0.70, 0.66, 0.58), soft(0.24, 0.31, 0.42), OCHRE),
            };
            g.legs(0.056, legs, BOOT);
            g.trunk(v(0.0, 0.0, 0.44), v(0.0, 0.0, 0.80), 0.105, 0.130, top);
            match id {
                // A long coat over a shirt and tie, and a hat.
                "CVMAN" => {
                    g.trunk(v(0.0, 0.0, 0.24), v(0.0, 0.0, 0.50), 0.150, 0.112, top);
                    g.cone(
                        v(0.055, 0.0, 0.60),
                        v(0.060, 0.0, 0.80),
                        0.050,
                        0.075,
                        soft(0.72, 0.70, 0.64),
                    );
                    g.cone(v(-0.01, 0.0, 0.97), v(-0.01, 0.0, 1.05), 0.090, 0.075, top);
                    g.rod(v(0.0, 0.0, 0.965), v(0.0, 0.0, 0.98), 0.145, top);
                }
                // A coat with a pale scarf.
                "CVWOMAN" => {
                    g.trunk(v(0.0, 0.0, 0.20), v(0.0, 0.0, 0.54), 0.170, 0.105, top);
                    g.rod(
                        v(0.0, 0.0, 0.78),
                        v(0.0, 0.0, 0.84),
                        0.090,
                        soft(0.74, 0.68, 0.56),
                    );
                    g.ball(v(-0.05, 0.0, 0.90), 0.095, hair);
                }
                // Dungarees and a cloth cap.
                _ => {
                    g.trunk(v(0.03, 0.0, 0.46), v(0.03, 0.0, 0.72), 0.095, 0.090, legs);
                }
            }
            g.ball(v(0.01, 0.0, 0.91), 0.085, SKIN);
            g.ball(v(-0.02, 0.0, 0.945), 0.090, hair);
            g.arms(0.046, top, SKIN);
        }
        _ => panic!("no infantry {id}"),
    }
    model
}

const FLARE: Mat = glow(1.0, 0.72, 0.18);

/// The yellow by which an engineer is known on every side.
const SAFETY: Mat = soft(0.64, 0.51, 0.17);

/// The ochre oilskin of a road mender.
const HIVIS: Mat = soft(0.76, 0.50, 0.14);

/// Legs in cloth with knee guards, boots and a belt.
fn trousers(g: &mut Rig<'_>, r: f32, m: Mat) {
    g.legs(r, m, BOOT);
    for s in [-1.0, 1.0] {
        let u = g.pose.stride * s;
        let (a, b) = (
            V(u * 0.20 + 0.085, 0.095 * s, 0.215),
            V(u * 0.18 + 0.085, 0.095 * s, 0.31),
        );
        g.slab(a, b, (r * 0.55, r * 0.8), (r * 0.5, r * 0.7), GUNMETAL);
    }
    g.rod(V(0.0, 0.0, 0.43), V(0.0, 0.0, 0.48), 0.128, SOOT);
    // Pouches on the belt.
    for s in [-1.0, 1.0] {
        let c = V(0.07, 0.115 * s, 0.41);
        g.slab(
            c,
            c + V(0.0, 0.0, 0.085),
            (0.045, 0.036),
            (0.045, 0.036),
            LEATHER,
        );
    }
}

/// A flak vest `m` over a tunic, with shoulder plates.
fn vest(g: &mut Rig<'_>, m: Mat, under: Mat, r: f32) {
    g.trunk(
        V(0.0, 0.0, 0.46),
        V(0.0, 0.0, 0.56),
        r * 0.84,
        r * 0.90,
        under,
    );
    g.trunk(V(0.0, 0.0, 0.54), V(0.0, 0.0, 0.81), r * 0.98, r * 1.26, m);
    for s in [-1.0, 1.0] {
        let c = V(0.0, 0.175 * s, 0.75);
        g.slab(c, c + V(0.0, 0.0, 0.075), (0.070, 0.052), (0.052, 0.038), m);
        // Magazines on the chest.
        let c = V(r * 0.84, 0.05 * s, 0.57);
        g.slab(
            c,
            c + V(0.0, 0.0, 0.09),
            (0.026, 0.034),
            (0.022, 0.034),
            LEATHER,
        );
    }
    g.cone(V(0.0, 0.0, 0.79), V(0.0, 0.0, 0.85), r * 0.72, 0.062, under);
}

/// A rucksack with a bed roll.
fn pack(g: &mut Rig<'_>, m: Mat, r: f32) {
    g.slab(
        V(-0.17, 0.0, 0.51),
        V(-0.165, 0.0, 0.74),
        (r * 0.75, r * 1.15),
        (r * 0.65, r * 1.0),
        m,
    );
    g.rod(V(-0.17, -0.12, 0.77), V(-0.17, 0.12, 0.77), 0.052, HIDE);
}

/// The Compact's closed helmet: a shell, a neck guard and a visor slit.
fn helmet(g: &mut Rig<'_>, m: Mat, visor: Mat) {
    g.rod(V(0.0, 0.0, 0.81), V(0.01, 0.0, 0.89), 0.070, SOOT);
    g.ball(V(0.020, 0.0, 0.930), 0.094, SOOT);
    g.ball(V(-0.006, 0.0, 0.968), 0.120, m);
    g.cone(V(-0.03, 0.0, 0.885), V(-0.02, 0.0, 0.955), 0.118, 0.120, m);
    let rim = [
        V(0.085, -0.086, 0.96),
        V(0.131, 0.0, 0.958),
        V(0.085, 0.086, 0.96),
    ];
    g.limb(&rim, 0.052, 0.052, GUNMETAL);
    g.limb(&rim.map(|p| p + V(0.026, 0.0, 0.008)), 0.032, 0.032, visor);
    for s in [-1.0, 1.0] {
        g.ball(V(0.0, 0.114 * s, 0.924), 0.047, STEEL);
    }
}

/// The Combine's pot helmet over a face; `eyes` are goggles.
fn pot(g: &mut Rig<'_>, m: Mat, eyes: Option<Mat>) {
    g.rod(V(0.0, 0.0, 0.81), V(0.01, 0.0, 0.88), 0.066, SOOT);
    g.ball(V(0.036, 0.0, 0.919), 0.109, SKIN.dim(1.24));
    g.cone(V(0.0, 0.0, 0.965), V(-0.005, 0.0, 1.06), 0.118, 0.074, m);
    g.cone(V(-0.01, 0.0, 0.959), V(-0.01, 0.0, 0.994), 0.152, 0.121, m);
    g.ball(V(0.106, 0.0, 1.015), 0.032, BRASS);
    // A jaw dark with stubble.
    g.ball(V(0.081, 0.0, 0.868), 0.061, SKIN.dim(0.87));
    if let Some(e) = eyes {
        for s in [-1.0, 1.0] {
            g.ball(V(0.123, 0.05 * s, 0.931), 0.049, SOOT);
            g.ball(V(0.152, 0.05 * s, 0.94), 0.036, e);
        }
    }
}

/// A belted greatcoat.
fn coat(g: &mut Rig<'_>, m: Mat, r: f32) {
    g.skirts(0.21, 0.50, r * 1.20, r * 0.98, m);
    g.trunk(V(0.0, 0.0, 0.46), V(0.0, 0.0, 0.81), r * 0.96, r * 1.10, m);
    let belt = (r * 0.78, r * 1.06);
    g.slab(V(0.0, 0.0, 0.47), V(0.0, 0.0, 0.52), belt, belt, SOOT);
    let (front, s) = (r * 0.79, (0.014, 0.034));
    g.slab(V(front, 0.0, 0.465), V(front, 0.0, 0.525), s, s, BRASS);
    // A strap over one shoulder.
    g.limb(
        &[
            V(r * 0.80, 0.10, 0.79),
            V(r * 0.80, 0.0, 0.66),
            V(r * 0.72, -0.12, 0.53),
        ],
        0.020,
        0.020,
        LEATHER,
    );
}

/// The Choir's hooded gas mask with its two green eyes and its filter.
fn mask(g: &mut Rig<'_>, hood: Mat) {
    g.ball(V(-0.01, 0.0, 0.915), 0.112, hood);
    // A brass gorget and copper cups on the shoulders.
    g.cone(V(0.0, 0.0, 0.765), V(0.0, 0.0, 0.835), 0.150, 0.095, BRASS);
    for s in [-1.0, 1.0] {
        g.ball(V(0.0, 0.185 * s, 0.775), 0.070, hood);
    }
    g.ball(V(0.067, 0.0, 0.900), 0.091, RUBBER);
    for s in [-1.0, 1.0] {
        g.ball(V(0.113, 0.057 * s, 0.938), 0.056, BRASS);
        g.ball(V(0.148, 0.057 * s, 0.953), 0.042, SAP);
    }
    g.rod(V(0.10, 0.0, 0.862), V(0.191, 0.0, 0.840), 0.045, BRASS);
}

/// The Choir's hunting machine: a hound of brass and green plate.
fn hound(m: &mut Model, pose: Pose) {
    let u = pose.stride;
    // Dying, it folds onto its belly and its legs slide out from under it.
    let down = (pose.pitch.abs() / LIE).min(1.0);
    let low = 0.12 * pose.crouch + 0.10 * down;
    let z = |h: f32| (h - low) * (1.0 - 0.62 * down) + pose.lift;
    let lunge = if let Arms::Aim(k) = pose.arms {
        0.10 + k
    } else {
        0.0
    };
    // Haunch and chest joined by a bare spine with a piston beneath.
    m.ball(V(-0.26, 0.0, z(0.47)), V(0.17, 0.135, 0.145), PATINA);
    m.ball(V(0.18, 0.0, z(0.50)), V(0.22, 0.165, 0.175), PATINA);
    m.rod(V(-0.26, 0.0, z(0.54)), V(0.16, 0.0, z(0.58)), 0.055, BRASS);
    m.rod(V(-0.20, 0.0, z(0.42)), V(0.10, 0.0, z(0.42)), 0.032, CHROME);
    for x in [-0.16, -0.06, 0.04] {
        m.cone(
            V(x, 0.0, z(0.55)),
            V(x - 0.06, 0.0, z(0.72)),
            0.040,
            0.008,
            BRASS,
        );
    }
    // Shoulder plates and a saddle in the owner's colour.
    m.taper(
        V(-0.40, -0.13, z(0.545)),
        V(0.28, 0.26, 0.10),
        [0.06, 0.04, 0.06, 0.06],
        PAINT,
    );
    m.taper(
        V(0.02, -0.16, z(0.60)),
        V(0.32, 0.32, 0.10),
        [0.05, 0.09, 0.07, 0.07],
        PAINT,
    );
    // The head: a brass skull with trap jaws.
    let h = V(0.54 + lunge, 0.0, z(0.58));
    m.cone(V(0.30, 0.0, z(0.54)), h, 0.085, 0.080, GUNMETAL);
    let mut head = Model::new();
    head.ball(V(0.0, 0.0, 0.0), V(0.16, 0.150, 0.125), PATINA);
    // Ears of brass stand up and out.
    for s in [-1.0, 1.0] {
        head.cone(
            V(-0.05, 0.10 * s, 0.07),
            V(-0.12, 0.20 * s, 0.26),
            0.050,
            0.006,
            BRASS,
        );
    }
    head.cone(V(0.04, 0.0, 0.0), V(0.25, 0.0, -0.01), 0.088, 0.055, BRASS);
    head.ball(V(0.25, 0.0, 0.0), V(0.045, 0.055, 0.050), SOOT);
    let gape = if pose.flash { 0.09 } else { 0.03 };
    head.cone(
        V(0.04, 0.0, -0.075 - 0.4 * gape),
        V(0.23, 0.0, -0.075 - gape),
        0.066,
        0.038,
        GUNMETAL,
    );
    for s in [-1.0, 1.0] {
        head.ball(V(0.10, 0.095 * s, 0.055), V(0.046, 0.040, 0.046), SAP);
        for x in [0.14, 0.21] {
            head.cone(
                V(x, 0.062 * s, -0.02),
                V(x, 0.062 * s, -0.10),
                0.016,
                0.003,
                CHROME,
            );
        }
    }
    // The head is much too big for it, as befits its trade.
    m.add(&head.scale(1.42).at(h));
    for s in [-1.0, 1.0] {
        for (x, k) in [(0.22, 1.0), (-0.26, -1.0)] {
            let w = u * s * k;
            let hip = V(x, 0.17 * s, z(0.46));
            let knee = V(
                x + 0.10 * w - 0.08 + 0.06 * k * down,
                (0.26 + 0.10 * down) * s,
                z(0.27).max(0.06),
            );
            let toe = V(
                x + 0.22 * w + 0.03 + 0.16 * k * down,
                (0.28 + 0.22 * down) * s,
                0.035 + pose.lift,
            );
            m.ball(hip, V(0.062, 0.062, 0.062), BRASS);
            m.cone(hip, knee, 0.072, 0.053, PATINA);
            m.ball(knee, V(0.064, 0.064, 0.064), BRASS);
            m.cone(knee, toe, 0.042, 0.034, STEEL);
            m.cone(toe, toe + V(0.111, 0.0, -0.01), 0.044, 0.026, BRASS);
        }
    }
    // A flask of acid at the flank and a whip aerial for a tail.
    m.rod(V(-0.16, 0.11, z(0.44)), V(0.04, 0.14, z(0.44)), 0.045, SAP);
    limb(
        m,
        &[
            V(-0.42, 0.0, z(0.52)),
            V(-0.56, 0.05 * u, z(0.66)),
            V(-0.62, 0.14 * u, z(0.86)),
        ],
        0.026,
        0.012,
        GUNMETAL,
    );
    if pose.flash {
        m.ball(h + V(0.26, 0.0, -0.08), V(0.07, 0.08, 0.08), SAP);
    }
}

/// Equipment reaches highest at rest, at discharge or when raised
/// overhead, depending on how the figure carries it.
// spec: S-0601 claim 18 (one ring height for all poses)
pub(crate) fn ring_poses(id: &str) -> [Model; 3] {
    let raised = Pose {
        arms: Arms::Up(0.0),
        ..STAND
    };
    [STAND, firing(DISCHARGE, false), raised].map(|pose| figure(id, pose).scale(height(id)))
}

/// How tall a figure stands, in cells.
fn height(id: &str) -> f32 {
    match id {
        "MEAUREL" => 0.97,
        "VCCANTOR" => 0.88,
        "KIFOREM" => 0.87,
        "MEAEGIS" | "KIBURN" => 0.79,
        // The men of the line are met most, and must be read at a glance.
        "MEWARD" | "KISTOKE" | "VCACOLY" => 0.80,
        // Townsfolk are small beside their houses.
        _ if id.starts_with("CV") => 0.60,
        "VCHOUND" => 0.74,
        _ => 0.781,
    }
}

/// A block of the sprite: its sequence key, stages, whether it is drawn
/// from eight sides, and the pose of a stage from 0 to 1.
type Block = (&'static str, usize, bool, fn(f32) -> Pose);

const LIE: f32 = 1.45;

/// How far the chest is propped up in aiming from the ground.
const PROP: f32 = 0.60;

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
        // Civilians have both hands free for the suspension lines.
        ("CV", "Paradrop") => Pose {
            arms: Arms::Up(0.0),
            ..pose
        },
        // Raise the weapon and look along it.
        ("ME", "Idle2") => Pose {
            arms: Arms::Aim(0.0),
            twist: 0.5 * a.sin(),
            crouch: 0.0,
            pitch: 0.0,
            ..pose
        },
        // One fist to the hip and the gun to the sky.
        ("ME", "Cheer") => Pose {
            arms: Arms::Hail(a.sin()),
            twist: 0.25,
            ..pose
        },
        // A hit throws one arm up and the body half round.
        ("ME", "Die1") => Pose {
            arms: Arms::Flung(t),
            twist: 0.9 * t,
            ..pose
        },
        // Stamp and shake the gun.
        ("KI", "Cheer") => Pose {
            arms: Arms::Hail((2.0 * a).sin()),
            stride: 0.55 * a.sin(),
            crouch: 0.25 * (2.0 * a).sin().abs(),
            lift: 0.0,
            ..pose
        },
        ("KI", "Die3") => Pose {
            arms: Arms::Flung(1.0 - t),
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
        // Bow and rise together.
        ("VC", "Cheer") => Pose {
            arms: Arms::Up(a.sin()),
            pitch: 0.25 * a.sin(),
            crouch: 0.2,
            lift: 0.0,
            ..pose
        },
        // Fold up like a puppet.
        ("VC", "Die1") => Pose {
            arms: Arms::Carry,
            crouch: (t * 2.4).min(1.0),
            pitch: 1.45 * ((t - 0.25) * 1.9).clamp(0.0, 1.0).powf(1.3),
            twist: -0.8 * t,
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

// Both stances share a muzzle. Brace on one knee for the discharge
// and return to the elbows as the recoil subsides.
// spec: S-0107 claim 11 (shot stage), S-0313 claims 1-3 (one FLH per slot)
pub(crate) const FIRE_FRAME: usize = 2;
const FIRE_RISE: [f32; 6] = [0.20, 0.65, 1.0, 0.90, 0.53, 0.16];
const DISCHARGE: f32 = FIRE_FRAME as f32 / FIRE_RISE.len() as f32;

fn firing(t: f32, prone: bool) -> Pose {
    let stage = (t * FIRE_RISE.len() as f32).round() as usize;
    let recoil = if stage >= FIRE_FRAME { 1.0 - t } else { 0.0 };
    let pitch = 0.09 - 0.12 * recoil;
    let rise = if prone { FIRE_RISE[stage] } else { 1.0 };
    Pose {
        arms: Arms::Aim(0.10 * recoil),
        crouch: 0.22,
        stride: 0.55,
        pitch: pitch * rise + LIE * (1.0 - rise),
        kneel: if prone { rise } else { 0.0 },
        twist: 0.16,
        flash: stage == FIRE_FRAME,
        ..STAND
    }
}

// A shot can still be due while changing stance. Hold the weapon on
// target through that stage, without painting a flash into a move.
// spec: S-0107 claims 6, 8, 11 (uninterruptible kinds, completion after firing)
const CHANGE_STAGES: usize = FIRE_FRAME + 1;

fn change_stance(t: f32, down: bool) -> Pose {
    let stage = (t * CHANGE_STAGES as f32).round() as usize;
    if stage == FIRE_FRAME {
        return Pose {
            flash: false,
            ..firing(DISCHARGE, down)
        };
    }
    if down {
        Pose {
            pitch: 0.08 + 0.25 * t,
            crouch: 0.28 + 0.8 * t,
            arms: Arms::Aim(0.0),
            ..STAND
        }
    } else {
        firing(stage as f32 / FIRE_RISE.len() as f32, true)
    }
}

/// The blocks in file order.
const BLOCKS: [Block; 16] = [
    ("Ready", 1, true, |_| STAND),
    ("Walk", 8, true, walk),
    ("FireUp", FIRE_RISE.len(), true, |t| firing(t, false)),
    ("Prone", 1, true, |_| Pose {
        pitch: LIE,
        arms: Arms::Aim(0.0),
        ..STAND
    }),
    ("Down", CHANGE_STAGES, true, |t| change_stance(t, true)),
    ("Up", CHANGE_STAGES, true, |t| change_stance(t, false)),
    ("Crawl", 6, true, |t| Pose {
        pitch: LIE,
        stride: 0.8 * (t * std::f32::consts::TAU).sin(),
        twist: 0.18 * (t * std::f32::consts::TAU).cos(),
        arms: Arms::Aim(0.0),
        ..STAND
    }),
    ("FireProne", FIRE_RISE.len(), true, |t| firing(t, true)),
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
        arms: Arms::Flung((t * 7.0).sin()),
        ..STAND
    }),
    ("Cheer", 8, false, |t| Pose {
        arms: Arms::Up((t * std::f32::consts::TAU).sin()),
        lift: 0.10 * (t * std::f32::consts::TAU).sin().max(0.0),
        ..STAND
    }),
    // Keep the weapon across the body and clear of the silk.
    ("Paradrop", 1, false, |_| Pose {
        crouch: 0.20,
        pitch: 0.09,
        stride: 0.58,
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

// Leave space for the raised lance, the hammer and their shadows.
// The sprite writer crops individual frames around the painted pixels.
const W: i32 = 160;
const H: i32 = 160;

/// Turns a figure built ahead of +x to face the block `g`.
// spec: S-0107 (block g = 7 is north, falling clockwise)
fn turned(m: &Model, g: usize) -> Model {
    let a = (7 - g) as f32 * std::f32::consts::FRAC_PI_4;
    m.mirror_y().yaw(a - std::f32::consts::FRAC_PI_2)
}

/// Takes out single pixels that agree with none of those around them, so
/// that a man is a few clear patches and not a sprinkling. Keep fine
/// highlights and small team-colour details, even on a single pixel.
fn calm(p: &Picture) -> Picture {
    let mut out = p.clone();
    for y in 0..p.h {
        for x in 0..p.w {
            let c = p.get(x, y);
            if !(palette::HOUSE + 16..palette::LAMPS).contains(&c) || palette::light(c) > 0.64 {
                continue;
            }
            let round = [
                (0, -1),
                (-1, 0),
                (1, 0),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ]
            .map(|(dx, dy)| p.get(x + dx, y + dy));
            let kin = |a: u8, b: u8| a / 16 == b / 16 && a.abs_diff(b) < 5;
            if round.iter().any(|&o| kin(o, c)) {
                continue;
            }
            let body = |o: &&u8| **o != 0 && **o < palette::LAMPS;
            let best = round
                .iter()
                .filter(body)
                .max_by_key(|&&o| round.iter().filter(|&&q| kin(q, o)).count());
            if let Some(&o) = best.filter(|&&o| round.iter().filter(|&&q| kin(q, o)).count() >= 3) {
                out.set(x, y, o);
            }
        }
    }
    out
}

/// Picks out a figure's outline as a brush does: a light line where the sun
/// strikes it, a dark one on the far side.
fn edged(p: &Picture) -> Picture {
    let p = &calm(p);
    let mut out = p.clone();
    for y in 0..p.h {
        for x in 0..p.w {
            let c = p.get(x, y);
            let open = |dx: i32, dy: i32| p.get(x + dx, y + dy) == 0;
            let k = 2 * i32::from(open(0, -1)) + i32::from(open(-1, 0))
                - i32::from(open(1, 0))
                - i32::from(open(0, 1));
            if c != 0 && k != 0 {
                out.set(x, y, palette::step(c, k));
            }
        }
    }
    out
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
    sprite_scaled(id, 1)
}

/// Scaled variant of [`sprite`] for `glasnost-hd.mix` (`scale` in `1..=4`).
pub fn sprite_scaled(id: &str, scale: i32) -> Vec<u8> {
    let lens = Lens {
        figure: true,
        ..Lens::centred(W, H)
    }
    .scaled(scale);
    let views = views(id);
    let bodies = views.iter().map(|m| edged(&lens.body(m))).collect();
    let shadows = views.iter().map(|m| lens.shadow(m)).collect();
    sprite::shp_shadowed_scaled(bodies, shadows, scale)
}

fn on_shadow(m: &Model) -> Picture {
    let lens = Lens {
        figure: true,
        ..Lens::centred(W, H)
    };
    let mut p = lens.shadow(m);
    p.paste(&edged(&lens.body(m)), 0, 0);
    p
}

/// A standing figure for a scene, facing clockwise from map north.
pub(crate) fn standing(id: &str, facing: usize) -> Picture {
    let model = figure(id, STAND).scale(height(id));
    on_shadow(&turned(&model, 7 - facing))
}

/// A few pictures of a type: standing, walking, firing, prone, dying.
pub fn look(id: &str) -> Vec<Picture> {
    let k = height(id);
    let mut out = Vec::new();
    let mut one = |pose: Pose, g: usize| {
        let m = turned(&figure(id, pose).scale(k), g);
        out.push(on_shadow(&m));
    };
    one(STAND, 4);
    one(STAND, 5);
    one(STAND, 1);
    one(walk(0.25), 3);
    one(firing(DISCHARGE, false), 5);
    one(firing(DISCHARGE, true), 5);
    one(manner(id, "Die1", 0.45, (BLOCKS[10].3)(0.45)), 4);
    one(manner(id, "Cheer", 0.2, (BLOCKS[13].3)(0.2)), 4);
    out
}

const PSY_RISE: f32 = 0.55;

/// How far the psychic death lifts the figure and the light around it.
pub(crate) fn victim_lift(t: f32) -> f32 {
    PSY_RISE * t * height("MEWARD")
}

/// How a figure of the death animations looks at time `t` from 0 to 1.
pub fn victim(kind: &str, t: f32, facing: usize) -> Model {
    // A soldier in helmet and kit; the one that is thrown keeps his colours,
    // and those must be nobody's.
    let base = if kind == "POPMAN" { "CVMAN" } else { "MEWARD" };
    let pose = match kind {
        "BURNMAN" => Pose {
            // Beats at the flames.
            arms: Arms::Flung((t * std::f32::consts::TAU).sin()),
            twist: 0.5 * (t * std::f32::consts::TAU).cos(),
            ..walk(t)
        },
        "SHOCKED" => Pose {
            // Stiff, bent back, then dropped.
            arms: Arms::Flung((t * 40.0).sin()),
            stride: 0.45,
            pitch: -0.22
                + 0.10 * (t * 31.0).sin() * (1.0 - t)
                + (LIE + 0.2) * ((t - 0.75) * 4.0).clamp(0.0, 1.0),
            ..STAND
        },
        "PSYMAN" => Pose {
            // Hangs limp from an unseen thread.
            arms: Arms::Carry,
            pitch: 0.35 * t,
            crouch: 0.5 * t,
            lift: PSY_RISE * t,
            twist: t * 3.0,
            ..STAND
        },
        "POPMAN" => Pose {
            pitch: -LIE * t.min(1.0),
            lift: 1.1 * t * (1.0 - t),
            arms: Arms::Flung(1.0 - 2.0 * t),
            twist: 1.4 * t,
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
