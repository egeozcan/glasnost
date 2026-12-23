//! The vehicles, ships and aircraft of the three sides.
//!
//! - The Compact's craft float on a glowing ring: pale curved shells,
//!   glass, hoops.
//! - The Combine's roll on tracks: slabs of iron, stacks and big bores.
//! - The Choir's walk or swim: shells, spines and sap.

use crate::buildings::{limb, ring};
use crate::solid::{HOUSE, Mat, Model, Pattern, V, glow, mat};
use crate::voxels::{Craft, Section};

const X: V = V(1.0, 0.0, 0.0);
const Y: V = V(0.0, 1.0, 0.0);
const Z: V = V(0.0, 0.0, 1.0);

const WHITE: Mat = mat(0.72, 0.75, 0.77);
const SHELL: Mat = mat(0.54, 0.61, 0.68);
const GLASS: Mat = mat(0.12, 0.34, 0.52);
const CYAN: Mat = glow(0.35, 1.0, 0.95);

const IRON: Mat = mat(0.34, 0.33, 0.33);
const DARK: Mat = mat(0.15, 0.14, 0.14);
const RUST: Mat = mat(0.58, 0.35, 0.20);
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const TREAD: Mat = mat(0.20, 0.19, 0.18).with(Pattern::Ribs(0.10));

const HIDE: Mat = mat(0.48, 0.27, 0.58);
const BONE: Mat = mat(0.84, 0.77, 0.58);
const LEAF: Mat = mat(0.24, 0.50, 0.24);
const SAP: Mat = glow(0.45, 1.0, 0.30);

const ORE: Mat = mat(0.95, 0.68, 0.16);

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
        "MESKIFF" | "KIRIVET" | "VCBEETLE" => 1.30,
        "MEVIGIL" | "KIRATTLE" | "VCTHORN" | "MEKITE" | "KIGYRO" | "VCWASP" => 1.25,
        "MELENS" | "KITHUMP" | "VCSNAIL" | "MEGLEAN" | "KIHAUL" | "VCGRAZE" => 1.15,
        "MESWIFT" | "VCMOTH" | "MEKEEL" | "KITUG" => 1.15,
        "MEHALO" => 1.12,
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
                GLASS.with(Pattern::Panels(0.14)),
            );
            ring(&mut m, V(-0.12, 0.0, 0.32), (X, Y), 0.40, 0.045, WHITE);
            ring(&mut m, V(-0.12, 0.0, 0.32), (Y, Z), 0.38, 0.035, WHITE);
            m.ball(V(0.50, 0.0, 0.28), V(0.14, 0.17, 0.10), GLASS);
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
            lift(&mut m, -0.05, 0.30, 0.20);
            // An arrowhead with raised tips.
            m.taper(
                V(-0.36, -0.26, 0.15),
                V(0.42, 0.52, 0.12),
                [0.04, 0.0, 0.08, 0.08],
                WHITE,
            );
            m.cone(V(0.02, 0.0, 0.20), V(0.50, 0.0, 0.17), 0.20, 0.03, WHITE);
            for s in [-1.0, 1.0] {
                m.cone(
                    V(-0.05, 0.22 * s, 0.20),
                    V(-0.46, 0.34 * s, 0.32),
                    0.08,
                    0.02,
                    HOUSE,
                );
            }
            m.slab(V(-0.42, -0.10, 0.18), V(0.06, 0.20, 0.06), CYAN);
            let mut t = Model::new();
            t.ball(V(0.0, 0.0, 0.30), V(0.15, 0.13, 0.09), GLASS);
            t.rod(V(0.0, 0.0, 0.265), V(0.0, 0.0, 0.295), 0.165, HOUSE);
            let mut b = Model::new();
            b.rod(V(0.10, 0.0, 0.31), V(0.42, 0.0, 0.31), 0.028, WHITE);
            b.ball(V(0.43, 0.0, 0.31), V(0.035, 0.035, 0.035), CYAN);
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
            lift(&mut m, 0.0, 0.34, 0.22);
            m.taper(
                V(-0.40, -0.22, 0.14),
                V(0.80, 0.44, 0.12),
                [0.05, 0.14, 0.05, 0.05],
                WHITE,
            );
            m.slab(V(-0.38, -0.235, 0.17), V(0.66, 0.47, 0.035), HOUSE);
            m.ball(V(0.26, 0.0, 0.26), V(0.12, 0.13, 0.09), GLASS);
            // Four tubes held aloft in a fan.
            let mut t = Model::new();
            t.rod(V(-0.08, 0.0, 0.22), V(-0.08, 0.0, 0.42), 0.06, SHELL);
            t.rod(V(-0.08, -0.26, 0.42), V(-0.08, 0.26, 0.42), 0.04, HOUSE);
            for s in [-0.27, -0.13, 0.13, 0.27] {
                t.rod(V(-0.24, s, 0.34), V(0.14, s, 0.62), 0.062, WHITE);
                t.rod(V(0.13, s, 0.613), V(0.155, s, 0.632), 0.048, CYAN);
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
                    (Y, Z),
                    r,
                    0.035,
                    if r > 0.3 { HOUSE } else { WHITE },
                );
            }
            m.ball(V(0.36, 0.0, 0.34), V(0.045, 0.28, 0.28), GLASS);
            m.ball(V(0.41, 0.0, 0.34), V(0.03, 0.14, 0.14), CYAN);
            m.ball(V(-0.50, 0.0, 0.26), V(0.12, 0.14, 0.12), GLASS);
            m.slab(V(-0.42, -0.21, 0.18), V(0.5, 0.42, 0.03), HOUSE);
        }
        "MEBARGE" => {
            lift(&mut m, 0.0, 0.50, 0.32);
            m.taper(
                V(-0.55, -0.34, 0.13),
                V(1.10, 0.68, 0.24),
                [0.04, 0.20, 0.05, 0.05],
                WHITE,
            );
            // An open bay behind a wide canopy.
            m.slab(
                V(-0.45, -0.22, 0.30),
                V(0.52, 0.44, 0.08),
                mat(0.24, 0.28, 0.33),
            );
            m.slab(V(-0.45, -0.03, 0.31), V(0.52, 0.06, 0.09), SHELL);
            m.ball(V(0.22, 0.0, 0.36), V(0.17, 0.26, 0.12), GLASS);
            m.slab(V(-0.53, -0.36, 0.22), V(0.90, 0.06, 0.08), HOUSE);
            m.slab(V(-0.53, 0.30, 0.22), V(0.90, 0.06, 0.08), HOUSE);
            for s in [-0.30, 0.30] {
                m.rod(V(-0.60, s, 0.24), V(-0.42, s, 0.24), 0.07, CYAN);
            }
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
            // A dart with forward-swept wings.
            m.cone(V(-0.40, 0.0, 0.10), V(0.10, 0.0, 0.10), 0.09, 0.085, WHITE);
            m.cone(V(0.10, 0.0, 0.10), V(0.62, 0.0, 0.08), 0.085, 0.01, WHITE);
            m.ball(V(0.12, 0.0, 0.16), V(0.15, 0.055, 0.06), GLASS);
            for s in [-1.0, 1.0] {
                for i in 0..7 {
                    let u = i as f32 / 6.0;
                    m.rod(
                        V(-0.34 + 0.36 * u, 0.06 * s + 0.44 * s * u, 0.09),
                        V(-0.08 + 0.18 * u, 0.06 * s + 0.44 * s * u, 0.09),
                        0.042 - 0.012 * u,
                        if i >= 5 { HOUSE } else { WHITE },
                    );
                }
                m.cone(
                    V(-0.42, 0.08 * s, 0.12),
                    V(-0.50, 0.22 * s, 0.30),
                    0.045,
                    0.02,
                    HOUSE,
                );
            }
            m.rod(V(-0.45, 0.0, 0.10), V(-0.38, 0.0, 0.10), 0.07, CYAN);
        }
        "MEKITE" => {
            // A hoop wing around a glass eye.
            ring(&mut m, V(0.0, 0.0, 0.14), (X, Y), 0.42, 0.055, WHITE);
            for s in [-1.0, 1.0] {
                m.slab(V(-0.13, s * 0.42 - 0.065, 0.08), V(0.26, 0.13, 0.13), HOUSE);
            }
            m.rod(V(-0.42, 0.0, 0.14), V(0.42, 0.0, 0.14), 0.045, WHITE);
            m.rod(V(0.0, -0.42, 0.14), V(0.0, 0.42, 0.14), 0.035, WHITE);
            m.ball(V(0.02, 0.0, 0.16), V(0.20, 0.17, 0.14), WHITE);
            m.ball(V(0.12, 0.0, 0.17), V(0.13, 0.13, 0.11), GLASS);
            m.ball(V(0.42, 0.0, 0.12), V(0.07, 0.07, 0.07), CYAN);
            m.ball(V(0.0, 0.0, 0.03), V(0.10, 0.10, 0.04), CYAN);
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
    let riveted = IRON.with(Pattern::Panels(0.16));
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
            // A folded crane over the roof.
            m.rod(
                V(-0.52, 0.0, 0.72),
                V(0.66, 0.0, 0.66),
                0.04,
                mat(0.90, 0.70, 0.12).with(Pattern::Hazard(0.16)),
            );
            m.rod(V(0.66, 0.0, 0.66), V(0.66, 0.0, 0.40), 0.02, DARK);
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
            tracks(&mut m, -0.36, 0.72, 0.22, 0.13, 0.18);
            m.taper(
                V(-0.38, -0.20, 0.10),
                V(0.74, 0.40, 0.17),
                [0.02, 0.16, 0.02, 0.02],
                riveted,
            );
            m.slab(V(-0.40, -0.18, 0.20), V(0.12, 0.36, 0.10), HOUSE);
            stack(&mut m, -0.34, 0.12, 0.26, 0.14, 0.04);
            let mut t = Model::new();
            t.cone(V(0.0, 0.0, 0.26), V(0.0, 0.0, 0.40), 0.185, 0.14, HOUSE);
            t.rod(V(0.0, 0.0, 0.40), V(0.0, 0.0, 0.43), 0.08, DARK);
            let mut b = Model::new();
            b.rod(V(0.10, 0.0, 0.33), V(0.38, 0.0, 0.33), 0.055, IRON);
            b.rod(V(0.34, 0.0, 0.33), V(0.43, 0.0, 0.33), 0.075, DARK);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t),
                barrel: Some(b),
            };
        }
        "KIANVIL" => {
            tracks(&mut m, -0.55, 1.10, 0.36, 0.22, 0.26);
            m.slab(V(-0.58, -0.30, 0.14), V(1.12, 0.60, 0.20), riveted);
            m.wedge(
                V(0.42, -0.42, 0.10),
                V(0.24, 0.84, 0.16),
                0.10,
                0.02,
                mat(0.90, 0.70, 0.12).with(Pattern::Hazard(0.16)),
            );
            m.slab(V(-0.60, -0.26, 0.34), V(0.24, 0.52, 0.10), RUST);
            stack(&mut m, -0.48, 0.18, 0.40, 0.26, 0.055);
            stack(&mut m, -0.48, -0.18, 0.40, 0.26, 0.055);
            let mut t = Model::new();
            t.taper(
                V(-0.30, -0.26, 0.35),
                V(0.56, 0.52, 0.22),
                [0.04, 0.12, 0.05, 0.05],
                IRON,
            );
            t.slab(V(-0.28, -0.27, 0.42), V(0.40, 0.54, 0.09), HOUSE);
            t.rod(V(-0.08, 0.10, 0.56), V(-0.08, 0.10, 0.62), 0.08, DARK);
            let mut b = Model::new();
            for s in [-0.13, 0.13] {
                b.rod(V(0.18, s, 0.45), V(0.70, s, 0.45), 0.055, DARK);
                b.rod(V(0.66, s, 0.45), V(0.78, s, 0.45), 0.080, IRON);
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
            m.slab(V(0.10, -0.19, 0.15), V(0.20, 0.38, 0.27), HOUSE);
            m.slab(V(0.29, -0.15, 0.30), V(0.02, 0.30, 0.09), EMBER);
            m.taper(
                V(0.28, -0.14, 0.13),
                V(0.24, 0.28, 0.17),
                [0.0, 0.05, 0.02, 0.02],
                IRON,
            );
            let mut t = Model::new();
            t.rod(V(0.0, 0.0, 0.24), V(0.0, 0.0, 0.32), 0.14, DARK);
            t.slab(V(-0.06, -0.24, 0.27), V(0.05, 0.48, 0.24), HOUSE);
            for s in [-0.19, -0.09, 0.09, 0.19] {
                t.rod(V(-0.02, s, 0.36), V(0.30, s, 0.66), 0.03, DARK);
                t.rod(V(0.27, s, 0.63), V(0.32, s, 0.68), 0.045, IRON);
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
            // One huge bore pointing at the sky.
            m.rod(V(-0.18, 0.0, 0.26), V(0.26, 0.0, 0.78), 0.17, IRON);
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
            m.wedge(V(-0.66, -0.30, 0.02), V(0.20, 0.60, 0.22), 0.09, 0.0, DARK);
            m.slab(V(0.30, 0.08, 0.26), V(0.16, 0.16, 0.12), IRON);
            m.slab(
                V(0.30, -0.24, 0.26),
                V(0.16, 0.14, 0.09),
                mat(0.90, 0.70, 0.12),
            );
        }
        "KICRATE" => {
            for x in [-0.42, -0.16, 0.38] {
                for s in [-0.24, 0.24] {
                    m.rod(V(x, s - 0.05, 0.11), V(x, s + 0.05, 0.11), 0.115, DARK);
                }
            }
            m.slab(V(-0.58, -0.22, 0.13), V(1.12, 0.44, 0.07), DARK);
            m.slab(
                V(-0.60, -0.27, 0.20),
                V(0.76, 0.54, 0.36),
                RUST.with(Pattern::Ribs(0.10)),
            );
            m.slab(V(-0.61, -0.28, 0.44), V(0.78, 0.56, 0.05), HOUSE);
            m.slab(V(0.20, -0.21, 0.18), V(0.22, 0.42, 0.30), IRON);
            m.slab(V(0.405, -0.17, 0.35), V(0.03, 0.34, 0.09), EMBER);
            m.taper(
                V(0.40, -0.17, 0.14),
                V(0.20, 0.34, 0.17),
                [0.0, 0.03, 0.02, 0.02],
                IRON,
            );
            stack(&mut m, 0.19, 0.24, 0.20, 0.42, 0.035);
        }
        "KITUG" => {
            m.taper(
                V(-0.52, -0.23, 0.0),
                V(0.86, 0.46, 0.19),
                [-0.03, -0.03, -0.03, -0.03],
                RUST,
            );
            m.wedge(V(0.18, -0.24, 0.0), V(0.50, 0.48, 0.20), 0.0, 0.0, RUST);
            m.taper(
                V(0.30, -0.24, 0.0),
                V(0.40, 0.48, 0.20),
                [0.0, 0.30, 0.10, 0.10],
                RUST,
            );
            m.slab(V(-0.53, -0.27, 0.15), V(0.90, 0.54, 0.05), HOUSE);
            m.slab(V(-0.40, -0.15, 0.20), V(0.34, 0.30, 0.20), IRON);
            m.slab(V(-0.07, -0.12, 0.31), V(0.02, 0.24, 0.07), EMBER);
            stack(&mut m, -0.30, 0.0, 0.38, 0.38, 0.085);
            let mut t = Model::new();
            t.cone(V(0.0, 0.0, 0.20), V(0.0, 0.0, 0.33), 0.15, 0.12, HOUSE);
            t.rod(V(0.05, 0.0, 0.27), V(0.36, 0.0, 0.29), 0.05, DARK);
            return Craft {
                body: vec![Section::fixed(m)],
                turret: Some(t.at(V(0.20, 0.0, 0.0))),
                barrel: None,
            };
        }
        "KIDREAD" => {
            m.taper(
                V(-1.05, -0.28, 0.0),
                V(1.60, 0.56, 0.22),
                [-0.04, 0.0, -0.03, -0.03],
                IRON.with(Pattern::Panels(0.2)),
            );
            m.taper(
                V(0.50, -0.28, 0.0),
                V(0.70, 0.56, 0.24),
                [0.0, 0.45, 0.20, 0.20],
                IRON,
            );
            m.cone(V(0.60, 0.0, 0.12), V(1.25, 0.0, 0.20), 0.20, 0.02, IRON);
            m.slab(V(-1.05, -0.32, 0.17), V(1.60, 0.64, 0.045), HOUSE);
            m.slab(V(-0.40, -0.18, 0.22), V(0.62, 0.36, 0.18), RUST);
            m.slab(V(0.05, -0.14, 0.40), V(0.17, 0.28, 0.20), IRON);
            m.slab(V(0.215, -0.11, 0.49), V(0.02, 0.22, 0.06), EMBER);
            for x in [-0.32, -0.14] {
                stack(&mut m, x, 0.0, 0.38, 0.34, 0.075);
            }
            for (x, d, z) in [(0.50, 1.0, 0.22), (0.80, 1.0, 0.18), (-0.72, -1.0, 0.22)] {
                m.slab(V(x - 0.13, -0.17, z), V(0.26, 0.34, 0.14), HOUSE);
                for s in [-0.09, 0.09] {
                    m.rod(V(x, s, z + 0.08), V(x + 0.36 * d, s, z + 0.12), 0.035, DARK);
                }
            }
        }
        "KIBOMB" => {
            // A fat bomber with a plank wing.
            m.cone(V(-0.10, 0.0, 0.12), V(0.42, 0.0, 0.12), 0.13, 0.12, riveted);
            m.cone(
                V(-0.10, 0.0, 0.12),
                V(-0.58, 0.0, 0.17),
                0.13,
                0.05,
                riveted,
            );
            m.ball(
                V(0.42, 0.0, 0.12),
                V(0.12, 0.12, 0.12),
                mat(0.55, 0.42, 0.20),
            );
            m.slab(
                V(-0.06, -0.72, 0.14),
                V(0.28, 1.44, 0.05),
                RUST.with(Pattern::Ribs(0.14)),
            );
            for s in [-1.0, 1.0] {
                m.slab(
                    V(-0.07, if s > 0.0 { 0.54 } else { -0.73 }, 0.135),
                    V(0.30, 0.19, 0.065),
                    HOUSE,
                );
                for y in [0.26, 0.48] {
                    m.rod(V(-0.04, y * s, 0.15), V(0.30, y * s, 0.15), 0.06, DARK);
                    m.rod(
                        V(0.31, y * s, 0.15),
                        V(0.325, y * s, 0.15),
                        0.115,
                        mat(0.55, 0.55, 0.55),
                    );
                }
            }
            m.slab(V(-0.60, -0.26, 0.17), V(0.16, 0.52, 0.035), RUST);
            m.slab(V(-0.60, -0.02, 0.17), V(0.18, 0.04, 0.24), HOUSE);
        }
        "KIGYRO" => {
            m.taper(
                V(-0.24, -0.15, 0.02),
                V(0.50, 0.30, 0.24),
                [0.03, 0.12, 0.03, 0.03],
                riveted,
            );
            m.slab(V(0.10, -0.11, 0.14), V(0.13, 0.22, 0.09), EMBER);
            m.rod(V(-0.20, 0.0, 0.17), V(-0.68, 0.0, 0.24), 0.045, IRON);
            m.slab(V(-0.74, -0.02, 0.20), V(0.14, 0.04, 0.22), HOUSE);
            m.slab(V(-0.12, -0.36, 0.10), V(0.16, 0.72, 0.045), HOUSE);
            for s in [-0.32, 0.32] {
                m.rod(V(-0.14, s, 0.07), V(0.18, s, 0.07), 0.06, DARK);
            }
            m.rod(V(0.0, 0.0, 0.26), V(0.0, 0.0, 0.40), 0.03, DARK);
            let blade = mat(0.42, 0.40, 0.38);
            for i in 0..3 {
                let d = V(0.58, 0.0, 0.0).yaw(i as f32 * 2.0944 + 0.5);
                m.rod(V(0.0, 0.0, 0.40), V(d.0, d.1, 0.40), 0.028, blade);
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
    let mut m = Model::new();
    let shell = HIDE.with(Pattern::Mottle(0.10));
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
            m.ball(V(-0.05, 0.0, 0.38), V(0.56, 0.42, 0.34), shell);
            for i in 0..6 {
                let d = V(0.20, 0.0, 0.0).yaw(i as f32 * 1.0472);
                m.ball(V(-0.10 + d.0, d.1, 0.70), V(0.15, 0.15, 0.08), HOUSE);
            }
            m.ball(V(-0.10, 0.0, 0.76), V(0.12, 0.12, 0.12), SAP);
            for s in [-1.0, 1.0] {
                m.ball(V(-0.30, 0.34 * s, 0.34), V(0.13, 0.09, 0.13), SAP);
                m.ball(V(0.08, 0.38 * s, 0.34), V(0.11, 0.07, 0.11), SAP);
                limb(
                    &mut m,
                    &[
                        V(0.50, 0.12 * s, 0.30),
                        V(0.70, 0.20 * s, 0.26),
                        V(0.80, 0.06 * s, 0.18),
                    ],
                    0.05,
                    0.015,
                    BONE,
                );
            }
            m.ball(V(0.52, 0.0, 0.30), V(0.17, 0.20, 0.15), LEAF);
            return walk(
                m,
                legs(&[-0.42, -0.14, 0.14, 0.40], 0.30, 0.60, 0.34, 0.065, BONE),
                None,
            );
        }
        "VCGRAZE" => {
            // A slug with swollen ore sacs and mandibles.
            m.ball(
                V(-0.05, 0.0, 0.14),
                V(0.52, 0.26, 0.15),
                LEAF.with(Pattern::Mottle(0.08)),
            );
            for (x, r) in [(-0.34, 0.15), (-0.08, 0.20), (0.18, 0.15)] {
                m.ball(V(x, 0.0, 0.30), V(r, r * 1.1, r), ORE);
            }
            m.ball(V(-0.21, 0.0, 0.26), V(0.05, 0.24, 0.17), HOUSE);
            m.ball(V(0.06, 0.0, 0.26), V(0.05, 0.24, 0.17), HOUSE);
            m.ball(V(-0.46, 0.0, 0.22), V(0.08, 0.18, 0.12), HOUSE);
            m.ball(V(0.42, 0.0, 0.20), V(0.15, 0.17, 0.13), shell);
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
            m.ball(V(-0.08, 0.0, 0.25), V(0.34, 0.25, 0.19), HOUSE);
            m.ball(V(-0.08, 0.0, 0.265), V(0.35, 0.035, 0.195), HIDE);
            m.ball(V(0.24, 0.0, 0.22), V(0.13, 0.14, 0.11), shell);
            for s in [-1.0, 1.0] {
                m.ball(V(0.32, 0.08 * s, 0.26), V(0.04, 0.04, 0.04), SAP);
            }
            limb(
                &mut m,
                &[V(0.30, 0.0, 0.26), V(0.46, 0.0, 0.32), V(0.54, 0.0, 0.48)],
                0.055,
                0.015,
                BONE,
            );
            return walk(
                m,
                legs(&[-0.26, -0.06, 0.16], 0.20, 0.42, 0.24, 0.042, BONE),
                None,
            );
        }
        "VCBEHEM" => {
            // A crab: broad shell, great claws, a spitting stalk.
            m.ball(V(-0.05, 0.0, 0.32), V(0.44, 0.50, 0.22), shell);
            m.ball(V(-0.05, 0.0, 0.30), V(0.46, 0.52, 0.07), HOUSE);
            for (x, y) in [
                (-0.30, 0.0),
                (-0.15, 0.28),
                (-0.15, -0.28),
                (-0.38, 0.22),
                (-0.38, -0.22),
            ] {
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
            let mut t = Model::new();
            limb(
                &mut t,
                &[V(0.0, 0.0, 0.46), V(0.03, 0.0, 0.62), V(0.16, 0.0, 0.68)],
                0.10,
                0.09,
                LEAF,
            );
            t.cone(V(0.14, 0.0, 0.68), V(0.34, 0.0, 0.68), 0.08, 0.12, HIDE);
            t.ball(V(0.33, 0.0, 0.68), V(0.045, 0.09, 0.09), SAP);
            return walk(
                m,
                legs(&[-0.34, -0.12, 0.10], 0.38, 0.66, 0.30, 0.06, BONE),
                Some(t),
            );
        }
        "VCTHORN" => {
            m.ball(
                V(-0.05, 0.0, 0.22),
                V(0.36, 0.25, 0.16),
                LEAF.with(Pattern::Mottle(0.08)),
            );
            m.ball(V(0.32, 0.0, 0.20), V(0.12, 0.12, 0.10), shell);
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
            // A coiled shell and a long blossom neck.
            m.ball(V(0.0, 0.0, 0.10), V(0.55, 0.17, 0.10), LEAF);
            m.ball(V(-0.16, 0.0, 0.36), V(0.30, 0.17, 0.30), shell);
            ring(&mut m, V(-0.16, 0.0, 0.36), (X, Z), 0.22, 0.055, HOUSE);
            ring(&mut m, V(-0.16, 0.0, 0.36), (X, Z), 0.09, 0.045, HOUSE);
            for s in [-0.17, 0.17] {
                m.ball(V(-0.16, s, 0.36), V(0.05, 0.03, 0.05), SAP);
            }
            limb(
                &mut m,
                &[
                    V(0.30, 0.0, 0.12),
                    V(0.44, 0.0, 0.42),
                    V(0.40, 0.0, 0.70),
                    V(0.52, 0.0, 0.84),
                ],
                0.09,
                0.055,
                LEAF,
            );
            for i in 0..6 {
                let a = i as f32 * 1.0472;
                let o = V(-0.5, 0.0, 0.85).times(a.cos() * 0.13) + Y.times(a.sin() * 0.13);
                m.ball(V(0.55, 0.0, 0.88) + o, V(0.075, 0.075, 0.06), HOUSE);
            }
            m.ball(V(0.59, 0.0, 0.91), V(0.07, 0.07, 0.07), SAP);
        }
        "VCLOUSE" => {
            // Overlapping plates over a long low body.
            for i in 0..6 {
                let x = -0.52 + i as f32 * 0.20;
                let k = 1.0 - 0.16 * (i as f32 - 2.3).abs() / 2.3;
                m.ball(
                    V(x, 0.0, 0.16),
                    V(0.15, 0.34 * k, 0.25 * k),
                    if i % 2 == 0 { shell } else { HOUSE },
                );
            }
            m.ball(V(0.60, 0.0, 0.16), V(0.11, 0.18, 0.12), LEAF);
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
            // Three arches of a serpent and its raised head.
            for (x, r, z) in [(-0.62, 0.16, 0.0), (-0.22, 0.21, 0.02)] {
                limb(
                    &mut m,
                    &[
                        V(x - r, 0.0, -0.02),
                        V(x - r * 0.6, 0.0, r * 0.8 + z),
                        V(x, 0.0, r * 1.15 + z),
                        V(x + r * 0.6, 0.0, r * 0.8 + z),
                        V(x + r, 0.0, -0.02),
                    ],
                    0.10,
                    0.10,
                    shell,
                );
                m.cone(
                    V(x, 0.0, r * 1.2 + z),
                    V(x - 0.08, 0.0, r * 1.2 + 0.20 + z),
                    0.07,
                    0.01,
                    HOUSE,
                );
            }
            limb(
                &mut m,
                &[
                    V(0.16, 0.0, -0.02),
                    V(0.24, 0.0, 0.26),
                    V(0.36, 0.0, 0.42),
                    V(0.50, 0.0, 0.40),
                ],
                0.12,
                0.10,
                shell,
            );
            m.ball(V(0.58, 0.0, 0.40), V(0.19, 0.12, 0.10), HOUSE);
            m.cone(V(0.64, 0.0, 0.37), V(0.84, 0.0, 0.33), 0.08, 0.02, BONE);
            for s in [-1.0, 1.0] {
                m.ball(V(0.62, 0.09 * s, 0.45), V(0.04, 0.03, 0.04), SAP);
                m.cone(
                    V(0.48, 0.08 * s, 0.44),
                    V(0.30, 0.22 * s, 0.58),
                    0.05,
                    0.01,
                    HOUSE,
                );
            }
        }
        "VCKRAKEN" => {
            m.ball(V(-0.30, 0.0, 0.30), V(0.52, 0.36, 0.36), shell);
            m.ball(V(-0.70, 0.0, 0.42), V(0.24, 0.20, 0.20), HOUSE);
            m.ball(V(-0.30, 0.0, 0.34), V(0.07, 0.38, 0.38), HOUSE);
            for s in [-1.0, 1.0] {
                m.ball(V(0.10, 0.22 * s, 0.34), V(0.11, 0.09, 0.11), BONE);
                m.ball(V(0.17, 0.25 * s, 0.35), V(0.06, 0.06, 0.07), SAP);
                for (k, (y, x, z)) in [(0.10, 1.05, 0.42), (0.30, 0.90, 0.52), (0.50, 0.55, 0.40)]
                    .into_iter()
                    .enumerate()
                {
                    limb(
                        &mut m,
                        &[
                            V(0.05, 0.16 * s, 0.06),
                            V(x * 0.55, (y + 0.10) * s, 0.02),
                            V(x * 0.85, (y + 0.06) * s, z * 0.6),
                            V(x, y * s, z),
                            V(x - 0.12, y * 0.8 * s, z + 0.10),
                        ],
                        0.10,
                        0.03,
                        if k == 1 { HOUSE } else { HIDE },
                    );
                }
            }
        }
        "VCMOTH" => {
            m.cone(V(-0.44, 0.0, 0.08), V(0.12, 0.0, 0.14), 0.04, 0.10, LEAF);
            m.ball(V(0.20, 0.0, 0.14), V(0.13, 0.11, 0.10), BONE);
            for s in [-1.0, 1.0] {
                m.ball(V(0.16, 0.36 * s, 0.18), V(0.26, 0.32, 0.035), shell);
                m.ball(V(0.20, 0.42 * s, 0.195), V(0.13, 0.16, 0.035), HOUSE);
                m.ball(V(0.20, 0.42 * s, 0.21), V(0.055, 0.06, 0.035), SAP);
                m.ball(V(-0.24, 0.26 * s, 0.14), V(0.19, 0.22, 0.03), HOUSE);
                m.ball(V(-0.25, 0.27 * s, 0.155), V(0.08, 0.09, 0.03), HIDE);
                limb(
                    &mut m,
                    &[V(0.28, 0.05 * s, 0.18), V(0.44, 0.18 * s, 0.28)],
                    0.025,
                    0.018,
                    BONE,
                );
            }
        }
        "VCWASP" => {
            m.ball(V(0.0, 0.0, 0.18), V(0.17, 0.12, 0.13), HIDE);
            m.ball(V(0.24, 0.0, 0.17), V(0.11, 0.11, 0.10), LEAF);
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
                    if i % 2 == 0 { HOUSE } else { BONE },
                );
            }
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
            m.slab(
                V(-0.50, -0.18, 0.08),
                V(0.70, 0.36, 0.30),
                mat(0.60, 0.64, 0.60).with(Pattern::Ribs(0.12)),
            );
            m.slab(
                V(0.24, -0.16, 0.06),
                V(0.24, 0.32, 0.26),
                mat(0.28, 0.45, 0.62),
            );
            m.slab(
                V(0.46, -0.13, 0.20),
                V(0.03, 0.26, 0.09),
                mat(0.20, 0.25, 0.30),
            );
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}
