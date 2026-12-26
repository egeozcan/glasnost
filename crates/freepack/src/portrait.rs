//! The soldiers' portraits: heads and busts for the sidebar icons.
//!
//! Faces are sculpted from a distance field, whose parts melt into each
//! other as flesh does; helmets, armour and weapons are ordinary models.
//! One unit is about the height of a face; x points ahead, y to the left and
//! z up, with the middle of the head at the origin.

use std::f32::consts::TAU;

use crate::buildings::{limb, ring};
use crate::cameo::Star;
use crate::palette::Rgb;
use crate::solid::{HOUSE, Mat, Model, Pattern, V, glow, mat, smooth, soft};

const PAINT: Mat = HOUSE.metal(0.55);
const STEEL: Mat = mat(0.46, 0.50, 0.53).metal(0.85);
const GUNMETAL: Mat = mat(0.20, 0.21, 0.23).metal(1.0);
const CHROME: Mat = mat(0.66, 0.69, 0.72).metal(1.0);
const IRON: Mat = mat(0.30, 0.29, 0.28).metal(0.8);
const BRASS: Mat = mat(0.60, 0.46, 0.22).metal(1.0);
const COPPER: Mat = mat(0.50, 0.27, 0.15).metal(0.9);
const PATINA: Mat = mat(0.20, 0.34, 0.31).metal(0.6);
const CYAN: Mat = glow(0.35, 0.92, 1.0);
const EMBER: Mat = glow(1.0, 0.50, 0.12);
const SAP: Mat = glow(0.38, 0.86, 0.22);
const NAVY: Mat = soft(0.22, 0.28, 0.35);
const COAT: Mat = soft(0.38, 0.28, 0.19);
const HIDE: Mat = soft(0.46, 0.34, 0.22);
const OCHRE: Mat = soft(0.66, 0.47, 0.18);
const SLIME: Mat = soft(0.14, 0.22, 0.18).metal(0.35);
const RUBBER: Mat = soft(0.13, 0.13, 0.13).metal(0.30);
const SOOT: Mat = soft(0.12, 0.11, 0.11);

/// How a portrait is staged.
pub struct Look {
    /// Which of the side's moods the sky has.
    pub mood: usize,
    /// The camera's bearing from straight ahead.
    pub bearing: f32,
    /// Its height, negative from below.
    pub height: f32,
    /// How far the camera leans.
    pub roll: f32,
    /// Explosions behind.
    pub blasts: &'static [(f32, f32, f32, f32)],
    /// Glare in front.
    pub flares: &'static [(f32, f32, f32, Rgb)],
}

/// What covers a head.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hat {
    None,
    /// A deep round shell with a brow and neck guard.
    Shell,
    /// A flat-brimmed pot.
    Pot,
    /// A peaked cap.
    Cap,
}

/// A face as a distance field.
#[derive(Clone, Debug)]
pub struct Flesh {
    skin: Rgb,
    hair: Rgb,
    /// How broad the jaw is.
    jaw: f32,
    /// How wide the mouth is open.
    shout: f32,
    /// How far the brows are drawn together, and one of them raised.
    scowl: f32,
    /// Length of the beard; 0 is clean.
    beard: f32,
    moustache: bool,
    /// Length of the hair; 0 is cropped.
    mane: f32,
    hat: Hat,
    shell: Mat,
    iris: Rgb,
    /// Size of the nose.
    nose: f32,
    /// How full the cheeks are.
    fat: f32,
    /// How deep age has cut.
    age: f32,
    /// How broad and how long the whole head is.
    build: (f32, f32),
    /// Painted lips, dark lashes and large eyes.
    glamour: bool,
    /// Whether a half mask of polished steel with burning eyes covers it.
    mask: bool,
}

fn melt(a: f32, b: f32, k: f32) -> f32 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}
fn carve(a: f32, b: f32, k: f32) -> f32 {
    -melt(-a, b, k)
}
fn egg(p: V, c: V, r: V) -> f32 {
    let p = p - c;
    let a = V(p.0 / r.0, p.1 / r.1, p.2 / r.2).len();
    let b = V(p.0 / (r.0 * r.0), p.1 / (r.1 * r.1), p.2 / (r.2 * r.2)).len();
    if b < 1e-6 {
        -r.2.min(r.1)
    } else {
        a * (a - 1.0) / b
    }
}
fn bone(p: V, a: V, b: V, r0: f32, r1: f32) -> f32 {
    let (pa, ba) = (p - a, b - a);
    let h = (pa.dot(ba) / ba.dot(ba)).clamp(0.0, 1.0);
    (pa - ba.times(h)).len() - (r0 + (r1 - r0) * h)
}

/// The parts that a face shows.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Skin,
    Lip,
    Eye,
    Hair,
    Brow,
    Shell,
    Trim,
    Mouth,
    Teeth,
}

impl Flesh {
    fn field(&self, w: V) -> (f32, Part) {
        let (wide, long) = self.build;
        let (d, part) = self.shape(V(w.0, w.1 / wide, w.2 / long));
        (d * wide.min(long).min(1.0), part)
    }

    /// The face before it is stretched to its build.
    fn shape(&self, w: V) -> (f32, Part) {
        let glam = self.glamour;
        let p = V(w.0, w.1.abs(), w.2);
        let v = |x: f32, y: f32, z: f32| V(x, y, z);
        // Skull, muzzle, jaw and cheekbones.
        let mut d = egg(p, v(-0.06, 0.0, 0.26), v(0.78, 0.60, 0.70));
        d = melt(d, egg(p, v(0.20, 0.0, -0.22), v(0.50, 0.44, 0.60)), 0.22);
        d = melt(
            d,
            egg(p, v(0.36, 0.0, -0.70), v(0.26, 0.25 * self.jaw, 0.17)),
            0.22,
        );
        d = melt(
            d,
            bone(
                p,
                v(0.02, 0.44 * self.jaw, -0.34),
                v(0.34, 0.22 * self.jaw, -0.70),
                0.13,
                0.12,
            ),
            0.16,
        );
        d = melt(d, egg(p, v(0.46, 0.33, -0.13), v(0.16, 0.14, 0.12)), 0.14);
        if self.fat > 0.0 {
            let k = 0.6 + 0.5 * self.fat;
            d = melt(
                d,
                egg(p, v(0.36, 0.33, -0.42), v(0.27 * k, 0.24 * k, 0.24 * k)),
                0.14,
            );
            d = melt(
                d,
                egg(p, v(0.16, 0.0, -0.86), v(0.34, 0.36, 0.20 * k)),
                0.16,
            );
        }
        // The brow hangs lower toward the nose when it scowls.
        let s = self.scowl;
        d = melt(
            d,
            bone(
                p,
                v(0.665, 0.09, 0.165 - 0.045 * s),
                v(0.52, 0.38, 0.19 + 0.05 * s),
                if glam { 0.040 } else { 0.075 },
                if glam { 0.035 } else { 0.060 },
            ),
            0.08,
        );
        d = carve(
            d,
            egg(p, v(0.735, 0.245, 0.02), v(0.14, 0.135, 0.095)),
            0.07,
        );
        // Neck.
        d = melt(
            d,
            bone(
                p,
                v(-0.18, 0.0, -0.40),
                v(-0.30, 0.0, -1.5),
                if glam { 0.29 } else { 0.40 },
                if glam { 0.34 } else { 0.46 },
            ),
            0.16,
        );
        // Nose.
        let nose = self.nose;
        d = melt(
            d,
            bone(
                p,
                v(0.68, 0.0, 0.08),
                v(0.81 + 0.10 * nose, 0.0, -0.22 - 0.05 * (nose - 1.0)),
                0.050 * nose.min(1.1),
                0.034 + 0.026 * nose,
            ),
            0.07,
        );
        d = melt(
            d,
            egg(
                p,
                v(0.74 + 0.08 * nose, 0.040 + 0.036 * nose, -0.245),
                v(0.080, 0.022 + 0.026 * nose, 0.024 + 0.026 * nose),
            ),
            0.05,
        );
        // Folds beside the mouth, and with age across the brow and under
        // the eyes.
        if !glam {
            let k = 0.010 + 0.022 * self.age;
            let fold = bone(p, v(0.80, 0.16, -0.27), v(0.62, 0.27, -0.55), k, k);
            d = carve(d, fold, 0.07);
        }
        if self.age > 0.5 {
            for (a, b) in [
                (v(0.74, 0.0, 0.31), v(0.60, 0.34, 0.33)),
                (v(0.72, 0.0, 0.42), v(0.58, 0.32, 0.43)),
                (v(0.70, 0.17, -0.12), v(0.60, 0.33, -0.10)),
            ] {
                d = carve(d, bone(p, a, b, 0.012, 0.010), 0.05);
            }
        }
        let mut part = Part::Skin;
        // Mouth.
        // Its corners hang when it scowls; a champion smiles with one side.
        let q = if glam {
            V(p.0, p.1, p.2 - 0.16 * (w.1 + 0.05))
        } else {
            V(p.0, p.1, p.2 + 0.45 * s * p.1 * p.1)
        };
        // Shut it is one hard line; a shout bares clenched teeth.
        let open = if self.shout > 0.25 {
            0.045 + 0.10 * self.shout
        } else {
            0.004
        };
        let mz = -0.475 - 0.05 * self.shout;
        let full = if glam { 0.150 } else { 0.225 };
        let lips = egg(
            q,
            v(0.650, 0.0, mz),
            v(
                if glam { 0.105 } else { 0.080 },
                full,
                if glam { 0.040 } else { 0.020 } + open * 0.95,
            ),
        );
        if lips < d + 0.012 && lips < 0.03 {
            part = Part::Lip;
        }
        d = melt(d, lips, 0.05);
        let hole = egg(q, v(0.76, 0.0, mz), v(0.20, 0.86 * full, open));
        if -hole > d {
            d = -hole;
            part = Part::Mouth;
        }
        if self.shout > 0.25 {
            for (z, h) in [
                (mz + open * 0.46, open * 0.42),
                (mz - open * 0.50, open * 0.42),
            ] {
                let t = egg(q, v(0.622, 0.0, z), v(0.094, 0.84 * full, h));
                if t < d {
                    d = t;
                    part = Part::Teeth;
                }
            }
        }
        // Eyes under heavy lids.
        let e = v(0.555, 0.245, 0.018);
        let eye = (p - e).len() - if glam { 0.132 } else { 0.114 };
        let slant = 0.32 * s;
        let lid_top = p.2 - (0.048 - 0.032 * s + slant * (p.1 - 0.245));
        let lid_low = -0.040 - p.2 + 0.10 * (p.1 - 0.245).abs();
        let lids = ((p - e).len() - if glam { 0.150 } else { 0.136 }).max(-lid_top.max(lid_low));
        if lids < d {
            // Lashes line the upper lid.
            part = if glam && lid_top < 0.026 && p.2 > 0.02 {
                Part::Mouth
            } else {
                Part::Skin
            };
        }
        d = melt(d, lids, 0.03);
        if eye < d {
            d = eye;
            part = Part::Eye;
        }
        // Ears.
        let ear = egg(p, v(-0.06, 0.60, -0.02), v(0.13, 0.060, 0.20));
        d = melt(d, ear, 0.05);
        // Brows, hair and beard lie on the skin with a ragged edge.
        let mut hair = |h: f32| {
            if h < d {
                d = h;
                part = Part::Hair;
            }
        };
        let rough = if glam { 0.015 } else { 0.045 }
            * (smooth(w.1 * 22.0 + 60.0, (w.2 - w.0) * 7.0 + 60.0, 5) - 0.5);
        hair(
            bone(
                p,
                v(0.735, 0.10, 0.175 - 0.055 * s),
                v(0.590, 0.36, 0.235 + 0.045 * s),
                if glam { 0.022 } else { 0.030 },
                if glam { 0.012 } else { 0.020 },
            ) + if glam { 0.0 } else { 0.3 * rough },
        );
        if glam && part == Part::Hair {
            part = Part::Brow;
        }
        let mut hair = |h: f32| {
            if h < d {
                d = h;
                part = Part::Hair;
            }
        };
        if self.hat == Hat::None {
            // Parted on one side, the hair sweeps over the other brow.
            let sweep = if glam {
                0.16 * step(-0.05, 0.40, -w.1)
            } else {
                0.0
            };
            let low = if glam { 0.40 } else { 0.46 };
            let line = low + 0.10 * (p.1 * 4.0).cos() - (0.32 - p.0).max(0.0) * 0.85 - sweep;
            let long = self.mane;
            let cap = egg(
                p,
                v(-0.09, 0.0, 0.29),
                v(0.84, 0.655 + 0.05 * long, 0.77 + 0.03 * long),
            );
            hair((cap + rough).max((line - p.2) * 0.7));
            if long > 0.0 {
                // A lock frames the cheek, and the wind takes the rest: two
                // broad tresses with grooves along the way they fly.
                let groove = |k: f32| {
                    0.030 * (smooth(k * 7.0 + 60.0, w.1 * 0.8 + 60.0, 21) - 0.5)
                        + 0.008 * (smooth(k * 21.0 + 60.0, w.1 * 2.6 + 60.0, 22) - 0.5)
                };
                let line = |pts: [V; 4], r: [f32; 4]| {
                    (0..3).fold(9.0f32, |d, i| {
                        melt(d, bone(w, pts[i], pts[i + 1], r[i], r[i + 1]), 0.12)
                    })
                };
                let side = line(
                    [
                        v(0.22, 0.30, 0.92),
                        v(0.34, 0.60, 0.44),
                        v(0.10, 0.70, -0.16),
                        v(0.16, 0.64, -0.70),
                    ],
                    [0.16, 0.15, 0.16, 0.05],
                );
                hair(side + 0.5 * groove(w.0 * 1.4));
                let high = line(
                    [
                        v(-0.10, -0.25, 0.80),
                        v(-0.30, -0.78, 0.74),
                        v(-0.42, -1.10, 0.36),
                        v(-0.50, -1.42, -0.06),
                    ],
                    [0.34, 0.36, 0.30, 0.10],
                );
                let low = line(
                    [
                        v(-0.20, -0.45, 0.30),
                        v(-0.36, -0.86, 0.16),
                        v(-0.44, -1.02, -0.24),
                        v(-0.48, -1.16, -0.72),
                    ],
                    [0.36, 0.34, 0.28, 0.08],
                );
                hair(melt(high, low, 0.10) + groove(w.2 + 0.35 * w.1));
            }
        } else {
            // Cropped sides below the hat.
            let side = egg(p, v(-0.10, 0.0, 0.20), v(0.80, 0.625, 0.74));
            let front = p.0 - 0.10;
            hair((side + rough).max(front).max(0.02 - p.2));
        }
        if self.beard > 0.0 {
            let b = self.beard;
            let c = melt(
                egg(
                    p,
                    v(0.36, 0.0, -0.72 - 0.16 * b),
                    v(0.34, 0.34, 0.22 + 0.30 * b),
                ),
                bone(p, v(0.04, 0.47, -0.10), v(0.24, 0.36, -0.62), 0.11, 0.17),
                0.22,
            );
            // It leaves the mouth free.
            hair(carve(c + 1.7 * rough, lips - 0.035, 0.04));
        }
        if self.moustache {
            hair(
                bone(
                    p,
                    v(0.800, 0.03, -0.365),
                    v(0.600, 0.27, -0.46),
                    0.058,
                    0.028,
                ) + 0.7 * rough,
            );
        }
        // The hat.
        let mut wear = |h: f32, what: Part| {
            if h < d {
                d = h;
                part = what;
            }
        };
        match self.hat {
            Hat::None => {}
            Hat::Shell => {
                let outer = egg(p, v(-0.08, 0.0, 0.30), v(0.97, 0.80, 0.86));
                // Cut high over the face and low over the neck.
                let cut = 0.30 - 0.62 * step(0.42, -0.10, w.0);
                wear(outer.max((cut - w.2) * 0.8), Part::Shell);
                let rim = outer
                    .max((w.2 - cut - 0.07) * 0.8)
                    .max((cut - 0.02 - w.2) * 0.8)
                    - 0.028;
                wear(rim, Part::Trim);
            }
            Hat::Pot => {
                let bowl = egg(p, v(-0.05, 0.0, 0.30), v(0.86, 0.74, 0.80)).max(0.30 - w.2);
                wear(bowl, Part::Shell);
                let r = V(w.0 + 0.05, w.1 * 1.12, 0.0).len();
                let brim = (r - 1.12).max((w.2 - 0.32 + 0.16 * (r - 0.8)).abs() - 0.028);
                wear(brim * 0.8, Part::Shell);
                let band = (r - 0.885).max((w.2 - 0.385).abs() - 0.045);
                wear(band * 0.9, Part::Trim);
            }
            Hat::Cap => {
                let r = V(w.0 + 0.04, w.1 * 1.12, 0.0).len();
                let z = w.2 - 0.12 * w.0;
                let band = (r - 0.80).max((z - 0.43).abs() - 0.12);
                wear(band * 0.9, Part::Trim);
                let crown = egg(V(w.0, w.1, z), v(0.0, 0.0, 0.72), v(1.05, 0.95, 0.24));
                wear(crown.max(0.52 - z), Part::Shell);
                // The peak.
                let peak = egg(
                    V(w.0, w.1, z + 0.30 * (w.0 - 0.6)),
                    v(0.55, 0.0, 0.32),
                    v(0.62, 0.62, 0.05),
                );
                wear(peak.max(0.45 - w.0), Part::Trim);
            }
        }
        (d, part)
    }

    fn mat(&self, part: Part, p: V) -> Mat {
        let tone = |c: Rgb, m: f32| soft(c[0], c[1], c[2]).metal(m);
        match part {
            // The mask ends over the lip in a dark edge; the jaw is her own.
            Part::Skin if self.mask && p.2 > mask_edge(p) => {
                if p.2 < mask_edge(p) + 0.045 {
                    SOOT
                } else {
                    mat(0.40, 0.44, 0.51).metal(0.85)
                }
            }

            Part::Skin => {
                // Redder at the nose and cheeks, blue about a shaven jaw.
                let mut c = self.skin;
                let red =
                    (1.0 - (V(p.0 - 0.75, p.1.abs() - 0.18, p.2 + 0.18)).len() / 0.45).max(0.0);
                c[1] *= 1.0 - 0.16 * red;
                c[2] *= 1.0 - 0.18 * red;
                if !self.glamour {
                    let blue = step(-0.22, -0.48, p.2) * step(-0.10, 0.25, p.0);
                    c = c.map(|v| v * (1.0 - 0.14 * blue));
                    c[2] *= 1.0 + 0.05 * blue;
                }
                // Airbrushed planes: shade in the hollows and light on the
                // bones, so that a face still reads at the size of a stamp.
                let q = V(p.0, p.1.abs(), p.2);
                let blob = |c: V, r: V| {
                    let d = q - c;
                    let d = V(d.0 / r.0, d.1 / r.1, d.2 / r.2);
                    (-1.6 * d.dot(d)).exp()
                };
                let soft = if self.glamour { 0.42 } else { 0.62 };
                let shade = 0.62 * blob(V(0.60, 0.25, 0.06), V(0.30, 0.20, 0.13))
                    + if self.glamour { 0.22 } else { 0.42 }
                        * blob(V(0.36, 0.42, -0.42), V(0.40, 0.15, 0.17))
                    + 0.50 * blob(V(0.72, 0.0, -0.335), V(0.20, 0.14, 0.05))
                    + 0.55 * blob(V(0.62, 0.0, -0.60), V(0.20, 0.17, 0.045))
                    + 0.40 * blob(V(0.72, 0.15, -0.10), V(0.18, 0.05, 0.13))
                    + 0.55 * blob(V(0.0, 0.0, -1.0), V(0.60, 0.70, 0.22));
                let lift = 0.46 * blob(V(0.52, 0.36, -0.14), V(0.22, 0.14, 0.09))
                    + 0.38 * blob(V(0.86, 0.0, -0.08), V(0.16, 0.05, 0.20))
                    + 0.24 * blob(V(0.70, 0.0, 0.34), V(0.24, 0.30, 0.10))
                    + 0.24 * blob(V(0.60, 0.0, -0.74), V(0.16, 0.13, 0.07));
                c = c.map(|v| (v * (1.0 - soft * shade.min(0.75)) * (1.0 + lift)).min(1.0));
                // Shade on skin is warm.
                c[0] = (c[0] * (1.0 + 0.10 * shade)).min(1.0);
                // Pores, weather and a day's stubble.
                let n = smooth(p.1 * 34.0 + 90.0, p.2 * 34.0 + 90.0, 3) - 0.5;
                let beard = step(-0.28, -0.50, p.2) * step(0.02, 0.20, p.0);
                // Broad blotches of sun, sweat and soot, which still show at
                // the size of a stamp.
                let m = smooth(p.1 * 9.0 + 40.0, (p.2 + 0.3 * p.0) * 9.0 + 40.0, 13) - 0.5;
                let k = if self.glamour {
                    1.0 + 0.10 * n + 0.12 * m
                } else {
                    1.0 + 0.20 * n + 0.30 * m - 0.24 * beard * (0.8 + 0.6 * n)
                };
                c = c.map(|v| v * k);
                tone(c, 0.03)
            }

            Part::Eye if self.mask => CYAN,

            Part::Lip if self.glamour => tone(
                [
                    self.skin[0] * 0.86,
                    self.skin[1] * 0.16,
                    self.skin[2] * 0.18,
                ],
                0.12,
            ),
            Part::Lip => tone(
                [
                    self.skin[0] * 0.70,
                    self.skin[1] * 0.56,
                    self.skin[2] * 0.54,
                ],
                0.02,
            ),
            Part::Eye => {
                let q = V(p.0 - 0.555, p.1.abs() - 0.245, p.2 - 0.018).unit();
                // They look a little toward the camera.
                let side = if p.1 > 0.0 { 0.22 } else { -0.22 };
                let away = q.dot(V(1.0, side, -0.02).unit());
                if away > 0.965 {
                    tone([0.02; 3], 0.3)
                } else if away > 0.84 {
                    tone(self.iris, 0.3)
                } else {
                    tone([0.70, 0.67, 0.62], 0.1)
                }
            }
            Part::Hair => {
                let k = if self.glamour {
                    // Broad locks that shine.
                    0.34 + 1.20 * smooth(p.1 * 17.0 + 60.0, (p.2 - p.0) * 2.0 + 60.0, 9)
                } else {
                    0.75 + 0.55 * smooth(p.1 * 26.0 + 60.0, (p.2 - p.0) * 6.0 + 60.0, 9)
                };
                tone(self.hair.map(|v| v * k), 0.12)
            }
            Part::Brow => tone(self.hair.map(|v| v * 0.30), 0.1),
            Part::Shell => self.shell,
            Part::Trim => GUNMETAL,
            Part::Mouth => tone([0.10, 0.035, 0.028], 0.03),
            Part::Teeth => tone([0.84, 0.76, 0.62], 0.10),
        }
    }

    /// Where a ray first meets the face.
    pub fn march(&self, o: V, d: V) -> Option<(f32, V, Mat)> {
        // The ball around the head and neck.
        let c = V(0.0, 0.0, -0.20);
        let w = c - o;
        let near = w.dot(d);
        let gap = 2.0f32 * 2.0 - (w.dot(w) - near * near);
        if gap < 0.0 || near + gap.sqrt() < 0.0 {
            return None;
        }
        let (mut t, end) = ((near - gap.sqrt()).max(0.0), near + gap.sqrt());
        for _ in 0..72 {
            let p = o + d.times(t);
            let (h, part) = self.field(p);
            if h < 0.0025 {
                let e = 0.004;
                let f = |v: V| self.field(p + v).0;
                let n = V(
                    f(V(e, 0.0, 0.0)) - f(V(-e, 0.0, 0.0)),
                    f(V(0.0, e, 0.0)) - f(V(0.0, -e, 0.0)),
                    f(V(0.0, 0.0, e)) - f(V(0.0, 0.0, -e)),
                );
                return Some((t, n.unit(), self.mat(part, p)));
            }
            t += h * 0.85;
            if t > end {
                break;
            }
        }
        None
    }
}

fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Shoulders and chest under the head.
fn bust(m: &mut Model, cloth: Mat, plate: Mat, broad: f32) {
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    m.ball(v(-0.35, 0.0, -2.00), V(0.95, 1.40 * broad, 1.05), cloth);
    m.cone(
        v(-0.28, 0.0, -1.35),
        v(-0.22, 0.0, -0.80),
        0.82,
        0.52,
        cloth,
    );
    // Straps, and a plate over the breast.
    m.ball(v(-0.18, 0.0, -2.10), V(0.92, 0.95 * broad, 0.98), plate);
    for s in [-1.0, 1.0] {
        m.ball(
            v(-0.35, 1.12 * s * broad, -1.34),
            V(0.60, 0.54, 0.44),
            plate,
        );
        m.ball(
            v(-0.35, 1.27 * s * broad, -1.62),
            V(0.56, 0.50, 0.46),
            plate,
        );
        m.ball(v(0.14, 1.10 * s * broad, -1.30), V(0.09, 0.09, 0.09), BRASS);
        m.cone(
            v(-0.35, 1.36 * s * broad, -1.75),
            v(-0.10, 1.52 * s * broad, -3.0),
            0.42,
            0.36,
            cloth,
        );
    }
}

/// A gorget around the neck.
fn collar(m: &mut Model, tone: Mat, r: f32) {
    m.cone(
        V(-0.24, 0.0, -1.20),
        V(-0.28, 0.0, -0.74),
        r * 1.06,
        r * 0.90,
        tone,
    );
    m.cone(
        V(-0.28, 0.0, -0.78),
        V(-0.28, 0.0, -0.70),
        r * 0.93,
        r * 0.93,
        GUNMETAL,
    );
}

/// A gun held up beside the face.
fn gun(m: &mut Model, foot: V, d: V, long: f32, r: f32, tone: Mat, tip: Mat) {
    let d = d.unit();
    m.rod(foot, foot + d.times(long * 0.55), r, tone);
    m.rod(
        foot + d.times(long * 0.5),
        foot + d.times(long),
        r * 0.55,
        GUNMETAL,
    );
    for k in [0.18, 0.36, 0.52] {
        m.rod(
            foot + d.times(long * k),
            foot + d.times(long * k + 0.10),
            r * 1.16,
            GUNMETAL,
        );
    }
    m.rod(
        foot + d.times(long * 0.94),
        foot + d.times(long * 1.02),
        r * 0.80,
        STEEL,
    );
    m.rod(
        foot + d.times(long * 1.0),
        foot + d.times(long * 1.035),
        r * 0.5,
        tip,
    );
}

/// Where a half mask ends on a face, lower toward the ears.
fn mask_edge(p: V) -> f32 {
    -0.235 - 0.30 * (p.1.abs() - 0.20).max(0.0)
}

/// A gas mask: a snout with a filter and round eyes in frames.
fn snout(m: &mut Model, eyes: Mat, frame: Mat, filters: &[f32]) {
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    m.ball(v(0.12, 0.0, -0.10), V(0.66, 0.56, 0.78), RUBBER);
    m.ball(v(0.56, 0.0, -0.46), V(0.34, 0.30, 0.30), RUBBER);
    for s in [-1.0, 1.0] {
        let c = v(0.60, 0.27 * s, 0.08);
        let d = v(0.93, 0.32 * s, 0.05).unit();
        m.rod(c - d.times(0.12), c + d.times(0.09), 0.235, frame);
        m.ball(c + d.times(0.05), V(0.100, 0.200, 0.200), eyes);
    }
    for &y in filters {
        let c = v(0.76, y * 0.5, -0.52);
        let d = v(0.80, y, -0.38).unit();
        m.rod(c - d.times(0.1), c + d.times(0.34), 0.20, frame);
        m.rod(c + d.times(0.33), c + d.times(0.36), 0.15, SOOT);
        for k in [0.05, 0.17] {
            m.rod(c + d.times(k), c + d.times(k + 0.05), 0.225, GUNMETAL);
        }
    }
}

const FACE: Flesh = Flesh {
    skin: [0.80, 0.56, 0.42],
    hair: [0.24, 0.16, 0.10],
    jaw: 1.0,
    shout: 0.0,
    scowl: 0.8,
    beard: 0.0,
    moustache: false,
    mane: 0.0,
    hat: Hat::Shell,
    shell: STEEL,
    iris: [0.20, 0.40, 0.55],
    nose: 1.0,
    fat: 0.0,
    age: 0.3,
    build: (1.0, 1.0),
    glamour: false,
    mask: false,
};

const FIRE: Rgb = [3.2, 1.4, 0.32];

/// A gloved fist about something upright; `s` is the side its arm comes
/// from.
/// Goggles over the eyes on a dark strap: two deep cups with lenses.
fn goggles(m: &mut Model, cup: Mat, lens: Mat, size: f32) {
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    for q in [-1.0, 1.0] {
        limb(
            m,
            &[
                v(0.02, 0.70 * q, 0.10),
                v(0.40, 0.58 * q, 0.08),
                v(0.62, 0.36 * q, 0.05),
            ],
            0.105,
            0.085,
            SOOT,
        );
        let c = v(0.58, 0.262 * q, 0.03);
        let d = v(0.97, 0.20 * q, 0.02).unit();
        m.rod(c, c + d.times(0.25), size, cup);
        m.rod(c + d.times(0.22), c + d.times(0.29), size + 0.022, cup);
        m.ball(
            c + d.times(0.245),
            V(0.085, size - 0.035, size - 0.035),
            lens,
        );
    }
    m.rod(v(0.80, -0.10, 0.06), v(0.80, 0.10, 0.06), 0.045, cup);
}

fn fist(m: &mut Model, at: V, s: f32, tone: Mat) {
    m.ball(at + V(-0.10, 0.10 * s, 0.0), V(0.24, 0.20, 0.30), tone);
    for i in 0..4 {
        // Four fingers, one above the other, and the thumb across them.
        let z = 0.21 - 0.14 * i as f32;
        let row = [
            at + V(-0.10, 0.24 * s, z),
            at + V(0.20, 0.17 * s, z),
            at + V(0.25, -0.12 * s, z - 0.01),
        ];
        limb(m, &row, 0.080, 0.072, tone);
    }
    let thumb = [at + V(0.0, -0.16 * s, 0.28), at + V(0.22, 0.02 * s, 0.33)];
    limb(m, &thumb, 0.085, 0.070, tone);
}

/// A scarf drawn up over nose and chin, wound twice and knotted behind.
fn scarf(m: &mut Model, tone: Mat) {
    for (z, out, r) in [
        (-0.40, 0.0, 0.17),
        (-0.62, 0.02, 0.19),
        (-0.86, -0.02, 0.21),
    ] {
        let turn = [
            V(-0.20, -0.66, z + 0.10),
            V(0.30, -0.50, z + 0.03),
            V(0.62 + out, -0.24, z),
            V(0.73 + out, 0.0, z - 0.02),
            V(0.62 + out, 0.24, z),
            V(0.30, 0.50, z + 0.03),
            V(-0.20, 0.66, z + 0.10),
        ];
        limb(m, &turn, r, r, tone);
    }
}

/// Seats a soldier for the portrait.
///
/// # Panics
///
/// On an id that no side has.
pub fn sit(id: &str) -> (Star, Look) {
    let mut m = Model::new();
    let v = |x: f32, y: f32, z: f32| V(x, y, z);
    let mut look = Look {
        mood: 0,
        bearing: 0.36,
        height: -0.12,
        roll: 0.10,
        blasts: &[],
        flares: &[],
    };
    let plates = PAINT.with(Pattern::Hull(0.62));
    let flesh = match id {
        "MEWARD" => {
            bust(&mut m, NAVY, plates, 1.0);
            collar(&mut m, STEEL, 0.66);
            // The visor is down.
            let brow = [
                v(0.30, -0.70, 0.10),
                v(0.74, -0.46, 0.08),
                v(0.93, 0.0, 0.07),
                v(0.74, 0.46, 0.08),
                v(0.30, 0.70, 0.10),
            ];
            limb(&mut m, &brow, 0.185, 0.185, GUNMETAL);
            let slit = brow.map(|p| p + v(0.13, 0.0, 0.0));
            limb(&mut m, &slit[1..4], 0.088, 0.088, CYAN);
            // Guards over the cheeks, and the strap under the chin.
            for s in [-1.0, 1.0] {
                let side = [
                    v(0.10, 0.70 * s, 0.0),
                    v(0.26, 0.60 * s, -0.42),
                    v(0.52, 0.38 * s, -0.74),
                ];
                limb(&mut m, &side, 0.150, 0.110, STEEL);
            }
            limb(
                &mut m,
                &[
                    v(0.52, -0.38, -0.76),
                    v(0.74, 0.0, -0.84),
                    v(0.52, 0.38, -0.76),
                ],
                0.085,
                0.085,
                GUNMETAL,
            );
            // A respirator with a filter on each side of a steel snout.
            m.ball(v(0.62, 0.0, -0.46), V(0.33, 0.36, 0.30), RUBBER);
            m.rod(v(0.80, 0.0, -0.46), v(1.02, 0.0, -0.49), 0.150, STEEL);
            m.rod(v(1.00, 0.0, -0.49), v(1.03, 0.0, -0.49), 0.100, SOOT);
            for s in [-1.0, 1.0] {
                let (a, b) = (v(0.70, 0.26 * s, -0.55), v(0.96, 0.52 * s, -0.68));
                m.rod(a, b, 0.170, GUNMETAL);
                m.rod(a + v(0.17, 0.17 * s, -0.09), b, 0.195, STEEL);
                m.rod(b, b + v(0.02, 0.02 * s, -0.01), 0.120, SOOT);
            }
            gun(
                &mut m,
                v(0.42, -1.05, -1.9),
                v(0.12, -0.05, 1.0),
                2.7,
                0.21,
                STEEL,
                CYAN,
            );
            fist(&mut m, v(0.62, -1.1, -0.62), -1.0, RUBBER);
            look.roll = -0.12;
            look.bearing = 0.52;
            look.mood = 1;
            look.blasts = &[(0.16, 0.42, 0.24, 0.45)];
            Some(Flesh {
                shell: STEEL,
                skin: [0.84, 0.60, 0.46],
                build: (1.04, 0.96),
                jaw: 1.10,
                nose: 0.90,
                scowl: 1.0,
                shout: 0.0,
                age: 1.0,
                ..FACE
            })
        }
        "MEARC" => {
            bust(&mut m, NAVY, STEEL, 1.0);
            collar(&mut m, NAVY, 0.62);
            // The launcher lies over the shoulder and points past the camera.
            let d = v(1.0, -0.16, 0.10).unit();
            let c = v(-0.6, -0.98, -0.62);
            m.rod(c - d.times(0.9), c + d.times(1.65), 0.40, plates);
            for k in [-0.3, 0.55, 1.45] {
                m.rod(c + d.times(k), c + d.times(k + 0.20), 0.47, GUNMETAL);
            }
            m.rod(c + d.times(1.62), c + d.times(1.68), 0.31, CYAN);
            // The strap of the helmet runs under the chin.
            limb(
                &mut m,
                &[
                    v(0.16, -0.62, -0.10),
                    v(0.44, -0.44, -0.66),
                    v(0.70, 0.0, -0.88),
                    v(0.44, 0.44, -0.66),
                    v(0.16, 0.62, -0.10),
                ],
                0.075,
                0.085,
                SOOT,
            );
            // A dark visor, and a gun sight before one eye.
            limb(
                &mut m,
                &[
                    v(0.12, -0.66, 0.08),
                    v(0.62, -0.42, 0.06),
                    v(0.82, 0.0, 0.05),
                    v(0.62, 0.42, 0.06),
                    v(0.12, 0.66, 0.08),
                ],
                0.150,
                0.150,
                mat(0.05, 0.08, 0.11).metal(1.0),
            );
            let q = v(0.78, 0.25, 0.04);
            let to = v(0.97, 0.24, 0.0).unit();
            m.rod(q - to.times(0.10), q + to.times(0.26), 0.215, GUNMETAL);
            m.ball(q + to.times(0.24), V(0.090, 0.175, 0.175), CYAN);
            limb(
                &mut m,
                &[v(0.0, 0.78, 0.32), v(0.55, 0.62, 0.22), q],
                0.060,
                0.060,
                STEEL,
            );
            look.roll = 0.16;
            look.height = -0.14;
            look.mood = 0;
            look.bearing = -0.34;
            look.flares = &[(1.03, 0.52, 0.30, [0.25, 0.8, 1.2])];
            Some(Flesh {
                skin: [0.64, 0.41, 0.29],
                hair: [0.10, 0.07, 0.06],
                shout: 0.60,
                beard: 0.10,
                scowl: 1.6,
                jaw: 1.05,
                build: (1.02, 0.94),
                nose: 0.9,
                age: 1.0,
                fat: 0.0,
                glamour: false,
                shell: PAINT,
                iris: [0.25, 0.15, 0.08],
                ..FACE
            })
        }
        "MEWRIGHT" => {
            let white = soft(0.74, 0.75, 0.72);
            bust(&mut m, white, white.metal(0.2), 0.96);
            collar(&mut m, white, 0.60);
            // Work goggles, bright with the sparks before them.
            goggles(&mut m, GUNMETAL, glow(0.20, 0.66, 0.84), 0.225);
            // The cable drum on the back, and its aerial.
            for y in [0.55, 1.35] {
                m.rod(v(-0.95, y, -0.55), v(-0.95, y + 0.10, -0.55), 0.92, STEEL);
            }
            m.rod(v(-0.95, 0.6, -0.55), v(-0.95, 1.4, -0.55), 0.74, plates);
            m.rod(v(-0.5, -0.95, -1.2), v(-0.7, -1.02, 1.0), 0.05, GUNMETAL);
            m.ball(v(-0.70, -1.02, 0.95), V(0.13, 0.13, 0.13), CYAN);
            look.roll = 0.08;
            look.height = -0.12;
            look.mood = 2;
            look.bearing = -0.40;
            look.flares = &[(0.10, 0.62, 0.20, [0.35, 0.9, 1.2])];
            Some(Flesh {
                skin: [0.86, 0.63, 0.50],
                hair: [0.70, 0.67, 0.62],
                scowl: 0.75,
                shout: 0.0,
                jaw: 0.86,
                build: (0.92, 1.08),
                nose: 1.45,
                age: 1.0,
                moustache: true,
                beard: 0.12,
                shell: OCHRE.metal(0.3),
                iris: [0.18, 0.45, 0.25],
                ..FACE
            })
        }
        "MEAEGIS" => {
            // A closed helm behind a door of plate.
            bust(&mut m, NAVY, plates, 1.12);
            collar(&mut m, STEEL, 0.74);
            m.ball(
                v(-0.05, 0.0, 0.16),
                V(0.86, 0.76, 0.90),
                STEEL.with(Pattern::Hull(0.70)),
            );
            m.cone(v(0.10, 0.0, -0.80), v(0.10, 0.0, 0.0), 0.56, 0.74, STEEL);
            m.taper(
                v(0.35, -0.42, -0.72),
                v(0.62, 0.84, 0.66),
                [0.0, 0.10, 0.06, 0.06],
                CHROME,
            );
            limb(
                &mut m,
                &[
                    v(0.50, -0.62, 0.10),
                    v(0.80, -0.32, 0.08),
                    v(0.88, 0.0, 0.07),
                    v(0.80, 0.32, 0.08),
                    v(0.50, 0.62, 0.10),
                ],
                0.150,
                0.150,
                SOOT,
            );
            // Two lenses glare out of the slot from under a slanting brow.
            for s in [-1.0, 1.0] {
                m.ball(v(0.88, 0.27 * s, 0.07), V(0.12, 0.165, 0.105), CYAN);
                limb(
                    &mut m,
                    &[v(0.98, 0.07 * s, 0.12), v(0.82, 0.58 * s, 0.33)],
                    0.105,
                    0.080,
                    STEEL,
                );
            }
            m.taper(
                v(-0.72, -0.07, 0.72),
                v(1.35, 0.14, 0.46),
                [0.3, 0.7, 0.02, 0.02],
                PAINT,
            );
            // Bolts round the brow, a gouge a shell once left, and a number.
            for i in 0..9 {
                let a = (i as f32 - 4.0) * 0.30;
                m.ball(
                    v(-0.05 + 0.83 * a.cos(), 0.75 * a.sin(), 0.31),
                    V(0.055, 0.055, 0.055),
                    CHROME,
                );
            }
            limb(
                &mut m,
                &[
                    v(0.80, -0.10, 0.40),
                    v(0.66, -0.30, 0.66),
                    v(0.42, -0.44, 0.88),
                ],
                0.045,
                0.020,
                SOOT,
            );
            for y in [0.24, 0.36, 0.48] {
                m.rod(v(0.95, y, -0.60), v(0.97, y, -0.14), 0.040, CHROME);
            }
            // Louvres to breathe through.
            for z in [-0.60, -0.42, -0.24] {
                m.slab(v(0.80, -0.26, z), v(0.17, 0.52, 0.085), SOOT);
            }
            // The shield's edge cuts the frame.
            for i in 0..5 {
                let z = -3.15 + 0.42 * i as f32;
                m.taper(
                    v(0.72, 0.42, z),
                    v(0.24, 1.45, 0.38),
                    [0.02, 0.05, 0.02, 0.02],
                    if i % 2 == 0 { PAINT } else { STEEL },
                );
            }
            look.roll = -0.09;
            look.height = -0.24;
            look.bearing = 0.32;
            look.mood = 0;
            look.flares = &[(0.98, 0.30, 0.20, [0.2, 0.6, 1.0])];
            None
        }
        "MEAUREL" => {
            bust(&mut m, PAINT.metal(0.15), CHROME, 0.96);
            // The high collar of an admiral, and the ring of her radar.
            m.cone(
                v(-0.34, 0.0, -1.42),
                v(-0.42, 0.0, -0.52),
                0.60,
                0.84,
                PAINT.metal(0.15),
            );
            m.cone(
                v(-0.38, 0.0, -0.60),
                v(-0.42, 0.0, -0.50),
                0.82,
                0.86,
                BRASS,
            );
            let c = v(-0.55, 0.0, 0.32);
            ring(
                &mut m,
                c,
                (v(0.0, 1.0, 0.0), v(0.0, 0.0, 1.0)),
                1.34,
                0.055,
                CHROME,
            );
            for i in 0..10 {
                let a = (i as f32 + 0.5) * TAU / 10.0;
                let q = c + v(0.03, 1.34 * a.cos(), 1.34 * a.sin());
                m.ball(
                    q,
                    V(0.10, 0.10, 0.10),
                    if i % 2 == 0 { CYAN } else { CHROME },
                );
            }
            gun(
                &mut m,
                v(0.50, 1.02, -2.2),
                v(0.05, 0.10, 1.0),
                3.2,
                0.17,
                CHROME,
                CYAN,
            );
            fist(&mut m, v(0.66, 1.16, -0.62), 1.0, RUBBER);
            // Light burns in the slits of her mask, under dark brows.
            for q in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        v(0.755, 0.100 * q, 0.000),
                        v(0.715, 0.245 * q, 0.030),
                        v(0.585, 0.390 * q, 0.085),
                    ],
                    0.062,
                    0.040,
                    CYAN,
                );
                limb(
                    &mut m,
                    &[
                        v(0.800, 0.085 * q, 0.100),
                        v(0.745, 0.255 * q, 0.150),
                        v(0.590, 0.425 * q, 0.215),
                    ],
                    0.042,
                    0.028,
                    GUNMETAL.dim(0.5),
                );
            }
            look.roll = -0.08;
            look.mood = 0;
            look.bearing = -0.36;
            look.height = -0.18;
            look.blasts = &[(1.10, 0.30, 0.20, 0.55)];
            Some(Flesh {
                skin: [0.76, 0.54, 0.43],
                hair: [0.56, 0.11, 0.03],
                scowl: 0.55,
                glamour: true,
                nose: 0.55,
                build: (1.00, 0.92),
                age: 0.0,
                shout: 0.16,
                fat: 0.10,
                jaw: 0.74,
                mane: 1.0,
                hat: Hat::None,
                mask: true,
                iris: [0.15, 0.50, 0.75],
                ..FACE
            })
        }
        "KISTOKE" => {
            bust(&mut m, COAT, plates, 1.14);
            collar(&mut m, HIDE, 0.70);
            gun(
                &mut m,
                v(0.42, -1.10, -1.9),
                v(0.10, 0.02, 1.0),
                2.5,
                0.25,
                IRON,
                EMBER,
            );
            m.rod(v(0.30, -1.09, -0.70), v(0.62, -1.09, -0.70), 0.42, GUNMETAL);
            fist(&mut m, v(0.62, -1.08, -0.62), -1.0, HIDE.dim(0.55));
            scarf(&mut m, PAINT.metal(0.0).dim(0.62));
            look.roll = 0.12;
            look.height = -0.20;
            look.mood = 0;
            look.bearing = -0.66;
            look.blasts = &[(1.10, 0.46, 0.30, 0.35)];
            Some(Flesh {
                skin: [0.78, 0.50, 0.36],
                jaw: 1.25,
                scowl: 1.0,
                shout: 0.12,
                beard: 0.10,
                build: (1.12, 0.94),
                nose: 1.30,
                age: 0.6,
                hat: Hat::Pot,
                shell: PAINT.with(Pattern::Mottle(0.2)),
                ..FACE
            })
        }
        "KIBOIL" => {
            bust(&mut m, HIDE, IRON, 1.12);
            collar(&mut m, COAT, 0.74);
            for s in [-1.0, 1.0] {
                let c = v(0.58, 0.25 * s, 0.03);
                let d = v(0.94, 0.28 * s, 0.0).unit();
                m.rod(c, c + d.times(0.24), 0.215, BRASS);
                m.ball(c + d.times(0.20), V(0.090, 0.175, 0.175), EMBER);
            }
            limb(
                &mut m,
                &[v(0.1, -0.66, 0.05), v(0.62, -0.42, 0.04)],
                0.06,
                0.06,
                SOOT,
            );
            limb(
                &mut m,
                &[v(0.1, 0.66, 0.05), v(0.62, 0.42, 0.04)],
                0.06,
                0.06,
                SOOT,
            );
            // An iron jaw guard, slotted to breathe through.
            m.ball(v(0.50, 0.0, -0.60), V(0.42, 0.50, 0.30), IRON);
            m.rod(v(0.10, -0.50, -0.36), v(0.10, 0.50, -0.36), 0.05, BRASS);
            let c = v(0.86, 0.0, -0.62);
            m.rod(c, c + v(0.14, 0.0, -0.02), 0.20, GUNMETAL);
            m.rod(
                c + v(0.10, 0.0, -0.01),
                c + v(0.17, 0.0, -0.02),
                0.225,
                BRASS,
            );
            m.rod(c + v(0.15, 0.0, -0.02), c + v(0.18, 0.0, -0.03), 0.17, SOOT);
            for z in [-0.08, 0.0, 0.08] {
                m.rod(
                    c + v(0.18, -0.13, z - 0.02),
                    c + v(0.18, 0.13, z - 0.02),
                    0.022,
                    IRON,
                );
            }
            // The rocket in its pipe.
            let d = v(1.0, 0.10, 0.22).unit();
            let c = v(-0.5, 1.02, -0.45);
            m.rod(c - d.times(0.6), c + d.times(0.75), 0.42, IRON);
            m.rod(c + d.times(0.60), c + d.times(0.80), 0.49, GUNMETAL);
            m.cone(c + d.times(0.72), c + d.times(1.55), 0.34, 0.03, plates);
            m.rod(c + d.times(0.85), c + d.times(0.93), 0.335, CHROME);
            look.roll = -0.15;
            look.height = -0.02;
            look.mood = 3;
            look.bearing = 0.44;
            Some(Flesh {
                skin: [0.74, 0.50, 0.38],
                hair: [0.36, 0.16, 0.07],
                jaw: 1.15,
                scowl: 1.0,
                shout: 0.0,
                moustache: true,
                nose: 1.15,
                age: 0.7,
                hat: Hat::Pot,
                shell: IRON.with(Pattern::Mottle(0.2)),
                ..FACE
            })
        }
        "KIFITTER" => {
            bust(&mut m, OCHRE, HIDE, 1.08);
            collar(&mut m, HIDE, 0.66);
            for s in [-1.0, 1.0] {
                m.cone(
                    v(0.50, 0.55 * s, -2.0),
                    v(0.05, 0.62 * s, -1.25),
                    0.16,
                    0.14,
                    PAINT,
                );
            }
            // The wrench over the shoulder.
            let (a, b) = (v(0.10, -1.15, -1.8), v(0.02, -1.02, 0.18));
            m.rod(a, b, 0.15, CHROME);
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[b, b + v(0.05, 0.34 * s, 0.22), b + v(0.05, 0.26 * s, 0.66)],
                    0.18,
                    0.13,
                    CHROME,
                );
            }
            // A brass loupe screwed into one eye.
            m.cone(v(0.55, 0.26, 0.02), v(0.90, 0.29, 0.03), 0.20, 0.23, BRASS);
            m.ball(v(0.87, 0.29, 0.03), V(0.09, 0.185, 0.185), EMBER);
            look.roll = 0.17;
            look.height = -0.14;
            look.mood = 1;
            look.bearing = -0.42;
            look.flares = &[(0.16, 0.40, 0.14, FIRE)];
            Some(Flesh {
                skin: [0.80, 0.52, 0.40],
                hair: [0.20, 0.13, 0.09],
                jaw: 1.12,
                scowl: 0.9,
                shout: 0.55,
                moustache: true,
                build: (1.10, 0.96),
                nose: 1.55,
                fat: 0.6,
                age: 0.4,
                beard: 0.0,
                hat: Hat::Pot,
                shell: OCHRE.metal(0.35).with(Pattern::Mottle(0.25)),
                iris: [0.25, 0.16, 0.08],
                ..FACE
            })
        }
        "KIBURN" => {
            // A welder's mask between two bottles.
            bust(&mut m, SOOT, HIDE, 1.24);
            collar(&mut m, HIDE, 0.84);
            m.ball(
                v(-0.08, 0.0, 0.12),
                V(0.90, 0.84, 0.94),
                IRON.with(Pattern::Mottle(0.2)),
            );
            m.taper(
                v(0.22, -0.72, -0.98),
                v(0.62, 1.44, 1.55),
                [0.0, -0.12, 0.10, 0.10],
                IRON.with(Pattern::Mottle(0.16)),
            );
            m.slab(v(0.80, -0.50, 0.02), v(0.20, 1.0, 0.34), GUNMETAL);
            m.slab(
                v(0.96, -0.40, 0.10),
                v(0.07, 0.80, 0.18),
                glow(1.0, 0.62, 0.18),
            );
            for y in [-0.36, -0.18, 0.0, 0.18, 0.36] {
                m.slab(v(0.72, y - 0.04, -0.68), v(0.16, 0.08, 0.36), SOOT);
            }
            for (y, z) in [(-0.62, 0.42), (0.62, 0.42), (-0.60, -0.80), (0.60, -0.80)] {
                m.ball(v(0.80, y, z), V(0.05, 0.05, 0.05), BRASS);
            }
            for s in [-1.0, 1.0] {
                m.rod(
                    v(-0.95, 0.98 * s, -2.4),
                    v(-0.95, 0.98 * s, 0.12),
                    0.46,
                    plates,
                );
                m.ball(v(-0.95, 0.98 * s, 0.12), V(0.46, 0.46, 0.34), PAINT);
                m.rod(
                    v(-0.95, 0.98 * s, 0.40),
                    v(-0.95, 0.98 * s, 0.66),
                    0.13,
                    BRASS,
                );
            }
            look.roll = -0.07;
            look.height = -0.22;
            look.bearing = 0.52;
            look.mood = 1;
            look.blasts = &[(0.62, 0.60, 0.62, 0.10), (0.16, 0.36, 0.30, 0.30)];
            None
        }
        "KIFOREM" => {
            bust(&mut m, COAT, plates, 1.30);
            m.cone(v(-0.26, 0.0, -1.45), v(-0.34, 0.0, -0.72), 0.78, 0.80, COAT);
            m.ball(v(0.80, 0.0, 0.60), V(0.09, 0.13, 0.13), BRASS);
            // A cigar, and the hammer behind the shoulder.
            m.rod(
                v(0.76, -0.06, -0.52),
                v(1.12, -0.26, -0.56),
                0.062,
                soft(0.32, 0.18, 0.09),
            );
            m.rod(
                v(1.11, -0.255, -0.558),
                v(1.16, -0.285, -0.565),
                0.058,
                glow(0.9, 0.30, 0.06),
            );
            // Rest the steam hammer on the near shoulder. The leather
            // grip, red housing and banded faces match the field model.
            let hub = v(-0.11, 1.231, 0.066);
            let head = |t| hub + v(0.61, -0.765, 0.208).times(t);
            let heel = v(0.492, 1.25, -1.845);
            m.rod(heel, hub, 0.108, GUNMETAL);
            m.rod(heel, heel + (hub - heel).times(0.45), 0.132, HIDE);
            m.rod(head(-0.58), head(0.58), 0.32, IRON);
            m.rod(head(-0.132), head(0.132), 0.378, plates);
            for s in [-1.0, 1.0] {
                m.rod(head(0.32 * s), head(0.405 * s), 0.378, BRASS);
                m.rod(head(0.39 * s), head(0.579 * s), 0.397, GUNMETAL);
                m.rod(head(0.565 * s), head(0.628 * s), 0.312, STEEL);
            }
            look.roll = 0.021;
            look.mood = 0;
            look.bearing = 0.42;
            look.height = -0.157;

            Some(Flesh {
                skin: [0.76, 0.48, 0.35],
                hair: [0.17, 0.12, 0.10],
                jaw: 1.30,
                scowl: 1.0,
                beard: 0.75,
                moustache: true,
                nose: 1.2,
                age: 1.0,
                build: (1.08, 1.0),
                hat: Hat::Cap,
                shell: soft(0.24, 0.20, 0.18),
                iris: [0.35, 0.22, 0.08],
                ..FACE
            })
        }
        "VCACOLY" => {
            bust(&mut m, SLIME, PATINA.with(Pattern::Hull(0.6)), 1.0);
            // The hood stands around the mask.
            m.cone(
                v(-0.42, 0.0, -1.55),
                v(-0.30, 0.0, -0.60),
                0.98,
                0.70,
                PAINT.metal(0.1),
            );
            m.ball(v(-0.30, 0.0, 0.18), V(0.80, 0.80, 0.98), PAINT.metal(0.1));
            m.cone(
                v(-0.42, 0.0, 0.62),
                v(-0.90, 0.0, 1.85),
                0.70,
                0.04,
                PAINT.metal(0.1),
            );
            // Its hem is stitched with brass and stands off the mask.
            let hem: Vec<V> = (0..=12)
                .map(|i| {
                    let a = -2.3 + 4.6 * i as f32 / 12.0;
                    v(0.18, 0.80 * a.sin(), 0.10 + 1.02 * a.cos())
                })
                .collect();
            limb(&mut m, &hem, 0.12, 0.12, PAINT.metal(0.1));
            snout(&mut m, SAP, BRASS, &[0.0]);
            // The lance with its ampoule.
            let (a, d) = (v(0.35, 1.02, -2.2), v(-0.02, 0.06, 1.0).unit());
            m.rod(a, a + d.times(2.8), 0.075, GUNMETAL);
            m.rod(a + d.times(1.35), a + d.times(2.0), 0.17, SAP);
            for k in [1.28, 1.98] {
                m.rod(a + d.times(k), a + d.times(k + 0.12), 0.21, BRASS);
            }
            m.cone(a + d.times(2.8), a + d.times(3.4), 0.13, 0.01, CHROME);
            look.roll = 0.15;
            look.height = -0.04;
            look.bearing = -0.50;
            look.mood = 1;
            None
        }
        "VCSPIT" => {
            bust(&mut m, SLIME, COPPER, 1.08);
            collar(&mut m, BRASS, 0.70);
            m.ball(
                v(-0.08, 0.0, 0.14),
                V(0.84, 0.74, 0.90),
                PATINA.with(Pattern::Hull(0.66)),
            );
            // A broad kettle brim and a valve on the crown.
            m.cone(v(-0.08, 0.0, 0.44), v(-0.08, 0.0, 0.62), 1.16, 0.80, COPPER);
            m.rod(v(-0.08, 0.0, 0.40), v(-0.08, 0.0, 0.46), 1.18, BRASS);
            m.rod(v(-0.08, 0.0, 0.95), v(-0.08, 0.0, 1.18), 0.16, BRASS);
            m.rod(v(-0.08, -0.26, 1.18), v(-0.08, 0.26, 1.18), 0.075, BRASS);
            snout(&mut m, SAP, COPPER, &[-0.75, 0.75]);
            // The horn gapes beside the head and drips.
            let d = v(1.0, -0.22, 0.12).unit();
            let c = v(-0.8, -1.05, -0.35);
            m.rod(c - d.times(0.4), c + d.times(0.9), 0.32, COPPER);
            m.cone(c + d.times(0.85), c + d.times(1.65), 0.34, 0.66, plates);
            m.rod(c + d.times(1.62), c + d.times(1.70), 0.70, BRASS);
            m.rod(c + d.times(1.69), c + d.times(1.72), 0.55, SOOT);
            m.ball(c + d.times(1.62), V(0.34, 0.34, 0.34), SAP);
            look.roll = -0.13;
            look.height = -0.22;
            look.mood = 1;
            look.bearing = 0.55;
            look.flares = &[(1.03, 0.50, 0.28, [0.10, 0.36, 0.07])];
            None
        }
        "VCGRAFT" => {
            bust(&mut m, HIDE, plates, 1.10);
            collar(&mut m, BRASS, 0.86);
            m.ball(v(0.0, 0.0, 0.04), V(0.98, 0.94, 0.98), COPPER);
            m.rod(v(0.60, 0.0, 0.0), v(1.05, 0.0, 0.0), 0.62, BRASS);
            m.ball(
                v(0.96, 0.0, 0.0),
                V(0.19, 0.50, 0.50),
                glow(0.24, 0.62, 0.22),
            );
            for i in 0..8 {
                let a = (i as f32 + 0.5) * TAU / 8.0;
                m.ball(
                    v(1.06, 0.545 * a.cos(), 0.545 * a.sin()),
                    V(0.05, 0.055, 0.055),
                    CHROME,
                );
            }
            // A dark head stands in the green light.
            m.ball(v(1.02, 0.0, -0.34), V(0.12, 0.30, 0.20), SOOT);
            m.ball(v(1.04, 0.0, 0.0), V(0.12, 0.23, 0.25), SOOT);
            // And a cage of brass across the glass.
            for q in [-0.30, 0.0, 0.30] {
                let h = (0.52f32 * 0.52 - q * q).sqrt();
                m.rod(v(1.20, q, -h), v(1.20, q, h), 0.038, BRASS);
            }
            m.rod(v(1.21, -0.50, 0.20), v(1.21, 0.50, 0.20), 0.038, BRASS);
            for s in [-1.0, 1.0] {
                m.ball(
                    v(1.16, 0.115 * s, 0.02),
                    V(0.03, 0.055, 0.030),
                    glow(0.9, 1.0, 0.6),
                );
                m.rod(
                    v(0.12, 0.86 * s, 0.10),
                    v(0.16, 1.02 * s, 0.10),
                    0.30,
                    BRASS,
                );
                m.rod(v(0.16, 1.01 * s, 0.10), v(0.17, 1.04 * s, 0.10), 0.22, SAP);
                // Frame the diver with the same two tools he wears in the
                // field. The spanner is cocked high, the needle hangs low.
                let raised = s > 0.0;
                let lift = if raised { 0.19 } else { -0.15 };
                let a = v(-0.67, 1.19 * s, -1.4);
                let b = v(-0.23, 1.86 * s, 0.57 + lift);
                let c = v(0.50, 1.48 * s, 0.824 + lift);
                let d = v(0.97, 1.28 * s, 0.445 + lift);
                limb(&mut m, &[a, b, c], 0.191, 0.142, BRASS);
                m.rod(c, d, 0.117, CHROME);
                for p in [b, c] {
                    m.ball(p, V(0.24, 0.25, 0.25), PATINA);
                    m.rod(p, p + v(0.237, 0.0, 0.0), 0.123, BRASS);
                }
                if raised {
                    m.ball(d, V(0.204, 0.211, 0.2), PATINA);
                    m.ball(d + v(0.14, 0.0, 0.0), V(0.105, 0.133, 0.13), SAP);
                    for j in [-1.0, 1.0] {
                        let knuckle = d + v(0.08, 0.202 * j, -0.16);
                        m.rod(d, knuckle, 0.093, CHROME);
                        m.cone(
                            knuckle,
                            d + v(0.23, 0.134 * j, -0.401),
                            0.092,
                            0.041,
                            CHROME,
                        );
                    }
                } else {
                    let tip = d + v(0.18, 0.01, -0.462);
                    m.rod(d, tip, 0.134, PATINA);
                    m.rod(d, d + v(0.085, 0.005, -0.21), 0.142, SAP);
                    m.cone(tip, tip + v(0.205, 0.124, -0.67), 0.096, 0.018, CHROME);
                }
            }
            look.roll = 0.04;
            look.mood = 2;
            look.bearing = 0.104;
            look.height = -0.03;
            None
        }
        "VCHOUND" => {
            // The hound turns on the camera with its jaws open: a skull of
            // plates, trap teeth and two lamps for eyes.
            let hide = PATINA.with(Pattern::Mottle(0.2));
            m.cone(
                v(-1.6, 0.0, -1.5),
                v(-0.45, 0.0, -0.10),
                1.05,
                0.62,
                GUNMETAL,
            );
            for i in 0..5 {
                let k = i as f32 * 0.24;
                let c = v(-1.45 + k, 0.0, -1.32 + 1.22 * k);
                m.rod(c, c + v(0.09, 0.0, 0.11), 0.96 - 0.32 * k, BRASS);
                m.cone(
                    c + v(-0.35, 0.0, 0.62),
                    c + v(-0.75, 0.0, 1.20),
                    0.16,
                    0.02,
                    COPPER,
                );
            }
            m.ball(v(-0.18, 0.0, 0.18), V(0.70, 0.62, 0.56), hide);
            // Muzzle, brow plate and nose.
            m.taper(
                v(0.05, -0.40, -0.16),
                v(1.05, 0.80, 0.48),
                [0.0, 0.30, 0.14, 0.14],
                hide,
            );
            m.taper(
                v(-0.42, -0.30, 0.44),
                v(1.05, 0.60, 0.34),
                [0.10, 0.75, 0.16, 0.16],
                PAINT,
            );
            m.ball(v(1.05, 0.0, 0.12), V(0.14, 0.20, 0.13), SOOT);
            // The lower jaw hangs open over a furnace throat.
            m.taper(
                v(0.10, -0.32, -0.86),
                v(0.86, 0.64, 0.24),
                [0.0, 0.10, 0.06, 0.06],
                GUNMETAL,
            );
            m.ball(v(0.12, 0.0, -0.36), V(0.34, 0.34, 0.30), SOOT);
            m.ball(v(0.22, 0.0, -0.40), V(0.20, 0.20, 0.16), SAP);
            for s in [-1.0, 1.0] {
                m.rod(
                    v(-0.02, 0.44 * s, -0.42),
                    v(-0.02, 0.56 * s, -0.42),
                    0.22,
                    BRASS,
                );
                m.rod(
                    v(0.02, 0.48 * s, -0.44),
                    v(0.62, 0.36 * s, -0.70),
                    0.055,
                    CHROME,
                );
                // Sunken eyes under a hard brow.
                m.ball(v(0.34, 0.42 * s, 0.36), V(0.20, 0.17, 0.15), SOOT);
                m.ball(v(0.43, 0.46 * s, 0.35), V(0.12, 0.11, 0.085), SAP);
                m.taper(
                    v(0.02, 0.42 * s - 0.17, 0.44),
                    v(0.62, 0.34, 0.16),
                    [0.0, 0.18, 0.06, 0.06],
                    BRASS,
                );
                // Ears laid back.
                m.cone(
                    v(-0.30, 0.42 * s, 0.52),
                    v(-0.92, 0.66 * s, 1.06),
                    0.20,
                    0.03,
                    COPPER,
                );
                for i in 0..5 {
                    let x = 0.26 + 0.18 * i as f32;
                    let long = if i == 4 { 0.40 } else { 0.24 };
                    m.cone(
                        v(x, 0.31 * s, -0.12),
                        v(x + 0.04, 0.29 * s, -0.14 - long),
                        0.075,
                        0.010,
                        CHROME,
                    );
                    if i < 4 {
                        m.cone(
                            v(x + 0.05, 0.25 * s, -0.66),
                            v(x + 0.10, 0.25 * s, -0.42),
                            0.065,
                            0.010,
                            CHROME,
                        );
                    }
                }
                for (x, z) in [(0.30, 0.06), (0.55, 0.05), (0.80, 0.03)] {
                    m.ball(v(x, 0.40 * s, z), V(0.05, 0.05, 0.05), BRASS);
                }
            }
            look.roll = -0.12;
            look.mood = 1;
            look.bearing = 0.62;
            look.height = -0.10;
            look.flares = &[(0.60, 0.62, 0.30, [0.15, 0.55, 0.10])];
            None
        }
        "VCCANTOR" => {
            bust(&mut m, SLIME, BRASS, 1.05);
            // Organ pipes rise behind the cowl.
            for i in 0..7 {
                let k = i as f32 - 3.0;
                let h = 1.35 - 0.20 * k.abs();
                m.rod(v(-0.95, 0.38 * k, -2.0), v(-0.95, 0.38 * k, h), 0.17, BRASS);
                m.rod(
                    v(-0.95, 0.38 * k, h - 0.10),
                    v(-0.95, 0.38 * k, h),
                    0.21,
                    COPPER,
                );
                m.taper(
                    v(-0.80, 0.38 * k - 0.09, h - 0.62),
                    v(0.05, 0.18, 0.16),
                    [0.0; 4],
                    SOOT,
                );
            }
            m.cone(
                v(-0.40, 0.0, -1.60),
                v(-0.28, 0.0, -0.55),
                1.05,
                0.72,
                PAINT.metal(0.1),
            );
            m.ball(v(-0.28, 0.0, 0.22), V(0.76, 0.72, 0.92), PAINT.metal(0.1));
            // A long mask of brass with sunken, burning eyes.
            m.cone(v(0.30, 0.0, -0.86), v(0.18, 0.0, 0.06), 0.24, 0.54, BRASS);
            m.ball(v(0.20, 0.0, 0.16), V(0.54, 0.54, 0.62), BRASS);
            m.taper(
                v(0.62, -0.07, -0.34),
                v(0.24, 0.14, 0.62),
                [0.0, 0.16, 0.03, 0.03],
                BRASS,
            );
            for s in [-1.0, 1.0] {
                m.ball(v(0.62, 0.24 * s, 0.13), V(0.14, 0.155, 0.095), SOOT);
                m.ball(v(0.70, 0.235 * s, 0.13), V(0.095, 0.100, 0.065), SAP);
                m.cone(
                    v(0.74, 0.08 * s, 0.24),
                    v(0.56, 0.44 * s, 0.40),
                    0.055,
                    0.03,
                    COPPER,
                );
            }
            // It sings: the mouth stands open on the light within.
            m.ball(v(0.44, 0.0, -0.52), V(0.17, 0.20, 0.27), COPPER);
            m.ball(v(0.50, 0.0, -0.52), V(0.145, 0.155, 0.22), SOOT);
            m.ball(v(0.53, 0.0, -0.57), V(0.125, 0.095, 0.12), SAP);
            look.roll = 0.14;
            look.mood = 1;
            look.bearing = -0.28;
            look.height = -0.20;
            look.flares = &[(0.62, 0.02, 0.5, [0.15, 0.55, 0.10])];
            None
        }
        _ => panic!("no portrait of {id}"),
    };
    (Star { model: m, flesh }, look)
}
