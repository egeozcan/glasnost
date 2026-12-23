//! The vehicles, ships and aircraft of the three sides.
//!
//! - The Compact's craft float on a glowing ring: pale curved shells,
//!   glass, hoops.
//! - The Combine's roll on tracks: slabs of iron, stacks and big bores.
//! - The Choir's walk or swim: shells, spines and sap.

use crate::buildings::{limb, ring};
use crate::solid::{HOUSE as PAINT, Mat, Model, Pattern, V, glow, mat};
use crate::voxels::{Craft, Section};

const X: V = V(1.0, 0.0, 0.0);
const Y: V = V(0.0, 1.0, 0.0);
const Z: V = V(0.0, 0.0, 1.0);

/// Paint in the owner's colour, in riveted plates.
const HOUSE: Mat = PAINT.with(Pattern::Hull(0.33));
const WHITE: Mat = mat(0.70, 0.77, 0.86).with(Pattern::Hull(0.31));
const SHELL: Mat = mat(0.42, 0.51, 0.61).with(Pattern::Hull(0.23));
const GLASS: Mat = mat(0.12, 0.34, 0.52).with(Pattern::Hull(0.24));
const CYAN: Mat = glow(0.35, 1.0, 0.95);

const IRON: Mat = mat(0.40, 0.39, 0.385).with(Pattern::Hull(0.25));
const PLATE: Mat = mat(0.56, 0.54, 0.51).with(Pattern::Hull(0.16));
const DARK: Mat = mat(0.15, 0.14, 0.14);
const RUST: Mat = mat(0.58, 0.31, 0.20).with(Pattern::Hull(0.19));
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const TREAD: Mat = mat(0.20, 0.19, 0.18).with(Pattern::Ribs(0.10));

const HIDE: Mat = mat(0.36, 0.22, 0.54).with(Pattern::Flesh(0.13));
const BONE: Mat = mat(0.76, 0.69, 0.51).with(Pattern::Mottle(0.05));
/// Dark horny plate.
const CHITIN: Mat = mat(0.13, 0.22, 0.18).with(Pattern::Mottle(0.08));
const LEAF: Mat = mat(0.24, 0.50, 0.24).with(Pattern::Mottle(0.06));
const SAP: Mat = glow(0.45, 1.0, 0.30);

const ORE: Mat = mat(0.95, 0.68, 0.16);
const HAZARD: Mat = mat(0.95, 0.70, 0.12).with(Pattern::Hazard(0.16));
const SCREW: Mat = mat(0.62, 0.60, 0.56);

/// The craft with the given id.
///
/// # Panics
///
/// On an id the pack does not have.
pub fn craft(id: &str) -> Craft {
    let c = match &id[..2] {
        "ME" => meridian(id),
        "KI" => kiln(id),
        "VC" => choir(id),
        _ => stray(id),
    };
    // The small ones are drawn larger than life, to read at a glance.
    c.scale(match id {
        "MESKIFF" | "KIRIVET" => 1.22,
        "VCBEETLE" => 1.18,
        "MEVIGIL" | "KIRATTLE" | "VCTHORN" | "MEKITE" | "KIGYRO" | "VCWASP" => 1.25,
        "MELENS" | "KITHUMP" | "VCSNAIL" | "MEGLEAN" | "KIHAUL" | "VCGRAZE" => 1.15,
        "MESWIFT" | "VCMOTH" | "MEKEEL" | "KITUG" => 1.15,
        "MEHALO" | "MEFOUND" | "KIWORKS" => 1.12,
        "VCMOTHER" | "KIDREAD" => 1.16,
        _ => 1.0,
    })
}

/// Every id [`craft`] knows.
pub const IDS: [&str; 41] = [
    "MEFOUND", "MEGLEAN", "MESKIFF", "MEHALO", "MEVIGIL", "MELENS", "MEBARGE", "MEKEEL", "MESPIRE",
    "MESWIFT", "MEKITE", //
    "KIWORKS", "KIHAUL", "KIRIVET", "KIANVIL", "KIRATTLE", "KITHUMP", "KICRATE", "KITUG",
    "KIDREAD", "KIBOMB", "KIGYRO", //
    "VCMOTHER", "VCGRAZE", "VCBEETLE", "VCBEHEM", "VCTHORN", "VCSNAIL", "VCLOUSE", "VCEEL",
    "VCKRAKEN", "VCMOTH", "VCWASP", //
    "METURR", "MEFLAKT", "KITURR", "KIFLAKT", "VCTURR", "VCFLAKT", //
    "CVCAR", "CVLORRY",
];

fn single(m: Model) -> Craft {
    Craft {
        body: vec![Section::fixed(m)],
        ..Craft::default()
    }
}

/// The glowing lift ring under a floating hull.
fn lift(m: &mut Model, x: f32, rx: f32, ry: f32) {
    m.ball(V(x, 0.0, 0.10), V(rx, ry, 0.07), CYAN);
    m.ball(
        V(x, 0.0, 0.14),
        V(rx * 1.06, ry * 1.06, 0.07),
        mat(0.42, 0.48, 0.54),
    );
}

/// What every beast of the Choir carries: a crest of bone thorns down its
/// back from `a` to `b`, `h` high.
fn crest(m: &mut Model, a: V, b: V, h: f32, n: i32) {
    for i in 0..n {
        let t = i as f32 / (n - 1).max(1) as f32;
        let p = a + (b - a).times(t);
        let h = h * (1.0 - 0.45 * t);
        m.cone(p, p + V(-0.45 * h, 0.0, h), 0.18 * h + 0.018, 0.008, BONE);
    }
}

fn meridian(id: &str) -> Craft {
    let mut m = Model::new();
    match id {
        "MEFOUND" => {
            lift(&mut m, 0.0, 0.62, 0.40);
            m.ball(V(0.0, 0.0, 0.20), V(0.72, 0.42, 0.18), WHITE);
            m.ball(V(0.0, 0.0, 0.20), V(0.735, 0.435, 0.05), HOUSE);
            m.ball(
                V(-0.12, 0.0, 0.32),
                V(0.40, 0.36, 0.30),
                GLASS.with(Pattern::Hull(0.14)),
            );
            ring(&mut m, V(-0.12, 0.0, 0.32), (X, Y), 0.40, 0.045, WHITE);
            ring(&mut m, V(-0.12, 0.0, 0.32), (Y, Z), 0.38, 0.035, WHITE);
            m.ball(V(0.50, 0.0, 0.28), V(0.14, 0.17, 0.10), GLASS);
            // The base it unfolds into rides along: two drums at the sides and
            // the printing arch folded over the stern.
            for s in [-1.0, 1.0] {
                m.rod(
                    V(0.20, 0.30 * s, 0.20),
                    V(0.20, 0.30 * s, 0.42),
                    0.14,
                    WHITE,
                );
                m.rod(
                    V(0.20, 0.30 * s, 0.32),
                    V(0.20, 0.30 * s, 0.37),
                    0.15,
                    HOUSE,
                );
                m.ball(V(0.20, 0.30 * s, 0.42), V(0.125, 0.125, 0.09), GLASS);
                limb(
                    &mut m,
                    &[
                        V(-0.52, 0.34 * s, 0.24),
                        V(-0.64, 0.33 * s, 0.56),
                        V(-0.58, 0.18 * s, 0.80),
                        V(-0.56, 0.0, 0.86),
                    ],
                    0.055,
                    0.05,
                    WHITE,
                );
            }
            m.ball(V(-0.56, 0.0, 0.84), V(0.09, 0.09, 0.07), HOUSE);
            m.ball(V(-0.56, 0.0, 0.76), V(0.05, 0.05, 0.05), CYAN);
            m.cone(V(-0.12, 0.0, 0.55), V(-0.12, 0.0, 0.88), 0.03, 0.012, WHITE);
            m.ball(V(-0.12, 0.0, 0.88), V(0.04, 0.04, 0.04), CYAN);
        }
        "MEGLEAN" => {
            lift(&mut m, 0.0, 0.42, 0.30);
            m.ball(V(-0.05, 0.0, 0.20), V(0.50, 0.32, 0.13), WHITE);
            // Two ore globes and a collecting hoop in front.
            for x in [-0.32, 0.02] {
                m.ball(V(x, 0.0, 0.34), V(0.20, 0.24, 0.20), ORE);
                ring(&mut m, V(x, 0.0, 0.34), (Y, Z), 0.24, 0.03, WHITE);
            }
            m.ball(V(0.28, 0.0, 0.30), V(0.12, 0.15, 0.11), GLASS);
            m.slab(V(-0.46, -0.30, 0.20), V(0.55, 0.05, 0.09), HOUSE);
            m.slab(V(-0.46, 0.25, 0.20), V(0.55, 0.05, 0.09), HOUSE);
            limb(
                &mut m,
                &[
                    V(0.25, 0.26, 0.20),
                    V(0.50, 0.30, 0.14),
                    V(0.62, 0.0, 0.10),
                    V(0.50, -0.30, 0.14),
                    V(0.25, -0.26, 0.20),
                ],
                0.05,
                0.05,
                HOUSE,
            );
            m.ball(V(0.50, 0.0, 0.08), V(0.09, 0.22, 0.03), CYAN);
        }
        "MESKIFF" => {
            // An open hover trike: a snub seat pod with a windscreen, and two
            // long lift floats held well out on arms, with daylight between.
            m.ball(V(-0.08, 0.0, 0.19), V(0.32, 0.13, 0.10), SHELL);
            m.cone(V(0.10, 0.0, 0.18), V(0.60, 0.0, 0.13), 0.10, 0.012, HOUSE);
            m.ball(V(0.08, 0.0, 0.29), V(0.07, 0.10, 0.09), GLASS);
            m.ball(V(-0.08, 0.0, 0.10), V(0.22, 0.10, 0.04), CYAN);
            for s in [-1.0, 1.0] {
                m.rod(V(-0.20, 0.0, 0.20), V(-0.24, 0.34 * s, 0.17), 0.030, SHELL);
                m.rod(V(0.12, 0.0, 0.18), V(0.16, 0.34 * s, 0.17), 0.030, SHELL);
                m.cone(
                    V(-0.44, 0.34 * s, 0.14),
                    V(0.26, 0.34 * s, 0.14),
                    0.070,
                    0.070,
                    WHITE,
                );
                m.ball(V(0.27, 0.34 * s, 0.14), V(0.16, 0.075, 0.075), HOUSE);
                m.ball(V(-0.08, 0.34 * s, 0.08), V(0.34, 0.055, 0.035), CYAN);
                m.ball(V(-0.45, 0.34 * s, 0.14), V(0.04, 0.055, 0.055), CYAN);
            }
            m.rod(V(-0.44, 0.0, 0.20), V(-0.36, 0.0, 0.20), 0.07, CYAN);
            let mut t = Model::new();
            t.rod(V(-0.14, 0.0, 0.27), V(-0.14, 0.0, 0.36), 0.075, HOUSE);
            t.ball(V(-0.14, 0.0, 0.37), V(0.10, 0.08, 0.06), WHITE);
            let mut b = Model::new();
            b.rod(V(-0.06, 0.0, 0.38), V(0.36, 0.0, 0.38), 0.025, SHELL);
            b.ball(V(0.36, 0.0, 0.38), V(0.04, 0.035, 0.035), CYAN);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: Some(b),
            };
        }
        "MEHALO" => {
            lift(&mut m, 0.0, 0.40, 0.40);
            m.ball(V(0.0, 0.0, 0.20), V(0.40, 0.40, 0.13), WHITE);
            ring(&mut m, V(0.0, 0.0, 0.22), (X, Y), 0.50, 0.055, HOUSE);
            for i in 0..4 {
                let d = V(0.5, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.785);
                m.rod(V(0.0, 0.0, 0.22), V(d.0, d.1, 0.22), 0.04, WHITE);
            }
            let mut t = Model::new();
            t.ball(V(-0.03, 0.0, 0.34), V(0.25, 0.23, 0.15), WHITE);
            t.ball(V(0.03, 0.0, 0.41), V(0.14, 0.13, 0.12), GLASS);
            t.slab(V(-0.32, -0.09, 0.31), V(0.12, 0.18, 0.08), HOUSE);
            let mut b = Model::new();
            for s in [-1.0, 1.0] {
                b.rod(
                    V(0.10, 0.11 * s, 0.35),
                    V(0.58, 0.11 * s, 0.35),
                    0.042,
                    WHITE,
                );
                b.rod(
                    V(0.38, 0.11 * s, 0.35),
                    V(0.44, 0.11 * s, 0.35),
                    0.058,
                    HOUSE,
                );
                b.ball(V(0.60, 0.11 * s, 0.35), V(0.045, 0.045, 0.045), CYAN);
            }
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: Some(b),
            };
        }
        "MEVIGIL" => {
            lift(&mut m, 0.0, 0.36, 0.24);
            m.taper(
                V(-0.42, -0.24, 0.14),
                V(0.82, 0.48, 0.12),
                [0.05, 0.14, 0.05, 0.05],
                SHELL,
            );
            m.slab(V(-0.40, -0.255, 0.16), V(0.68, 0.51, 0.055), HOUSE);
            m.slab(V(-0.36, -0.17, 0.24), V(0.46, 0.34, 0.04), WHITE);
            m.ball(V(0.27, 0.0, 0.27), V(0.13, 0.15, 0.10), GLASS);
            // Four tubes held aloft in a fan before a listening plate.
            let mut t = Model::new();
            const CRADLE: Mat = mat(0.24, 0.34, 0.47);
            t.rod(V(-0.08, 0.0, 0.22), V(-0.08, 0.0, 0.42), 0.09, CRADLE);
            t.rod(V(-0.12, -0.38, 0.42), V(-0.12, 0.38, 0.42), 0.105, CRADLE);
            for s in [-0.29, -0.14, 0.14, 0.29] {
                t.rod(V(-0.15, s, 0.45), V(0.06, s, 0.76), 0.064, WHITE);
                t.rod(V(-0.12, s, 0.50), V(-0.06, s, 0.58), 0.074, HOUSE);
                t.rod(V(0.055, s, 0.752), V(0.072, s, 0.778), 0.050, CYAN);
            }
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: None,
            };
        }
        "MELENS" => {
            lift(&mut m, -0.1, 0.40, 0.18);
            m.ball(V(-0.10, 0.0, 0.20), V(0.50, 0.20, 0.10), WHITE);
            m.rod(V(-0.48, 0.0, 0.30), V(0.42, 0.0, 0.30), 0.055, SHELL);
            // Three hoops narrowing to the front, the first a great lens.
            for (x, r) in [(-0.36, 0.16), (-0.02, 0.23), (0.36, 0.31)] {
                ring(
                    &mut m,
                    V(x, 0.0, 0.34),
                    (Y, V(-0.42, 0.0, 0.907)),
                    r,
                    0.035,
                    if r > 0.3 { HOUSE } else { WHITE },
                );
            }
            let out = V(0.907, 0.0, 0.42);
            m.rod(
                V(0.35, 0.0, 0.335),
                V(0.35, 0.0, 0.335) + out.times(0.03),
                0.28,
                GLASS,
            );
            m.rod(
                V(0.38, 0.0, 0.35),
                V(0.38, 0.0, 0.35) + out.times(0.02),
                0.15,
                CYAN,
            );
            // Outriggers with lamps mark it from every side.
            for s in [-1.0, 1.0] {
                m.rod(
                    V(-0.20, 0.10 * s, 0.22),
                    V(-0.30, 0.44 * s, 0.17),
                    0.035,
                    SHELL,
                );
                m.ball(V(-0.30, 0.46 * s, 0.17), V(0.13, 0.06, 0.06), WHITE);
                m.ball(V(-0.17, 0.46 * s, 0.17), V(0.04, 0.045, 0.045), CYAN);
            }
            // Three stays meet at a bead before the glass.
            let bead = V(0.36, 0.0, 0.34) + out.times(0.30);
            for (y, z) in [(-0.28, 0.22), (0.28, 0.22), (0.0, 0.64)] {
                m.rod(V(0.42 - 0.35 * z, y, z), bead, 0.018, WHITE);
            }
            m.ball(bead, V(0.045, 0.045, 0.045), CYAN);
            m.ball(V(-0.50, 0.0, 0.26), V(0.12, 0.14, 0.12), GLASS);
            m.slab(V(-0.42, -0.21, 0.18), V(0.5, 0.42, 0.03), HOUSE);
        }
        "MEBARGE" => {
            // A troop ferry: a long white cabin with a row of lit windows, a
            // ramp let down at the bow, fat floats along the sides.
            lift(&mut m, 0.0, 0.54, 0.34);
            m.slab(V(-0.58, -0.31, 0.14), V(1.00, 0.62, 0.12), SHELL);
            m.slab(V(-0.54, -0.24, 0.24), V(0.70, 0.48, 0.20), WHITE);
            m.rod(V(-0.54, 0.0, 0.40), V(0.16, 0.0, 0.40), 0.24, WHITE);
            for x in [-0.52, -0.28, -0.04] {
                m.rod(V(x, 0.0, 0.40), V(x + 0.05, 0.0, 0.40), 0.255, HOUSE);
            }
            for s in [-1.0, 1.0] {
                for x in [-0.42, -0.30, -0.18, -0.06, 0.06] {
                    m.slab(V(x, 0.235 * s - 0.02, 0.32), V(0.07, 0.04, 0.09), CYAN);
                }
                m.rod(
                    V(-0.60, 0.37 * s, 0.17),
                    V(0.36, 0.37 * s, 0.17),
                    0.095,
                    HOUSE,
                );
                m.ball(V(0.36, 0.37 * s, 0.17), V(0.13, 0.095, 0.095), HOUSE);
                m.rod(
                    V(-0.67, 0.37 * s, 0.17),
                    V(-0.60, 0.37 * s, 0.17),
                    0.065,
                    CYAN,
                );
                // The bow gate's posts.
                m.rod(
                    V(0.38, 0.25 * s, 0.24),
                    V(0.38, 0.25 * s, 0.50),
                    0.03,
                    WHITE,
                );
            }
            // The dark doorway and the ramp before it.
            m.slab(
                V(0.15, -0.17, 0.26),
                V(0.03, 0.34, 0.26),
                mat(0.08, 0.11, 0.17),
            );
            m.wedge(V(0.38, -0.24, 0.06), V(0.34, 0.48, 0.16), 0.0, 0.0, SHELL);
            for i in 0..3 {
                let x = 0.22 + 0.07 * i as f32;
                m.slab(V(x, -0.20, 0.26), V(0.03, 0.40, 0.012), CYAN);
            }
            m.ball(V(-0.40, 0.0, 0.64), V(0.12, 0.14, 0.09), GLASS);
        }
        "MEKEEL" => {
            for s in [-1.0, 1.0] {
                m.cone(
                    V(-0.55, 0.24 * s, 0.07),
                    V(0.35, 0.24 * s, 0.07),
                    0.09,
                    0.09,
                    WHITE,
                );
                m.cone(
                    V(0.35, 0.24 * s, 0.07),
                    V(0.75, 0.24 * s, 0.12),
                    0.09,
                    0.015,
                    WHITE,
                );
                m.slab(V(-0.52, 0.24 * s - 0.095, 0.06), V(0.8, 0.19, 0.035), HOUSE);
            }
            m.taper(
                V(-0.45, -0.24, 0.13),
                V(0.70, 0.48, 0.10),
                [0.03, 0.12, 0.0, 0.0],
                SHELL,
            );
            for s in [-1.0, 1.0] {
                m.rod(
                    V(-0.50, 0.33 * s, 0.05),
                    V(0.34, 0.33 * s, 0.05),
                    0.02,
                    CYAN,
                );
            }
            ring(&mut m, V(-0.44, 0.0, 0.32), (Y, Z), 0.22, 0.035, WHITE);
            m.ball(V(-0.22, 0.0, 0.25), V(0.18, 0.15, 0.14), GLASS);
            m.cone(V(-0.38, 0.0, 0.22), V(-0.44, 0.0, 0.58), 0.03, 0.012, WHITE);
            let mut t = Model::new();
            t.ball(V(0.0, 0.0, 0.27), V(0.12, 0.12, 0.09), WHITE);
            t.rod(V(0.0, 0.0, 0.23), V(0.0, 0.0, 0.26), 0.13, HOUSE);
            t.rod(V(0.05, 0.0, 0.30), V(0.36, 0.0, 0.30), 0.03, WHITE);
            t.ball(V(0.37, 0.0, 0.30), V(0.04, 0.04, 0.04), CYAN);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t.at(V(0.16, 0.0, 0.0))),
                barrel: None,
            };
        }
        "MESPIRE" => {
            m.cone(V(-0.85, 0.0, 0.10), V(0.50, 0.0, 0.10), 0.16, 0.18, WHITE);
            m.cone(V(0.50, 0.0, 0.10), V(1.15, 0.0, 0.18), 0.18, 0.015, WHITE);
            for s in [-1.0, 1.0] {
                m.cone(
                    V(-0.70, 0.36 * s, 0.05),
                    V(0.10, 0.36 * s, 0.06),
                    0.07,
                    0.01,
                    WHITE,
                );
                m.slab(
                    V(-0.60, if s > 0.0 { 0.10 } else { -0.36 }, 0.10),
                    V(0.22, 0.26, 0.05),
                    SHELL,
                );
            }
            m.slab(V(-0.80, -0.19, 0.14), V(1.35, 0.38, 0.05), HOUSE);
            m.slab(V(-0.78, -0.15, 0.17), V(1.28, 0.30, 0.05), SHELL);
            for s in [-1.0, 1.0] {
                m.rod(
                    V(-0.84, 0.17 * s, 0.05),
                    V(0.60, 0.17 * s, 0.05),
                    0.022,
                    CYAN,
                );
            }
            ring(&mut m, V(-0.62, 0.0, 0.30), (Y, Z), 0.27, 0.04, WHITE);
            m.ball(V(-0.62, 0.0, 0.57), V(0.06, 0.06, 0.06), HOUSE);
            // A stepped tower crowned with a lens.
            for (i, r) in [0.23, 0.19, 0.15].into_iter().enumerate() {
                let z = 0.20 + 0.16 * i as f32;
                m.rod(V(-0.18, 0.0, z), V(-0.18, 0.0, z + 0.12), r - 0.03, GLASS);
                m.rod(V(-0.18, 0.0, z + 0.11), V(-0.18, 0.0, z + 0.16), r, WHITE);
            }
            m.ball(V(-0.18, 0.0, 0.80), V(0.10, 0.10, 0.12), CYAN);
            ring(&mut m, V(-0.18, 0.0, 0.80), (X, Y), 0.20, 0.03, HOUSE);
            for x in [0.30, 0.52] {
                m.ball(V(x, 0.0, 0.24), V(0.09, 0.10, 0.09), WHITE);
                m.ball(V(x, 0.0, 0.31), V(0.04, 0.04, 0.04), CYAN);
            }
        }
        "MESWIFT" => {
            // A white delta swept far back, twin fins and a glowing hoop of an
            // engine at the tail.
            m.cone(V(-0.38, 0.0, 0.14), V(0.10, 0.0, 0.15), 0.12, 0.12, WHITE);
            m.cone(V(0.10, 0.0, 0.15), V(0.70, 0.0, 0.11), 0.12, 0.012, WHITE);
            m.ball(V(0.20, 0.0, 0.23), V(0.20, 0.075, 0.075), GLASS);
            for s in [-1.0, 1.0] {
                for i in 0..12 {
                    let t = i as f32 / 11.0;
                    let y = 0.08 + 0.52 * t;
                    let front = 0.28 - 0.66 * t;
                    let back = -0.40 - 0.08 * t;
                    m.slab(
                        V(back, if s > 0.0 { y } else { -y - 0.05 }, 0.10),
                        V(front - back, 0.05, 0.045),
                        if (0.42..0.78).contains(&t) {
                            HOUSE
                        } else {
                            WHITE
                        },
                    );
                }
                m.rod(
                    V(0.26, 0.10 * s, 0.13),
                    V(-0.42, 0.62 * s, 0.13),
                    0.028,
                    SHELL,
                );
                m.wedge(
                    V(-0.52, 0.27 * s - 0.02, 0.13),
                    V(0.26, 0.04, 0.26),
                    0.10,
                    0.0,
                    HOUSE,
                );
                m.rod(
                    V(-0.12, 0.34 * s, 0.07),
                    V(0.10, 0.34 * s, 0.07),
                    0.045,
                    SHELL,
                );
                m.ball(V(0.11, 0.34 * s, 0.07), V(0.045, 0.04, 0.04), CYAN);
            }
            ring(&mut m, V(-0.44, 0.0, 0.15), (Y, Z), 0.15, 0.04, WHITE);
            m.rod(V(-0.47, 0.0, 0.15), V(-0.41, 0.0, 0.15), 0.12, CYAN);
        }
        "MEKITE" => {
            // Four small lift hoops round a slung cabin, a gun under each side.
            m.ball(V(0.02, 0.0, 0.16), V(0.36, 0.15, 0.14), WHITE);
            m.ball(V(0.22, 0.0, 0.19), V(0.17, 0.12, 0.11), GLASS);
            for (x, y) in [(0.24, 0.36), (0.24, -0.36), (-0.34, 0.32), (-0.34, -0.32)] {
                let c = V(x, y, 0.24);
                m.rod(V(x * 0.4, 0.0, 0.20), c, 0.035, SHELL);
                ring(
                    &mut m,
                    c,
                    (X, Y),
                    0.155,
                    0.035,
                    if x > 0.0 { HOUSE } else { WHITE },
                );
                m.rod(c, c + V(0.0, 0.0, 0.02), 0.12, CYAN);
                m.rod(c, c + V(0.0, 0.0, 0.05), 0.045, WHITE);
            }
            for s in [-1.0, 1.0] {
                m.rod(
                    V(0.0, 0.11 * s, 0.03),
                    V(0.52, 0.11 * s, 0.02),
                    0.038,
                    SHELL,
                );
                m.rod(
                    V(0.34, 0.11 * s, 0.02),
                    V(0.41, 0.11 * s, 0.02),
                    0.055,
                    HOUSE,
                );
                m.ball(V(0.53, 0.11 * s, 0.02), V(0.045, 0.04, 0.04), CYAN);
            }
            m.cone(V(-0.30, 0.0, 0.18), V(-0.62, 0.0, 0.22), 0.07, 0.03, WHITE);
            m.wedge(V(-0.68, -0.02, 0.20), V(0.16, 0.04, 0.22), 0.05, 0.0, HOUSE);
        }
        "METURR" | "MEFLAKT" => {
            // Base-defence turrets stand on their pedestal's top.
            let z = 0.42;
            if id == "METURR" {
                m.ball(V(0.0, 0.0, z + 0.10), V(0.21, 0.20, 0.17), WHITE);
                m.ball(V(0.08, 0.0, z + 0.17), V(0.11, 0.11, 0.09), GLASS);
                m.rod(V(0.10, 0.0, z + 0.10), V(0.52, 0.0, z + 0.10), 0.045, WHITE);
                m.rod(V(0.34, 0.0, z + 0.10), V(0.39, 0.0, z + 0.10), 0.07, HOUSE);
                m.ball(V(0.54, 0.0, z + 0.10), V(0.055, 0.055, 0.055), CYAN);
            } else {
                m.ball(V(0.0, 0.0, z + 0.06), V(0.14, 0.14, 0.12), WHITE);
                m.rod(
                    V(0.0, -0.26, z + 0.14),
                    V(0.0, 0.26, z + 0.14),
                    0.045,
                    HOUSE,
                );
                for s in [-0.24, 0.24] {
                    for dz in [0.0, 0.13] {
                        m.rod(
                            V(-0.14, s, z + dz + 0.02),
                            V(0.16, s, z + dz + 0.24),
                            0.058,
                            WHITE,
                        );
                        m.ball(V(0.16, s, z + dz + 0.24), V(0.045, 0.045, 0.045), CYAN);
                    }
                }
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

/// A pair of tracks `w` apart, from the rear `x` over length `l`.
fn tracks(m: &mut Model, x: f32, l: f32, w: f32, k: f32, h: f32) {
    for s in [-1.0, 1.0] {
        let y = s * w - k / 2.0;
        m.taper(
            V(x, y, 0.0),
            V(l, k, h * 0.55),
            [-0.06, -0.06, 0.0, 0.0],
            TREAD,
        );
        m.taper(
            V(x - 0.06, y, h * 0.55),
            V(l + 0.12, k, h * 0.45),
            [0.08, 0.08, 0.0, 0.0],
            TREAD,
        );
        let out = s * (w + k / 2.0);
        for i in 0..4 {
            let u = x + l * (i as f32 + 0.5) / 4.0;
            m.rod(
                V(u, out - 0.02, h * 0.42),
                V(u, out + 0.02, h * 0.42),
                h * 0.26,
                IRON,
            );
        }
    }
}

/// A ship's hull from the stern `x0` to the bow `x1`: straight sides, then a
/// bow that narrows and rises.
fn hull(m: &mut Model, x0: f32, x1: f32, w: f32, h: f32, tone: Mat) {
    let l = x1 - x0;
    m.taper(
        V(x0, -w, 0.0),
        V(l * 0.62, w * 2.0, h),
        [-0.03, 0.0, -0.02, -0.02],
        tone,
    );
    for i in 0..8 {
        let u = i as f32 / 8.0;
        let k = (1.0 - u * u).sqrt();
        m.slab(
            V(x0 + l * (0.62 + 0.38 * u), -w * k, 0.0),
            V(l * 0.049, w * 2.0 * k, h * (1.0 + 0.35 * u * u)),
            tone,
        );
    }
}

fn stack(m: &mut Model, x: f32, y: f32, z: f32, h: f32, r: f32) {
    m.rod(V(x, y, z), V(x, y, z + h), r, DARK);
    m.rod(V(x, y, z + h - 0.05), V(x, y, z + h), r + 0.018, IRON);
    m.rod(
        V(x, y, z + h - 0.02),
        V(x, y, z + h + 0.015),
        r * 0.62,
        EMBER,
    );
}

fn kiln(id: &str) -> Craft {
    let mut m = Model::new();
    let riveted = IRON.with(Pattern::Hull(0.16));
    match id {
        "KIWORKS" => {
            tracks(&mut m, -0.62, 1.24, 0.36, 0.20, 0.24);
            m.slab(V(-0.66, -0.34, 0.16), V(1.28, 0.68, 0.18), riveted);
            m.slab(
                V(-0.62, -0.30, 0.34),
                V(0.78, 0.60, 0.26),
                RUST.with(Pattern::Bricks(0.09)),
            );
            m.wedge(
                V(-0.64, -0.32, 0.60),
                V(0.82, 0.64, 0.16),
                0.02,
                0.30,
                HOUSE,
            );
            m.slab(V(0.24, -0.26, 0.34), V(0.30, 0.52, 0.24), IRON);
            m.slab(V(0.52, -0.20, 0.44), V(0.04, 0.40, 0.10), EMBER);
            // The crane of the coming yard, half raised: a boom from the
            // tail to over the bow, its frame and its hook.
            let boom = HAZARD;
            for s in [-0.10, 0.10] {
                m.rod(V(-0.42, s, 0.66), V(0.78, s * 0.4, 1.00), 0.032, boom);
                m.rod(V(0.10, s * 2.4, 0.56), V(0.02, 0.0, 1.16), 0.03, DARK);
            }
            for k in 0..5 {
                let t = k as f32 / 5.0;
                let p = |t: f32, s: f32| V(-0.42 + 1.2 * t, s * (0.10 - 0.06 * t), 0.66 + 0.34 * t);
                m.rod(p(t, -1.0), p(t + 0.2, 1.0), 0.018, DARK);
            }
            m.rod(V(0.02, 0.0, 1.16), V(0.78, 0.0, 1.00), 0.014, DARK);
            m.rod(V(0.02, 0.0, 1.16), V(-0.42, 0.0, 0.72), 0.014, DARK);
            m.rod(V(0.78, 0.0, 1.00), V(0.78, 0.0, 0.62), 0.014, DARK);
            m.slab(V(0.71, -0.08, 0.50), V(0.14, 0.16, 0.13), HOUSE);
            m.slab(V(-0.20, 0.29, 0.40), V(0.26, 0.03, 0.12), EMBER);
            m.slab(V(-0.20, -0.32, 0.40), V(0.26, 0.03, 0.12), EMBER);
            stack(&mut m, -0.50, 0.24, 0.55, 0.40, 0.06);
            stack(&mut m, -0.50, -0.24, 0.55, 0.40, 0.06);
        }
        "KIHAUL" => {
            tracks(&mut m, -0.46, 0.84, 0.28, 0.15, 0.20);
            m.slab(V(-0.48, -0.27, 0.14), V(0.84, 0.54, 0.12), riveted);
            m.taper(
                V(-0.48, -0.22, 0.26),
                V(0.54, 0.44, 0.26),
                [-0.05, -0.05, -0.08, -0.08],
                RUST.with(Pattern::Ribs(0.12)),
            );
            m.slab(V(-0.52, -0.29, 0.50), V(0.62, 0.58, 0.035), HOUSE);
            m.taper(
                V(-0.46, -0.23, 0.50),
                V(0.50, 0.46, 0.13),
                [0.16, 0.16, 0.16, 0.16],
                ORE.with(Pattern::Mottle(0.05)),
            );
            m.slab(V(0.14, -0.20, 0.26), V(0.20, 0.24, 0.24), IRON);
            m.slab(V(0.32, -0.17, 0.36), V(0.03, 0.18, 0.09), EMBER);
            // The toothed drum.
            m.rod(V(0.54, -0.34, 0.15), V(0.54, 0.34, 0.15), 0.11, DARK);
            for i in 0..5 {
                let y = -0.30 + i as f32 * 0.15;
                m.rod(
                    V(0.54, y - 0.025, 0.15),
                    V(0.54, y + 0.025, 0.15),
                    0.15,
                    mat(0.90, 0.70, 0.12),
                );
            }
            for s in [-0.33, 0.33] {
                m.rod(V(0.30, s, 0.24), V(0.54, s, 0.15), 0.035, IRON);
            }
        }
        "KIRIVET" => {
            // A motor tricycle: one wheel in a fork ahead, two great drive
            // wheels behind, a brick firebox between them and the rider in
            // the open at a pintle gun.
            for s in [-1.0, 1.0] {
                m.rod(
                    V(-0.20, 0.17 * s, 0.17),
                    V(-0.20, 0.27 * s, 0.17),
                    0.175,
                    DARK,
                );
                m.rod(
                    V(-0.20, 0.265 * s, 0.17),
                    V(-0.20, 0.285 * s, 0.17),
                    0.095,
                    IRON,
                );
                m.rod(
                    V(-0.20, 0.28 * s, 0.17),
                    V(-0.20, 0.295 * s, 0.17),
                    0.04,
                    EMBER,
                );
                // Mudguards in the owner's colour.
                m.slab(V(-0.36, 0.22 * s - 0.06, 0.345), V(0.32, 0.12, 0.03), HOUSE);
                m.rod(
                    V(0.16, 0.045 * s, 0.32),
                    V(0.40, 0.055 * s, 0.13),
                    0.022,
                    IRON,
                );
                m.rod(V(0.17, 0.0, 0.36), V(0.10, 0.17 * s, 0.40), 0.018, DARK);
            }
            m.rod(V(0.40, -0.035, 0.12), V(0.40, 0.035, 0.12), 0.125, DARK);
            m.rod(V(0.40, -0.05, 0.12), V(0.40, 0.05, 0.12), 0.055, IRON);
            m.slab(V(0.30, -0.05, 0.255), V(0.22, 0.10, 0.025), HOUSE);
            m.ball(V(0.24, 0.0, 0.34), V(0.05, 0.05, 0.05), EMBER);
            m.slab(
                V(-0.40, -0.15, 0.14),
                V(0.30, 0.30, 0.17),
                RUST.with(Pattern::Bricks(0.05)),
            );
            m.slab(V(-0.415, -0.08, 0.17), V(0.02, 0.16, 0.10), EMBER);
            m.taper(
                V(-0.12, -0.09, 0.15),
                V(0.34, 0.18, 0.15),
                [0.0, 0.08, 0.02, 0.02],
                HOUSE,
            );
            stack(&mut m, -0.34, 0.09, 0.30, 0.20, 0.04);
            // The rider.
            m.cone(V(-0.06, 0.0, 0.28), V(-0.04, 0.0, 0.45), 0.075, 0.065, DARK);
            m.ball(
                V(-0.03, 0.0, 0.51),
                V(0.055, 0.055, 0.06),
                mat(0.80, 0.58, 0.42),
            );
            m.ball(V(-0.04, 0.0, 0.55), V(0.065, 0.065, 0.045), HOUSE);
            let mut t = Model::new();
            t.rod(V(-0.27, 0.0, 0.30), V(-0.27, 0.0, 0.60), 0.03, IRON);
            t.slab(V(-0.29, -0.09, 0.58), V(0.03, 0.18, 0.13), PLATE);
            let mut b = Model::new();
            b.rod(V(-0.30, 0.0, 0.64), V(0.18, 0.0, 0.65), 0.032, DARK);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: Some(b),
            };
        }
        "KIANVIL" => {
            tracks(&mut m, -0.58, 1.16, 0.42, 0.25, 0.27);
            m.slab(V(-0.60, -0.34, 0.14), V(1.16, 0.68, 0.20), riveted);
            for s in [-1.0, 1.0] {
                m.slab(V(-0.50, 0.42 * s - 0.13, 0.275), V(0.92, 0.26, 0.03), HOUSE);
            }
            m.slab(V(-0.32, -0.27, 0.33), V(0.80, 0.54, 0.02), PLATE);
            m.wedge(
                V(0.46, -0.52, 0.10),
                V(0.24, 1.04, 0.17),
                0.10,
                0.02,
                mat(0.90, 0.70, 0.12).with(Pattern::Hazard(0.16)),
            );
            m.slab(
                V(-0.62, -0.30, 0.34),
                V(0.28, 0.60, 0.13),
                RUST.with(Pattern::Bricks(0.06)),
            );
            m.slab(V(-0.635, -0.20, 0.20), V(0.02, 0.40, 0.09), EMBER);
            stack(&mut m, -0.48, 0.18, 0.40, 0.26, 0.055);
            stack(&mut m, -0.48, -0.18, 0.40, 0.26, 0.055);
            let mut t = Model::new();
            t.taper(
                V(-0.32, -0.31, 0.35),
                V(0.60, 0.62, 0.23),
                [0.04, 0.12, 0.05, 0.05],
                IRON,
            );
            t.slab(V(-0.30, -0.32, 0.42), V(0.42, 0.64, 0.08), HOUSE);
            t.slab(V(-0.24, -0.20, 0.56), V(0.34, 0.40, 0.035), PLATE);
            t.rod(V(-0.08, 0.10, 0.56), V(-0.08, 0.10, 0.62), 0.08, DARK);
            let mut b = Model::new();
            for s in [-0.13, 0.13] {
                b.rod(V(0.18, s, 0.46), V(0.92, s, 0.47), 0.068, DARK);
                b.rod(V(0.84, s, 0.47), V(1.00, s, 0.47), 0.100, IRON);
                b.rod(V(0.34, s, 0.46), V(0.42, s, 0.46), 0.085, HOUSE);
            }
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: Some(b),
            };
        }
        "KIRATTLE" => {
            // A half-track: wheels in front, tracks behind.
            tracks(&mut m, -0.46, 0.48, 0.24, 0.13, 0.19);
            for s in [-0.24, 0.24] {
                m.rod(
                    V(0.34, s - 0.05, 0.11),
                    V(0.34, s + 0.05, 0.11),
                    0.115,
                    DARK,
                );
            }
            m.slab(V(-0.48, -0.22, 0.15), V(0.62, 0.44, 0.09), riveted);
            m.slab(V(-0.47, -0.21, 0.24), V(0.56, 0.42, 0.02), PLATE);
            m.slab(V(0.10, -0.19, 0.15), V(0.20, 0.38, 0.27), RUST);
            m.slab(V(0.08, -0.21, 0.41), V(0.24, 0.42, 0.03), HOUSE);
            m.slab(V(0.29, -0.15, 0.30), V(0.02, 0.30, 0.09), EMBER);
            m.taper(
                V(0.28, -0.14, 0.13),
                V(0.24, 0.28, 0.17),
                [0.0, 0.05, 0.02, 0.02],
                IRON,
            );
            m.slab(V(-0.42, 0.215, 0.18), V(0.30, 0.02, 0.07), EMBER);
            m.slab(V(-0.42, -0.235, 0.18), V(0.30, 0.02, 0.07), EMBER);
            // Four long guns fan out high over the cab from a lattice stand.
            let mut t = Model::new();
            t.rod(V(0.0, 0.0, 0.24), V(0.0, 0.0, 0.30), 0.17, DARK);
            for (x, y) in [(-0.12, -0.12), (-0.12, 0.12), (0.12, -0.12), (0.12, 0.12)] {
                t.rod(V(x, y, 0.28), V(x * 0.4, y * 0.7, 0.54), 0.022, IRON);
            }
            t.slab(V(-0.10, -0.27, 0.50), V(0.14, 0.54, 0.09), HOUSE);
            t.rod(V(-0.10, -0.24, 0.60), V(-0.10, 0.24, 0.60), 0.07, RUST);
            for s in [-1.0, 1.0] {
                for (y, k) in [(0.22, 0.30), (0.09, 0.12)] {
                    let foot = V(-0.02, y * s, 0.57);
                    let tip = V(0.32, k * s, 1.02);
                    t.rod(foot, tip, 0.032, DARK);
                    let d = (tip - foot).unit();
                    t.rod(tip - d.times(0.07), tip + d.times(0.03), 0.052, IRON);
                    t.ball(tip + d.times(0.03), V(0.035, 0.035, 0.035), EMBER);
                }
            }
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t.at(V(-0.20, 0.0, 0.0))),
                barrel: None,
            };
        }
        "KITHUMP" => {
            tracks(&mut m, -0.46, 0.92, 0.27, 0.15, 0.20);
            m.slab(V(-0.48, -0.26, 0.12), V(0.96, 0.52, 0.14), riveted);
            m.slab(V(-0.46, -0.24, 0.255), V(0.92, 0.48, 0.02), PLATE);
            // One huge bore pointing at the sky.
            m.rod(V(-0.18, 0.0, 0.26), V(0.26, 0.0, 0.78), 0.18, PLATE);
            for k in [0.12, 0.42, 0.68] {
                let p = |k: f32| V(-0.18, 0.0, 0.26) + V(0.44, 0.0, 0.52).times(k);
                m.rod(p(k), p(k + 0.09), 0.20, DARK);
            }
            m.rod(V(0.20, 0.0, 0.71), V(0.30, 0.0, 0.83), 0.21, HOUSE);
            m.rod(V(0.285, 0.0, 0.812), V(0.315, 0.0, 0.848), 0.14, DARK);
            for s in [-1.0, 1.0] {
                m.taper(
                    V(-0.20, s * 0.22 - 0.03, 0.24),
                    V(0.36, 0.06, 0.30),
                    [0.10, 0.10, 0.0, 0.0],
                    RUST,
                );
            }
            // A brick firebox feeds it from behind.
            m.slab(
                V(-0.50, -0.20, 0.25),
                V(0.24, 0.40, 0.20),
                RUST.with(Pattern::Bricks(0.055)),
            );
            m.slab(V(-0.515, -0.12, 0.29), V(0.02, 0.24, 0.10), EMBER);
            m.slab(V(-0.05, 0.265, 0.13), V(0.26, 0.03, 0.10), EMBER);
            m.slab(V(-0.05, -0.295, 0.13), V(0.26, 0.03, 0.10), EMBER);
            stack(&mut m, 0.40, 0.18, 0.36, 0.28, 0.05);
            m.wedge(V(-0.66, -0.30, 0.02), V(0.20, 0.60, 0.22), 0.09, 0.0, DARK);
            m.slab(V(0.30, 0.08, 0.26), V(0.16, 0.16, 0.12), IRON);
            m.slab(
                V(0.30, -0.24, 0.26),
                V(0.16, 0.14, 0.09),
                mat(0.90, 0.70, 0.12),
            );
        }
        "KICRATE" => {
            // Riveted floats along both sides carry it over water.
            for s in [-1.0, 1.0] {
                m.cone(
                    V(-0.50, 0.31 * s, 0.14),
                    V(0.36, 0.31 * s, 0.14),
                    0.085,
                    0.085,
                    IRON,
                );
                m.ball(V(0.38, 0.31 * s, 0.14), V(0.14, 0.085, 0.085), HOUSE);
                m.ball(V(-0.50, 0.31 * s, 0.14), V(0.07, 0.085, 0.085), DARK);
            }
            for x in [-0.42, -0.16, 0.38] {
                for s in [-0.24, 0.24] {
                    m.rod(V(x, s - 0.05, 0.11), V(x, s + 0.05, 0.11), 0.115, DARK);
                    m.rod(V(x, s - 0.06, 0.11), V(x, s + 0.06, 0.11), 0.05, IRON);
                }
            }
            m.slab(V(-0.58, -0.22, 0.13), V(1.12, 0.44, 0.07), DARK);
            // A canvas tilt over hoops, open at the tail, where the
            // lantern-lit benches show; men board over the let-down gate.
            m.slab(
                V(-0.60, -0.28, 0.20),
                V(0.76, 0.56, 0.16),
                RUST.with(Pattern::Ribs(0.10)),
            );
            let canvas = mat(0.72, 0.63, 0.45);
            m.slab(V(-0.58, -0.27, 0.36), V(0.70, 0.54, 0.16), canvas);
            m.rod(V(-0.58, 0.0, 0.50), V(0.12, 0.0, 0.50), 0.27, canvas);
            for x in [-0.59, -0.36, -0.13, 0.10] {
                m.rod(V(x, 0.0, 0.50), V(x + 0.035, 0.0, 0.50), 0.285, HOUSE);
                m.slab(V(x, -0.285, 0.34), V(0.035, 0.57, 0.17), HOUSE);
            }
            m.rod(V(-0.605, 0.0, 0.50), V(-0.59, 0.0, 0.50), 0.21, DARK);
            m.slab(V(-0.605, -0.21, 0.36), V(0.015, 0.42, 0.14), DARK);
            m.ball(V(-0.61, 0.0, 0.58), V(0.04, 0.05, 0.05), EMBER);
            m.wedge(V(-0.78, -0.22, 0.08), V(0.18, 0.44, 0.13), 0.12, 0.0, RUST);
            // The cab: a visor, a lamp bar and a striped bumper.
            m.slab(V(0.20, -0.21, 0.18), V(0.22, 0.42, 0.30), IRON);
            m.slab(V(0.18, -0.23, 0.46), V(0.28, 0.46, 0.04), DARK);
            m.slab(V(0.405, -0.17, 0.35), V(0.03, 0.34, 0.09), EMBER);
            m.taper(
                V(0.40, -0.17, 0.14),
                V(0.20, 0.34, 0.17),
                [0.0, 0.03, 0.02, 0.02],
                IRON,
            );
            m.slab(V(0.60, -0.22, 0.10), V(0.05, 0.44, 0.09), HAZARD);
            stack(&mut m, 0.19, 0.24, 0.20, 0.42, 0.035);
        }
        "KITUG" => {
            hull(
                &mut m,
                -0.56,
                0.72,
                0.26,
                0.20,
                RUST.with(Pattern::Hull(0.16)),
            );
            hull(&mut m, -0.57, 0.74, 0.275, 0.05, DARK);
            // A painted rail, tyres along the sides and a towing post.
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(-0.55, 0.25 * s, 0.215),
                        V(0.20, 0.27 * s, 0.22),
                        V(0.50, 0.17 * s, 0.25),
                        V(0.72, 0.0, 0.30),
                    ],
                    0.045,
                    0.045,
                    HOUSE,
                );
                for x in [-0.42, -0.18, 0.06] {
                    m.rod(V(x, 0.265 * s, 0.13), V(x, 0.30 * s, 0.13), 0.075, DARK);
                }
            }
            m.rod(V(-0.50, 0.0, 0.18), V(-0.50, 0.0, 0.34), 0.05, IRON);
            m.slab(V(-0.38, -0.16, 0.18), V(0.36, 0.32, 0.14), RUST);
            m.slab(V(-0.32, -0.13, 0.32), V(0.26, 0.26, 0.16), IRON);
            m.slab(V(-0.07, -0.11, 0.37), V(0.02, 0.22, 0.07), EMBER);
            m.slab(V(-0.35, -0.16, 0.47), V(0.32, 0.32, 0.03), DARK);
            stack(&mut m, -0.24, 0.0, 0.48, 0.32, 0.085);
            m.rod(V(-0.24, 0.0, 0.60), V(-0.24, 0.0, 0.68), 0.092, HOUSE);
            let mut t = Model::new();
            t.cone(V(0.0, 0.0, 0.18), V(0.0, 0.0, 0.34), 0.15, 0.12, HOUSE);
            t.rod(V(0.05, 0.0, 0.28), V(0.36, 0.0, 0.31), 0.05, DARK);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t.at(V(0.22, 0.0, 0.0))),
                barrel: None,
            };
        }
        "KIDREAD" => {
            // A long iron hull with a ram bow, turrets stepped fore and aft
            // of a brick citadel.
            hull(
                &mut m,
                -1.10,
                1.24,
                0.29,
                0.22,
                IRON.with(Pattern::Hull(0.2)),
            );
            hull(&mut m, -1.11, 1.25, 0.305, 0.05, RUST);
            m.cone(V(0.86, 0.0, 0.05), V(1.34, 0.0, 0.07), 0.10, 0.02, DARK);
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(-1.06, 0.26 * s, 0.24),
                        V(0.35, 0.29 * s, 0.24),
                        V(0.85, 0.18 * s, 0.27),
                        V(1.22, 0.0, 0.33),
                    ],
                    0.05,
                    0.045,
                    HOUSE,
                );
            }
            m.slab(
                V(-0.46, -0.23, 0.20),
                V(0.70, 0.46, 0.24),
                RUST.with(Pattern::Bricks(0.05)),
            );
            m.slab(V(-0.48, -0.24, 0.43), V(0.74, 0.48, 0.03), DARK);
            m.slab(V(0.02, -0.14, 0.40), V(0.18, 0.28, 0.20), IRON);
            m.slab(V(0.195, -0.12, 0.49), V(0.02, 0.24, 0.06), EMBER);
            m.slab(V(-0.01, -0.17, 0.59), V(0.24, 0.34, 0.03), HAZARD);
            m.rod(V(0.08, 0.0, 0.60), V(0.08, 0.0, 0.92), 0.02, DARK);
            for x in [-0.34, -0.14] {
                stack(&mut m, x, 0.0, 0.38, 0.38, 0.08);
                m.rod(V(x, 0.0, 0.52), V(x, 0.0, 0.60), 0.088, HOUSE);
            }
            for (x, d, z) in [(0.42, 1.0, 0.33), (0.76, 1.0, 0.24), (-0.74, -1.0, 0.24)] {
                m.rod(V(x, 0.0, 0.18), V(x, 0.0, z), 0.13, IRON);
                m.cone(V(x, 0.0, z), V(x, 0.0, z + 0.14), 0.165, 0.13, HOUSE);
                for s in [-0.07, 0.07] {
                    m.rod(V(x, s, z + 0.08), V(x + 0.38 * d, s, z + 0.13), 0.036, DARK);
                }
            }
        }
        "KIBOMB" => {
            // A fat bomber: two broad tan wings, a glass nose and two big
            // engines, bombs slung below.
            let cloth = mat(0.84, 0.68, 0.46).with(Pattern::Ribs(0.18));
            m.cone(V(-0.10, 0.0, 0.12), V(0.40, 0.0, 0.12), 0.14, 0.13, riveted);
            m.cone(
                V(-0.10, 0.0, 0.12),
                V(-0.58, 0.0, 0.17),
                0.14,
                0.05,
                riveted,
            );
            m.ball(V(0.42, 0.0, 0.13), V(0.13, 0.12, 0.12), EMBER);
            ring(&mut m, V(0.41, 0.0, 0.13), (Y, Z), 0.125, 0.025, DARK);
            m.slab(V(-0.10, -0.74, 0.17), V(0.34, 1.48, 0.045), cloth);
            for s in [-1.0, 1.0] {
                m.slab(
                    V(-0.11, if s > 0.0 { 0.50 } else { -0.75 }, 0.165),
                    V(0.36, 0.25, 0.06),
                    HOUSE,
                );
                m.rod(
                    V(0.10, 0.32 * s, 0.16),
                    V(0.34, 0.32 * s, 0.16),
                    0.085,
                    DARK,
                );
                m.rod(
                    V(0.34, 0.32 * s, 0.16),
                    V(0.37, 0.32 * s, 0.16),
                    0.05,
                    HOUSE,
                );
                m.rod(
                    V(0.36, 0.32 * s, 0.16),
                    V(0.372, 0.32 * s, 0.16),
                    0.15,
                    mat(0.60, 0.60, 0.58),
                );
                m.rod(V(-0.02, 0.13 * s, 0.0), V(0.20, 0.13 * s, 0.0), 0.05, DARK);
            }
            m.slab(V(-0.62, -0.28, 0.18), V(0.17, 0.56, 0.035), cloth);
            m.slab(V(-0.64, -0.022, 0.18), V(0.20, 0.044, 0.24), HOUSE);
        }
        "KIGYRO" => {
            m.taper(
                V(-0.24, -0.15, 0.02),
                V(0.50, 0.30, 0.24),
                [0.03, 0.12, 0.03, 0.03],
                RUST.with(Pattern::Bricks(0.08)),
            );
            m.slab(V(-0.25, -0.16, 0.02), V(0.40, 0.32, 0.08), IRON);
            m.slab(V(0.13, -0.12, 0.13), V(0.10, 0.24, 0.10), EMBER);
            m.slab(V(-0.25, -0.13, 0.25), V(0.36, 0.26, 0.03), HOUSE);
            m.slab(V(0.06, -0.14, 0.02), V(0.05, 0.28, 0.24), PLATE);
            // A striped boom, a boiler stack and stub wings with rockets.
            m.rod(V(-0.20, 0.0, 0.17), V(-0.68, 0.0, 0.24), 0.05, HAZARD);
            m.slab(V(-0.76, -0.022, 0.18), V(0.16, 0.044, 0.25), HOUSE);
            m.rod(V(-0.70, 0.02, 0.30), V(-0.70, 0.04, 0.30), 0.14, SCREW);
            stack(&mut m, -0.16, 0.0, 0.22, 0.16, 0.05);
            m.slab(V(-0.12, -0.38, 0.10), V(0.16, 0.76, 0.045), IRON);
            for s in [-0.34, 0.34] {
                m.rod(V(-0.16, s, 0.07), V(0.20, s, 0.07), 0.075, DARK);
                m.rod(V(0.20, s, 0.07), V(0.22, s, 0.07), 0.05, EMBER);
            }
            m.rod(V(0.02, 0.0, 0.26), V(0.02, 0.0, 0.42), 0.035, DARK);
            for i in 0..3 {
                let d = V(0.60, 0.0, 0.0).yaw(i as f32 * 2.0944 + 0.5);
                m.rod(V(0.02, 0.0, 0.42), V(0.02 + d.0, d.1, 0.42), 0.034, SCREW);
            }
        }
        "KITURR" | "KIFLAKT" => {
            let z = 0.36;
            if id == "KITURR" {
                m.cone(V(0.0, 0.0, z), V(0.0, 0.0, z + 0.22), 0.27, 0.20, IRON);
                m.rod(V(0.0, 0.0, z + 0.06), V(0.0, 0.0, z + 0.12), 0.27, HOUSE);
                m.rod(V(0.10, 0.0, z + 0.12), V(0.56, 0.0, z + 0.14), 0.07, DARK);
                m.rod(
                    V(0.50, 0.0, z + 0.138),
                    V(0.60, 0.0, z + 0.142),
                    0.095,
                    IRON,
                );
                stack(&mut m, -0.16, 0.0, z + 0.14, 0.18, 0.045);
            } else {
                m.rod(V(0.0, 0.0, z), V(0.0, 0.0, z + 0.10), 0.20, DARK);
                m.slab(V(-0.05, -0.28, z + 0.05), V(0.06, 0.56, 0.24), HOUSE);
                for s in [-0.20, -0.08, 0.08, 0.20] {
                    m.rod(V(0.0, s, z + 0.14), V(0.34, s, z + 0.46), 0.035, DARK);
                    m.rod(V(0.31, s, z + 0.43), V(0.36, s, z + 0.48), 0.05, IRON);
                }
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

/// Pairs of walking legs at the given places along the body, as four
/// sections that swing in turn.
fn legs(at: &[f32], hip: f32, foot: f32, h: f32, r: f32, tone: Mat) -> Vec<Section> {
    let mut out = Vec::new();
    for s in [-1.0f32, 1.0] {
        for phase in 0..2 {
            let mut m = Model::new();
            for (i, &x) in at.iter().enumerate() {
                if i % 2 != phase {
                    continue;
                }
                let lean = (x - at[at.len() / 2]) * 0.45;
                limb(
                    &mut m,
                    &[
                        V(x, hip * s, h * 0.72),
                        V(x + lean * 0.6, (hip + foot) * 0.52 * s, h * 1.18),
                        V(x + lean, foot * s, 0.02),
                    ],
                    r,
                    r * 0.42,
                    tone,
                );
            }
            let step = if s > 0.0 { phase } else { 1 - phase };
            out.push(Section {
                model: m,
                pivot: V(at[at.len() / 2], hip * s, 0.0),
                swing: 0.16 * s,
                lift: 0.05,
                phase: step as f32 * 0.5,
            });
        }
    }
    out
}

fn choir(id: &str) -> Craft {
    /// Living skin in the owner's colour.
    const HOUSE: Mat = PAINT.with(Pattern::Flesh(0.15));
    let mut m = Model::new();
    let shell = HIDE.with(Pattern::Flesh(0.17));
    let walk = |m: Model, legs: Vec<Section>, turret: Option<Model>| {
        let mut body = legs;
        body.push(Section::fixed(m));
        Craft {
            body,
            turret,
            barrel: None,
        }
    };
    match id {
        "VCMOTHER" => {
            // A walking seed: one tall closed bud, eggs around its foot.
            m.ball(V(-0.05, 0.0, 0.32), V(0.58, 0.44, 0.28), shell);
            m.ball(V(-0.08, 0.0, 0.70), V(0.22, 0.22, 0.34), LEAF);
            for i in 0..6 {
                let d = V(1.0, 0.0, 0.0).yaw(i as f32 * 1.0472);
                let c = V(-0.08, 0.0, 0.0);
                limb(
                    &mut m,
                    &[
                        c + d.times(0.20) + V(0.0, 0.0, 0.52),
                        c + d.times(0.30) + V(0.0, 0.0, 0.70),
                        c + d.times(0.19) + V(0.0, 0.0, 0.96),
                        c + d.times(0.03) + V(0.0, 0.0, 1.14),
                    ],
                    0.135,
                    0.035,
                    HOUSE,
                );
            }
            m.ball(V(-0.08, 0.0, 1.16), V(0.055, 0.055, 0.07), SAP);
            for i in 0..8 {
                let d = V(0.40, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.4);
                m.ball(V(-0.08 + d.0, 0.92 * d.1, 0.50), V(0.10, 0.10, 0.12), BONE);
            }
            crest(&mut m, V(0.34, 0.0, 0.50), V(0.52, 0.0, 0.38), 0.18, 2);
            for s in [-1.0, 1.0] {
                m.ball(V(-0.30, 0.34 * s, 0.30), V(0.12, 0.08, 0.10), SAP);
                m.ball(V(0.08, 0.38 * s, 0.30), V(0.10, 0.06, 0.09), SAP);
                limb(
                    &mut m,
                    &[
                        V(0.50, 0.12 * s, 0.26),
                        V(0.70, 0.20 * s, 0.22),
                        V(0.80, 0.06 * s, 0.14),
                    ],
                    0.05,
                    0.015,
                    BONE,
                );
            }
            m.ball(V(0.52, 0.0, 0.26), V(0.17, 0.20, 0.14), LEAF);
            return walk(
                m,
                legs(&[-0.42, -0.14, 0.14, 0.40], 0.30, 0.60, 0.30, 0.065, BONE),
                None,
            );
        }
        "VCGRAZE" => {
            // A slug with swollen ore sacs and mandibles.
            m.ball(V(-0.05, 0.0, 0.14), V(0.52, 0.26, 0.15), shell);
            for (x, r) in [(-0.34, 0.15), (-0.08, 0.20), (0.18, 0.15)] {
                m.ball(V(x, 0.0, 0.30), V(r, r * 1.1, r), ORE);
            }
            m.ball(V(-0.21, 0.0, 0.26), V(0.05, 0.24, 0.17), HOUSE);
            m.ball(V(0.06, 0.0, 0.26), V(0.05, 0.24, 0.17), HOUSE);
            m.ball(V(-0.46, 0.0, 0.22), V(0.08, 0.18, 0.12), HOUSE);
            m.ball(V(0.42, 0.0, 0.20), V(0.15, 0.17, 0.13), shell);
            for s in [-1.0, 1.0] {
                for x in [-0.24, 0.06] {
                    m.ball(V(x, 0.22 * s, 0.27), V(0.14, 0.10, 0.12), ORE);
                }
            }
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(0.45, 0.14 * s, 0.14),
                        V(0.64, 0.24 * s, 0.09),
                        V(0.74, 0.05 * s, 0.05),
                    ],
                    0.05,
                    0.02,
                    BONE,
                );
                limb(
                    &mut m,
                    &[V(0.46, 0.07 * s, 0.30), V(0.52, 0.12 * s, 0.46)],
                    0.025,
                    0.02,
                    LEAF,
                );
                m.ball(V(0.52, 0.12 * s, 0.47), V(0.04, 0.04, 0.04), SAP);
            }
        }
        "VCBEETLE" => {
            // A flat runner: a slim striped body on long stilts, feelers
            // laid back.
            m.ball(V(-0.10, 0.0, 0.26), V(0.34, 0.17, 0.12), HOUSE);
            for x in [-0.26, -0.12, 0.02] {
                m.ball(V(x, 0.0, 0.27), V(0.030, 0.18, 0.13), HIDE);
            }
            m.ball(V(0.20, 0.0, 0.26), V(0.10, 0.09, 0.07), shell);
            crest(&mut m, V(0.10, 0.0, 0.33), V(-0.34, 0.0, 0.31), 0.20, 4);
            for s in [-1.0, 1.0] {
                m.ball(V(0.26, 0.055 * s, 0.29), V(0.035, 0.035, 0.035), SAP);
                limb(
                    &mut m,
                    &[
                        V(0.26, 0.03 * s, 0.31),
                        V(0.34, 0.12 * s, 0.48),
                        V(0.12, 0.22 * s, 0.56),
                    ],
                    0.022,
                    0.014,
                    BONE,
                );
            }
            // A thin sting carried forward.
            limb(
                &mut m,
                &[V(0.26, 0.0, 0.26), V(0.38, 0.0, 0.24), V(0.50, 0.0, 0.28)],
                0.035,
                0.012,
                BONE,
            );
            m.ball(V(0.50, 0.0, 0.28), V(0.028, 0.028, 0.028), SAP);
            return walk(
                m,
                legs(&[-0.24, -0.04, 0.16], 0.12, 0.44, 0.34, 0.040, BONE),
                None,
            );
        }
        "VCBEHEM" => {
            // A crab: broad shell, great claws, a spitting stalk.
            m.ball(V(-0.05, 0.0, 0.32), V(0.46, 0.54, 0.24), shell);
            // A rim of green plates runs around it.
            for i in 0..5 {
                let d = V(1.0, 0.0, 0.0).yaw(3.1416 + 0.62 * (i as f32 - 2.0));
                m.ball(
                    V(-0.05 + 0.34 * d.0, 0.42 * d.1, 0.38),
                    V(0.15, 0.15, 0.13),
                    LEAF,
                );
            }
            m.ball(V(-0.05, 0.0, 0.30), V(0.46, 0.52, 0.07), HOUSE);
            for (x, y) in [(-0.24, 0.30), (-0.24, -0.30)] {
                m.cone(
                    V(x, y, 0.42),
                    V(x - 0.10, y * 1.25, 0.72),
                    0.065,
                    0.01,
                    BONE,
                );
            }
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(0.25, 0.32 * s, 0.30),
                        V(0.48, 0.48 * s, 0.34),
                        V(0.62, 0.36 * s, 0.26),
                    ],
                    0.09,
                    0.09,
                    HIDE,
                );
                m.ball(V(0.74, 0.30 * s, 0.24), V(0.19, 0.10, 0.12), HOUSE);
                limb(
                    &mut m,
                    &[V(0.84, 0.36 * s, 0.24), V(1.0, 0.28 * s, 0.22)],
                    0.05,
                    0.015,
                    BONE,
                );
                limb(
                    &mut m,
                    &[V(0.82, 0.22 * s, 0.24), V(0.98, 0.20 * s, 0.22)],
                    0.05,
                    0.015,
                    BONE,
                );
            }
            // A living cannon: a violet bulb with one great horn for a barrel,
            // banded in the owner's colour, sap at its mouth.
            let mut t = Model::new();
            t.ball(V(-0.06, 0.0, 0.62), V(0.24, 0.21, 0.17), HIDE);
            t.ball(V(-0.20, 0.0, 0.68), V(0.12, 0.13, 0.12), HOUSE);
            t.cone(V(0.05, 0.0, 0.63), V(0.70, 0.0, 0.68), 0.085, 0.125, BONE);
            for x in [0.18, 0.40, 0.60] {
                let r = 0.100 + 0.06 * x;
                t.rod(
                    V(x, 0.0, 0.64 + 0.05 * x),
                    V(x + 0.06, 0.0, 0.644 + 0.05 * x),
                    r,
                    HOUSE,
                );
            }
            t.ball(V(0.71, 0.0, 0.68), V(0.04, 0.10, 0.10), SAP);
            return walk(
                m,
                legs(&[-0.34, -0.10, 0.14], 0.38, 0.66, 0.30, 0.075, BONE),
                Some(t),
            );
        }
        "VCTHORN" => {
            m.ball(V(-0.05, 0.0, 0.22), V(0.36, 0.25, 0.16), CHITIN);
            m.ball(V(0.32, 0.0, 0.20), V(0.12, 0.12, 0.10), CHITIN);
            m.ball(V(0.41, 0.0, 0.20), V(0.05, 0.06, 0.05), SAP);
            m.ball(V(-0.05, 0.0, 0.18), V(0.38, 0.27, 0.05), HOUSE);

            // A fan of quills for the sky.
            let mut t = Model::new();
            t.ball(V(0.0, 0.0, 0.36), V(0.17, 0.17, 0.08), HOUSE);
            for i in 0..3 {
                for j in 0..3 {
                    let (u, v) = (i as f32 - 1.0, j as f32 - 1.0);
                    let foot = V(0.09 * u, 0.09 * v, 0.36);
                    let tip = foot + V(0.16 + 0.05 * u, 0.13 * v, 0.44 - 0.05 * u);
                    t.cone(foot, tip, 0.036, 0.022, BONE);
                    t.ball(tip, V(0.035, 0.035, 0.045), SAP);
                }
            }
            return walk(
                m,
                legs(&[-0.28, -0.05, 0.18], 0.18, 0.38, 0.20, 0.045, HIDE),
                Some(t.at(V(-0.08, 0.0, 0.0))),
            );
        }
        "VCSNAIL" => {
            // A walking mortar: a tall green shell carried high, a spiral on
            // each side, a low blunt head with eyes on stalks, and the
            // mortar's mouth standing up out of the shell's top.
            m.ball(V(0.04, 0.0, 0.10), V(0.62, 0.24, 0.11), shell);
            m.ball(V(-0.12, 0.0, 0.46), V(0.43, 0.42, 0.41), LEAF);
            for s in [-1.0, 1.0] {
                for (r, k, y) in [(0.30, 0.055, 0.29), (0.17, 0.055, 0.38), (0.05, 0.06, 0.41)] {
                    ring(&mut m, V(-0.12, y * s, 0.48), (X, Z), r, k, BONE);
                }
            }
            // The coil as it shows from ahead: ribs over the shell's brow.
            for (x, r) in [(0.08, 0.37), (0.20, 0.29)] {
                ring(&mut m, V(x, 0.0, 0.46), (Y, Z), r, 0.035, CHITIN);
            }
            ring(&mut m, V(-0.12, 0.0, 0.48), (Y, Z), 0.40, 0.055, HOUSE);
            m.cone(V(-0.20, 0.0, 0.74), V(0.30, 0.0, 1.14), 0.17, 0.15, HOUSE);
            for k in [0.30, 0.66, 1.0] {
                let p = V(-0.20 + 0.50 * k, 0.0, 0.74 + 0.40 * k);
                m.rod(p + V(-0.045, 0.0, -0.036), p, 0.195, BONE);
            }
            m.rod(V(0.29, 0.0, 1.132), V(0.315, 0.0, 1.152), 0.135, SAP);
            m.ball(V(0.56, 0.0, 0.20), V(0.18, 0.17, 0.15), shell);
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[V(0.60, 0.08 * s, 0.30), V(0.70, 0.20 * s, 0.48)],
                    0.035,
                    0.025,
                    HIDE,
                );
                m.ball(V(0.70, 0.20 * s, 0.50), V(0.05, 0.05, 0.05), SAP);
            }
        }
        "VCLOUSE" => {
            // Overlapping plates over a long low body.
            for i in 0..6 {
                let x = -0.52 + i as f32 * 0.20;
                let k = 1.0 - 0.16 * (i as f32 - 2.3).abs() / 2.3;
                m.ball(
                    V(x, 0.0, 0.16),
                    V(0.15, 0.34 * k, 0.25 * k),
                    if i % 2 == 0 {
                        BONE.with(Pattern::Flesh(0.13))
                    } else {
                        HOUSE
                    },
                );
            }
            // The brood's way out gapes behind.
            m.ball(
                V(-0.60, 0.0, 0.16),
                V(0.07, 0.17, 0.14),
                mat(0.10, 0.05, 0.13),
            );
            ring(&mut m, V(-0.64, 0.0, 0.16), (Y, Z), 0.16, 0.03, BONE);
            m.ball(V(0.60, 0.0, 0.16), V(0.11, 0.18, 0.12), LEAF);
            // Brood pouches along each side: bone lips round a dark hollow,
            // pale passengers within.
            for s in [-1.0, 1.0] {
                for x in [-0.30, -0.02, 0.26] {
                    let y = 0.31 * s;
                    m.ball(V(x, y, 0.19), V(0.105, 0.05, 0.115), mat(0.10, 0.05, 0.13));
                    ring(&mut m, V(x, y * 1.05, 0.19), (X, Z), 0.115, 0.028, BONE);
                    m.ball(V(x, y * 1.12, 0.17), V(0.05, 0.03, 0.065), SAP);
                }
            }
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(0.66, 0.08 * s, 0.20),
                        V(0.84, 0.18 * s, 0.34),
                        V(0.96, 0.28 * s, 0.28),
                    ],
                    0.022,
                    0.012,
                    BONE,
                );
            }
            for s in [-1.0, 1.0] {
                m.ball(V(0.68, 0.08 * s, 0.22), V(0.04, 0.04, 0.04), SAP);
            }
            return walk(
                m,
                legs(
                    &[-0.50, -0.30, -0.10, 0.10, 0.30, 0.48],
                    0.26,
                    0.43,
                    0.14,
                    0.032,
                    BONE,
                ),
                None,
            );
        }
        "VCEEL" => {
            // Coils that swing from side to side behind a hooded head.
            for (x, y, r, z) in [
                (-0.72, -0.10, 0.13, 0.0),
                (-0.42, 0.13, 0.17, 0.01),
                (-0.08, -0.12, 0.20, 0.02),
            ] {
                let w = if y > 0.0 { 0.12 } else { -0.12 };
                limb(
                    &mut m,
                    &[
                        V(x - r, y - w, -0.02),
                        V(x - r * 0.6, y, r * 0.8 + z),
                        V(x, y + w * 0.4, r * 1.15 + z),
                        V(x + r * 0.6, y, r * 0.8 + z),
                        V(x + r, y - w, -0.02),
                    ],
                    0.10,
                    0.10,
                    shell,
                );
                for k in [-0.55, 0.55] {
                    let c = V(x + r * k, y + w * 0.05, r * 0.88 + z);
                    ring(&mut m, c, (Y, Z), 0.105, 0.022, BONE);
                }
                m.ball(V(x, y - w * 0.45, r * 0.95 + z), V(0.06, 0.05, 0.05), SAP);
                m.cone(
                    V(x, y + w * 0.4, r * 1.2 + z),
                    V(x - 0.08, y + w * 0.6, r * 1.2 + 0.22 + z),
                    0.08,
                    0.01,
                    HOUSE,
                );
            }
            limb(
                &mut m,
                &[
                    V(0.20, 0.04, -0.02),
                    V(0.26, 0.0, 0.24),
                    V(0.36, 0.0, 0.40),
                    V(0.50, 0.0, 0.40),
                ],
                0.12,
                0.10,
                shell,
            );
            // A wide hood with bone ribs, bright eyes and a charged horn.
            for s in [-1.0, 1.0] {
                for (dy, dz) in [(0.34, 0.50), (0.38, 0.36), (0.30, 0.22)] {
                    limb(
                        &mut m,
                        &[V(0.40, 0.05 * s, 0.38), V(0.34, dy * s, dz)],
                        0.075,
                        0.045,
                        HOUSE,
                    );
                    limb(
                        &mut m,
                        &[
                            V(0.45, 0.05 * s, 0.40),
                            V(0.37, dy * s, dz + 0.01),
                            V(0.32, (dy + 0.07) * s, dz + 0.02),
                        ],
                        0.03,
                        0.015,
                        BONE,
                    );
                }
                m.ball(V(0.64, 0.09 * s, 0.46), V(0.05, 0.04, 0.05), SAP);
            }
            m.ball(V(0.58, 0.0, 0.40), V(0.19, 0.13, 0.11), shell);
            m.cone(V(0.64, 0.0, 0.37), V(0.84, 0.0, 0.33), 0.08, 0.02, BONE);
            m.cone(V(0.54, 0.0, 0.48), V(0.60, 0.0, 0.70), 0.04, 0.015, BONE);
            m.ball(V(0.60, 0.0, 0.72), V(0.055, 0.055, 0.055), SAP);
        }
        "VCKRAKEN" => {
            // A great squid at the surface: a long pointed mantle with fins
            // behind, two huge eyes, arms fanned flat on the water ahead and
            // foam around it all.
            const FOAM: Mat = mat(0.80, 0.90, 0.94).with(Pattern::Mottle(0.05));
            for i in 0..7 {
                let i = i as f32;
                let k = 1.0 - 0.11 * i;
                m.ball(
                    V(-0.02 - 0.13 * i, 0.0, 0.18),
                    V(0.20, 0.32 * k, 0.29 * k),
                    if i as i32 % 3 == 1 { HOUSE } else { shell },
                );
            }
            // The tail's fins spread wide and flat.
            for s in [-1.0, 1.0] {
                for i in 0..6 {
                    let i = i as f32;
                    m.ball(
                        V(-0.52 - 0.07 * i, (0.14 + 0.055 * (5.0 - i)) * s, 0.16),
                        V(0.12, 0.13, 0.045),
                        HOUSE,
                    );
                }
                m.ball(V(0.12, 0.24 * s, 0.26), V(0.13, 0.10, 0.12), BONE);
                m.ball(V(0.17, 0.29 * s, 0.27), V(0.08, 0.07, 0.085), SAP);
                // Three arms a side, tapering, suckers along their edge.
                for (k, (y, far, curl)) in
                    [(0.10, 0.98, 0.10), (0.42, 0.86, 0.24), (0.74, 0.52, 0.30)]
                        .into_iter()
                        .enumerate()
                {
                    let path = [
                        V(0.14, 0.10 * s, 0.12),
                        V(far * 0.45, (y * 0.62 + 0.06) * s, 0.05),
                        V(far * 0.80, (y + 0.05) * s, 0.06),
                        V(far, y * s, 0.14 + 0.05 * k as f32),
                        V(far - 0.04, (y - curl) * s, 0.24 + 0.06 * k as f32),
                    ];
                    limb(&mut m, &path, 0.105, 0.022, HIDE);
                    for (a, b) in [(1, 2), (2, 3)] {
                        for t in [0.2, 0.7] {
                            let p = path[a] + (path[b] - path[a]).times(t);
                            m.ball(p + V(0.0, 0.05 * s, 0.05), V(0.032, 0.032, 0.032), BONE);
                        }
                    }
                }
            }
            crest(&mut m, V(-0.10, 0.0, 0.44), V(-0.66, 0.0, 0.32), 0.16, 4);
            for i in 0..26 {
                let a = i as f32 * 0.2417;
                let wide = 1.0 + 0.10 * (i as f32 * 2.4).sin();
                m.ball(
                    V(-0.30 + 0.60 * a.cos() * wide, 0.42 * a.sin() * wide, 0.01),
                    V(0.075, 0.055, 0.02),
                    FOAM,
                );
            }
        }
        "VCMOTH" => {
            // The bomber: one broad pair of wings swept back to points, bone
            // along the leading edge, and a load of sap sacs slung below.
            for (i, x) in [0.20, 0.04, -0.12, -0.28, -0.42].into_iter().enumerate() {
                let i = i as f32;
                m.ball(
                    V(x, 0.0, 0.17),
                    V(0.13, 0.15 - 0.02 * i, 0.14 - 0.018 * i),
                    shell,
                );
            }
            crest(&mut m, V(0.20, 0.0, 0.28), V(-0.42, 0.0, 0.22), 0.20, 5);
            m.ball(V(0.36, 0.0, 0.17), V(0.12, 0.11, 0.10), HIDE);
            for s in [-1.0, 1.0] {
                m.ball(V(0.43, 0.07 * s, 0.20), V(0.045, 0.045, 0.045), SAP);
                for i in 0..9 {
                    let t = i as f32 / 8.0;
                    let y = 0.12 + 0.56 * t;
                    let front = 0.24 - 0.62 * t * t - 0.10 * t;
                    let back = -0.34 - 0.24 * t + 0.10 * (t * 12.0).sin();
                    let (c, l) = ((front + back) / 2.0, (front - back).max(0.10) / 2.0);
                    m.ball(
                        V(c, y * s, 0.19 - 0.04 * t),
                        V(l, 0.06, 0.030),
                        if i % 4 == 3 { HIDE } else { HOUSE },
                    );
                }
                limb(
                    &mut m,
                    &[
                        V(0.24, 0.10 * s, 0.21),
                        V(0.12, 0.38 * s, 0.20),
                        V(-0.16, 0.58 * s, 0.18),
                        V(-0.60, 0.72 * s, 0.13),
                    ],
                    0.040,
                    0.014,
                    BONE,
                );
                // The load.
                for x in [0.06, -0.16] {
                    m.ball(V(x, 0.20 * s, 0.07), V(0.10, 0.075, 0.075), SAP);
                }
                limb(
                    &mut m,
                    &[V(0.44, 0.04 * s, 0.23), V(0.58, 0.16 * s, 0.32)],
                    0.028,
                    0.014,
                    BONE,
                );
            }
        }
        "VCWASP" => {
            m.ball(V(0.0, 0.0, 0.18), V(0.17, 0.12, 0.13), HIDE);
            m.ball(V(0.24, 0.0, 0.17), V(0.11, 0.11, 0.10), HIDE);
            for s in [-1.0, 1.0] {
                m.ball(V(0.29, 0.07 * s, 0.20), V(0.045, 0.045, 0.055), SAP);
                limb(
                    &mut m,
                    &[
                        V(0.02, 0.06 * s, 0.26),
                        V(-0.06, 0.34 * s, 0.40),
                        V(-0.26, 0.60 * s, 0.38),
                    ],
                    0.045,
                    0.07,
                    BONE,
                );
                limb(
                    &mut m,
                    &[
                        V(-0.02, 0.06 * s, 0.25),
                        V(-0.22, 0.24 * s, 0.33),
                        V(-0.42, 0.34 * s, 0.30),
                    ],
                    0.04,
                    0.05,
                    BONE,
                );
                limb(
                    &mut m,
                    &[
                        V(0.08, 0.08 * s, 0.10),
                        V(0.14, 0.20 * s, -0.02),
                        V(0.04, 0.24 * s, -0.12),
                    ],
                    0.025,
                    0.012,
                    HIDE,
                );
            }
            for i in 0..5 {
                let x = -0.20 - i as f32 * 0.09;
                m.ball(
                    V(x, 0.0, 0.15 - 0.035 * i as f32),
                    V(0.075, 0.115 - 0.012 * i as f32, 0.115 - 0.012 * i as f32),
                    if i % 2 == 0 { HOUSE } else { HIDE },
                );
            }
            // Two quill guns slung under the chest, far ahead of the head.
            for s in [-1.0, 1.0] {
                m.ball(V(0.0, 0.13 * s, 0.04), V(0.13, 0.07, 0.07), HIDE);
                m.cone(
                    V(0.02, 0.13 * s, 0.03),
                    V(0.50, 0.13 * s, 0.00),
                    0.055,
                    0.035,
                    BONE,
                );
                m.ball(V(0.51, 0.13 * s, 0.0), V(0.05, 0.045, 0.045), SAP);
            }
            crest(&mut m, V(0.12, 0.0, 0.29), V(-0.30, 0.0, 0.24), 0.16, 4);
            m.cone(V(-0.60, 0.0, 0.0), V(-0.74, 0.0, -0.10), 0.04, 0.008, BONE);
        }
        "VCTURR" | "VCFLAKT" => {
            let z = 0.42;
            if id == "VCTURR" {
                // A snapping bud.
                m.ball(V(0.02, 0.0, z + 0.08), V(0.22, 0.19, 0.17), shell);
                for (y, dz) in [(0.0, 0.13), (0.12, -0.05), (-0.12, -0.05)] {
                    limb(
                        &mut m,
                        &[
                            V(0.08, y, z + 0.08 + dz * 0.8),
                            V(0.30, y * 1.3, z + 0.09 + dz * 1.4),
                            V(0.46, y * 0.4, z + 0.08 + dz * 0.4),
                        ],
                        0.08,
                        0.02,
                        HOUSE,
                    );
                }
                m.ball(V(0.26, 0.0, z + 0.08), V(0.10, 0.08, 0.08), SAP);
            } else {
                m.ball(V(0.0, 0.0, z + 0.06), V(0.17, 0.17, 0.12), LEAF);
                for i in 0..7 {
                    let d = V(0.13, 0.0, 0.0).yaw(i as f32 * 1.0472);
                    let d = if i == 6 { V(0.0, 0.0, 0.0) } else { d };
                    let foot = V(d.0 * 0.5, d.1 * 0.5, z + 0.12);
                    let tip = foot + V(0.16 + d.0, d.1 * 1.3, 0.34);
                    m.cone(foot, tip, 0.045, 0.02, BONE);
                    m.ball(tip, V(0.035, 0.035, 0.045), SAP);
                }
                m.ball(V(0.0, 0.0, z + 0.12), V(0.15, 0.15, 0.05), HOUSE);
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

/// The unaligned traffic of the maps.
fn stray(id: &str) -> Craft {
    let mut m = Model::new();
    let l = if id == "CVCAR" { 0.30 } else { 0.48 };
    for x in [-l * 0.62, l * 0.62] {
        for s in [-0.15, 0.15] {
            m.rod(V(x, s - 0.03, 0.07), V(x, s + 0.03, 0.07), 0.07, DARK);
        }
    }
    match id {
        "CVCAR" => {
            m.slab(
                V(-0.32, -0.16, 0.06),
                V(0.64, 0.32, 0.12),
                mat(0.75, 0.62, 0.20),
            );
            m.taper(
                V(-0.20, -0.14, 0.18),
                V(0.36, 0.28, 0.11),
                [0.06, 0.08, 0.03, 0.03],
                mat(0.25, 0.32, 0.36),
            );
            m.slab(
                V(-0.12, -0.10, 0.285),
                V(0.20, 0.20, 0.02),
                mat(0.75, 0.62, 0.20),
            );
        }
        "CVLORRY" => {
            // A flat bed with a tilt of canvas, a blue cab with a pane, a
            // grille and lamps, six dark wheels.
            m.slab(V(-0.52, -0.17, 0.09), V(1.00, 0.34, 0.05), DARK);
            let canvas = mat(0.62, 0.62, 0.54).with(Pattern::Ribs(0.14));
            m.slab(
                V(-0.52, -0.19, 0.14),
                V(0.70, 0.38, 0.05),
                mat(0.50, 0.36, 0.24),
            );
            m.slab(V(-0.50, -0.17, 0.19), V(0.66, 0.34, 0.10), canvas);
            m.rod(V(-0.50, 0.0, 0.28), V(0.16, 0.0, 0.28), 0.17, canvas);
            let cab = mat(0.26, 0.42, 0.60);
            m.slab(V(0.22, -0.17, 0.12), V(0.28, 0.34, 0.12), cab);
            m.slab(V(0.22, -0.155, 0.24), V(0.18, 0.31, 0.14), cab);
            m.slab(
                V(0.30, -0.16, 0.27),
                V(0.105, 0.32, 0.08),
                mat(0.14, 0.20, 0.26),
            );
            m.slab(
                V(0.49, -0.09, 0.14),
                V(0.025, 0.18, 0.07),
                mat(0.70, 0.70, 0.68),
            );
            for s in [-1.0, 1.0] {
                m.ball(
                    V(0.50, 0.13 * s, 0.17),
                    V(0.03, 0.03, 0.03),
                    glow(1.0, 0.97, 0.55),
                );
                for x in [-0.38, -0.20, 0.34] {
                    m.rod(V(x, 0.12 * s, 0.09), V(x, 0.20 * s, 0.09), 0.085, DARK);
                    m.rod(V(x, 0.20 * s, 0.09), V(x, 0.21 * s, 0.09), 0.04, SCREW);
                }
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}
