//! The vehicles, ships and aircraft of the three sides, as painted model
//! kits: a few big masses each, one oversized piece of equipment that says
//! what the thing does, dark recesses and bright bare metal.
//!
//! - The Compact's craft are hovercraft and jets in naval grey: rubber
//!   skirts, ducted fans, radar and great lenses.
//! - The Combine's are slabs of iron and oxide primer on tracks, with
//!   stacks and big bores.
//! - The Choir's walk or crawl: green copper armour on brass legs, with
//!   boilers, coils and tanks of acid.

use crate::buildings::{limb, ring};
use crate::solid::{HOUSE as PAINT, Mat, Model, Pattern, V, glow, mat, soft};
use crate::stencil::{self, Mark};
use crate::voxels::{Craft, Section};

const X: V = V(1.0, 0.0, 0.0);
const Y: V = V(0.0, 1.0, 0.0);
const Z: V = V(0.0, 0.0, 1.0);

/// Gloss paint in the owner's colour, in riveted plates.
const HOUSE: Mat = PAINT.with(Pattern::Hull(0.51));
/// Black openings.
const PIT: Mat = soft(0.05, 0.05, 0.06);
const RUBBER: Mat = soft(0.10, 0.10, 0.11);
/// Broken water.
const FOAM: Mat = soft(0.84, 0.90, 0.92);
const GUNMETAL: Mat = mat(0.22, 0.23, 0.25).metal(0.8);
const CHROME: Mat = mat(0.42, 0.45, 0.48).metal(1.0);
const TREAD: Mat = mat(0.34, 0.32, 0.30).with(Pattern::Ribs(0.085));

const GREY: Mat = mat(0.335, 0.375, 0.42)
    .with(Pattern::Hull(0.52))
    .metal(0.95);
const SLATE: Mat = mat(0.195, 0.225, 0.265).with(Pattern::Hull(0.36));
const GLASS: Mat = mat(0.07, 0.14, 0.20).metal(1.0);
const CYAN: Mat = glow(0.35, 1.0, 0.95);
/// Where that light falls off.
const SPILL: Mat = soft(0.07, 0.25, 0.29);

const IRON: Mat = mat(0.285, 0.272, 0.268)
    .with(Pattern::Hull(0.38))
    .metal(0.95);
/// Blackened boiler plate, beside all the rust.
const STEEL: Mat = mat(0.31, 0.28, 0.255).with(Pattern::Hull(0.46)).metal(0.9);
const PLATE: Mat = mat(0.29, 0.265, 0.245).with(Pattern::Hull(0.30)).metal(0.9);
/// The Combine's bright work is oily iron, the Choir's a greenish bronze.
const FORGED: Mat = mat(0.30, 0.265, 0.23).metal(0.9);
const BRONZE: Mat = mat(0.29, 0.29, 0.20).metal(0.9);
/// Firebrick about a boiler.
const BRICK: Mat = soft(0.50, 0.24, 0.15).with(Pattern::Bricks(0.075));
const OXIDE: Mat = mat(0.375, 0.265, 0.185)
    .with(Pattern::Hull(0.30))
    .metal(0.25);
const CANVAS: Mat = soft(0.40, 0.35, 0.24).with(Pattern::Ribs(0.15));
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const LAMP: Mat = glow(1.0, 0.97, 0.55);
const HAZARD: Mat = mat(0.72, 0.52, 0.12).with(Pattern::Hazard(0.13));

const PATINA: Mat = mat(0.215, 0.330, 0.300)
    .with(Pattern::Hull(0.34))
    .metal(0.9);
const MOSS: Mat = mat(0.150, 0.220, 0.200)
    .with(Pattern::Hull(0.30))
    .metal(0.6);
const BRASS: Mat = mat(0.40, 0.31, 0.16).metal(0.9);
/// Oiled brass of the joints, darker than the plates they carry.
const JOINT: Mat = mat(0.21, 0.18, 0.135).metal(0.7);
/// Ground steel, for points.
const BONE: Mat = mat(0.30, 0.285, 0.24).metal(0.3);
/// Bare zinc, for the machines that look at the sky.
const PALE: Mat = mat(0.47, 0.48, 0.41).with(Pattern::Hull(0.30)).metal(0.7);
const COPPER: Mat = mat(0.37, 0.215, 0.13).metal(1.0);
const SAP: Mat = glow(0.45, 1.0, 0.30);

const ORE: Mat = soft(0.52, 0.365, 0.12).with(Pattern::Mottle(0.05));

/// The craft with the given id.
///
/// # Panics
///
/// On an id the pack does not have.
pub fn craft(id: &str) -> Craft {
    let mut c = match &id[..2] {
        "ME" => meridian(id),
        "KI" => kiln(id),
        "VC" => choir(id),
        _ => stray(id),
    };
    // A tactical number or badge, where there is a deck for it.
    let place = IDS.iter().position(|i| *i == id).unwrap_or(0);
    let mark = match &id[..2] {
        // Not on the small and slender, where it would only be a smudge.
        _ if matches!(
            id,
            "MESKIFF" | "MESWIFT" | "MEKITE" | "KIBOMB" | "KIGYRO" | "KIRIVET"
        ) =>
        {
            None
        }
        "ME" => Some(Mark::digit(3 + 7 * place)),
        "KI" => Some(Mark::digit(5 + 3 * place)),
        "VC" => Some(Mark::eye()),
        _ => None,
    };
    if let (Some(mark), Some(hull)) = (mark, c.body.first_mut()) {
        let over: Vec<&Model> = [&c.turret, &c.barrel].into_iter().flatten().collect();
        if let Some(at) =
            stencil::place(&hull.model, &over, &mark, (1.0, Z), &[0.070, 0.058, 0.046])
        {
            stencil::paint(&mut hull.model, &mark, at);
        }
    }
    // In a crowd each kind stands out by how light its hull is.
    let tone = match id {
        "MEVIGIL" => 0.92,
        "MEHALO" => 1.0,
        "MELENS" | "MEBARGE" | "MEKEEL" => 1.22,
        "MESPIRE" => 1.14,
        "MESKIFF" => 1.12,
        "VCTHORN" => 0.96,
        "VCBEHEM" => 1.04,
        "VCBEETLE" | "VCLOUSE" => 1.22,
        // The Combine's iron is black beside the fire in it.
        "KICRATE" | "KIBOMB" | "KIANVIL" => 0.98,
        "KITHUMP" | "KIHAUL" | "KIRATTLE" => 1.02,
        _ => 1.0,
    };
    for s in &mut c.body {
        s.model.tone(tone);
    }
    for m in [&mut c.turret, &mut c.barrel].into_iter().flatten() {
        m.tone(tone);
    }
    // The small ones are drawn larger than life, to read at a glance.
    c.scale(match id {
        "MESKIFF" | "KIRIVET" => 1.26,
        "VCBEETLE" => 1.08,
        "MEVIGIL" | "KIRATTLE" | "VCTHORN" | "MEKITE" | "KIGYRO" | "VCWASP" => 1.20,
        "MELENS" | "KITHUMP" | "VCSNAIL" | "MEGLEAN" | "KIHAUL" | "VCGRAZE" => 1.12,
        "MESWIFT" | "KIBOMB" => 1.26,
        "VCMOTH" | "KITUG" => 1.15,
        // A patrol boat is two thirds of its fleet's cruiser.
        "MEKEEL" => 0.84,
        "MESPIRE" => 1.20,
        "MEHALO" | "KIANVIL" | "MEFOUND" | "KIWORKS" | "VCMOTHER" => 1.10,
        "KIDREAD" => 1.12,
        "VCEEL" => 0.84,
        "VCKRAKEN" => 1.18,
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

/// The dull yellow paint of a works crane.
const BOOM: Mat = mat(0.60, 0.43, 0.14);

/// Two jerrycans strapped to a flank or a deck, their foot at `at`.
fn cans(m: &mut Model, at: V) {
    const OLIVE: Mat = mat(0.31, 0.32, 0.17);
    for i in 0..2 {
        let c = at + V(0.135 * i as f32, 0.0, 0.0);
        m.taper(
            c - V(0.055, 0.045, 0.0),
            V(0.11, 0.09, 0.15),
            [0.0, 0.02, 0.0, 0.0],
            OLIVE,
        );
    }
    m.slab(at + V(-0.065, -0.052, 0.055), V(0.265, 0.104, 0.035), PIT);
}

/// The two sides of a craft.
const SIDES: [f32; 2] = [-1.0, 1.0];

fn single(m: Model) -> Craft {
    Craft {
        body: vec![Section::fixed(m)],
        ..Craft::default()
    }
}

fn armed(m: Model, turret: Model, barrel: Option<Model>) -> Craft {
    Craft {
        body: vec![Section::fixed(m)],
        turret: Some(turret),
        barrel,
    }
}

/// A box given by its middle, seen from above, and its foot.
fn block(m: &mut Model, c: V, size: V, tone: Mat) {
    m.slab(V(c.0 - size.0 / 2.0, c.1 - size.1 / 2.0, c.2), size, tone);
}

/// A grating let into a deck: a dark pit under bright slats.
fn grille(m: &mut Model, c: V, w: f32, d: f32) {
    block(m, c, V(w, d, 0.012), PIT);
    let n = (w / 0.055) as i32;
    for i in 0..n {
        let x = c.0 - w / 2.0 + (i as f32 + 0.5) * w / n as f32;
        block(m, V(x, c.1, c.2), V(0.022, d, 0.026), GUNMETAL);
    }
}

/// A round hatch with a bright rim.
fn hatch(m: &mut Model, c: V, r: f32, tone: Mat) {
    m.rod(c, c + V(0.0, 0.0, 0.022), r, CHROME);
    m.cone(c, c + V(0.0, 0.0, 0.045), r * 0.82, r * 0.62, tone);
}

/// A head lamp in its housing, looking ahead.
fn lamp(m: &mut Model, c: V) {
    m.rod(c - V(0.05, 0.0, 0.0), c, 0.040, GUNMETAL);
    m.ball(c, V(0.022, 0.032, 0.032), LAMP);
}

/// What a crew hangs on its machine: a hatch, two cans in a rack, a crate
/// with a warning on it and an aerial.
fn kit(m: &mut Model, c: V, k: f32) {
    for i in 0..2 {
        let y = 0.075 * k * (i as f32 - 0.5) * 2.0;
        block(
            m,
            c + V(0.0, y, 0.0),
            V(0.07 * k, 0.13 * k, 0.15 * k),
            CANVAS,
        );
        block(
            m,
            c + V(0.0, y, 0.15 * k),
            V(0.03 * k, 0.05 * k, 0.03 * k),
            GUNMETAL,
        );
    }
    block(
        m,
        c + V(0.0, 0.0, 0.05 * k),
        V(0.085 * k, 0.32 * k, 0.025),
        GUNMETAL,
    );
    whip(m, c + V(0.0, 0.17 * k, 0.05), 0.40);
}

/// A whip aerial.
fn whip(m: &mut Model, c: V, h: f32) {
    m.rod(c, c + V(0.0, 0.0, 0.05), 0.028, GUNMETAL);
    m.rod(c, c + V(-0.10 * h, 0.0, h), 0.012, GUNMETAL);
}

/// A gun from `at` along `d`: a thick sleeve, a slimmer tube and a heavy
/// muzzle.
fn gun(m: &mut Model, at: V, d: V, l: f32, r: f32) {
    let p = |k: f32| at + d.times(l * k);
    m.cone(p(0.0), p(0.45), r * 1.45, r * 1.25, GUNMETAL);
    m.rod(p(0.40), p(1.0), r * 1.05, CHROME.dim(0.60));
    m.rod(p(0.88), p(1.0), r * 1.45, GUNMETAL);
    m.rod(p(0.98), p(1.005), r * 0.9, PIT);
}

/// A shrouded fan of radius `r` that blows along x.
fn fan(m: &mut Model, c: V, r: f32, tone: Mat) {
    ring(m, c, (Y, Z), r, 0.040, tone);
    m.rod(c - V(0.012, 0.0, 0.0), c + V(0.012, 0.0, 0.0), r, PIT);
    for i in 0..4 {
        let a = i as f32 * 1.5708 + 0.5;
        let tip = c + V(0.0, r * 0.9 * a.cos(), r * 0.9 * a.sin());
        m.rod(c, tip, 0.024, CHROME);
    }
    m.ball(c, V(0.06, 0.05, 0.05), CHROME);
}

/// A jet pipe that ends at `to`.
fn jet(m: &mut Model, from: V, to: V, r: f32, fire: Mat) {
    let d = (to - from).unit();
    m.cone(from, to, r * 1.12, r, GUNMETAL);
    m.rod(to - d.times(0.03), to + d.times(0.006), r * 0.80, PIT);
    m.rod(to - d.times(0.03), to + d.times(0.012), r * 0.50, fire);
}

// ---------------------------------------------------------------------------
// The Meridian Compact

/// The rubber cushion of a hovercraft from the stern `x0` to the bow `x1`,
/// `w` to each side, with a line of grey deck above it.
fn cushion(m: &mut Model, x0: f32, x1: f32, w: f32, h: f32) {
    let r = h * 0.55;
    let nose = (x1 - x0) * 0.16;
    let line = [
        V(x0, -w, r),
        V(x1 - nose, -w, r),
        V(x1, -w * 0.55, r),
        V(x1, w * 0.55, r),
        V(x1 - nose, w, r),
        V(x0, w, r),
        V(x0, -w, r),
    ];
    // A smooth collar that floats clear of the ground.
    let up = V(0.0, 0.0, 0.035);
    limb(m, &line.map(|p| p + up), r * 0.92, r * 0.92, SLATE);
    let belly = V(x0 + 0.03, -w * 0.9, 0.05);
    m.slab(belly, V(x1 - x0 - nose * 0.5, 1.8 * w, h - 0.03), RUBBER);
    // A row of lift nozzles under it.
    let n = ((x1 - x0) / 0.27) as i32;
    for s in SIDES {
        for i in 0..n {
            let x = x0 + (x1 - nose - x0) * (i as f32 + 0.5) / n as f32;
            m.rod(
                V(x, w * 0.98 * s, 0.035),
                V(x, w * 0.98 * s, 0.075),
                0.082,
                GUNMETAL,
            );
        }
        // Its light: one long lamp in a dim tube, fading at its ends.
        let run = [
            V(x0 + 0.05, w * 1.02 * s, 0.022),
            V(x1 - nose, w * 1.02 * s, 0.022),
            V(x1 * 0.99, w * 0.55 * s, 0.022),
        ];
        for (a, b) in [(run[0], run[1]), (run[1], run[2])] {
            m.rod(a, b, 0.026, SPILL);
            let at = |k: f32| a + (b - a).times(k);
            m.rod(at(0.14), at(0.86), 0.034, CYAN);
        }
    }
}

fn meridian(id: &str) -> Craft {
    let mut m = Model::new();
    match id {
        "MEFOUND" => {
            // The base that unfolds: a round landing raft under the folded
            // radar dome, the bridge on its bow, two jet pods astern.
            let z = |x: f32, z: f32| V(x, 0.0, z);
            cans(&mut m, V(-0.02, -0.47, 0.26));
            m.rod(z(0.0, 0.03), z(0.0, 0.17), 0.60, RUBBER);
            ring(&mut m, z(0.0, 0.10), (X, Y), 0.58, 0.085, RUBBER);
            // Lift pads burn round its rim with dark gaps between them.
            for i in 0..9 {
                let (s, c) = (i as f32 * std::f32::consts::TAU / 9.0).sin_cos();
                m.ball(V(0.64 * c, 0.64 * s, 0.03), V(0.085, 0.085, 0.035), CYAN);
            }
            m.cone(z(0.0, 0.15), z(0.0, 0.26), 0.62, 0.55, GREY);
            // The rim carries the owner's paint between its four lashings.
            ring(&mut m, z(0.0, 0.215), (X, Y), 0.60, 0.040, HOUSE);
            for i in 0..4 {
                let u = X.yaw(0.785 + i as f32 * 1.5708).times(0.60);
                m.ball(u + z(0.0, 0.20), V(0.075, 0.075, 0.065), GUNMETAL);
            }
            for s in SIDES {
                // Ducted fans stand on the stern quarters.
                let y = 0.33 * s;
                m.rod(V(-0.46, y, 0.24), V(-0.46, y, 0.36), 0.05, GUNMETAL);
                fan(&mut m, V(-0.46, y, 0.46), 0.17, HOUSE);
                m.cone(V(-0.52, y, 0.46), V(-0.40, y, 0.46), 0.075, 0.045, GUNMETAL);
            }
            m.rod(V(0.02, 0.0, 0.26), V(0.02, 0.0, 0.40), 0.35, SLATE);
            m.rod(V(0.02, 0.0, 0.33), V(0.02, 0.0, 0.38), 0.362, HOUSE);
            m.ball(V(0.02, 0.0, 0.40), V(0.33, 0.33, 0.30), GREY);
            for i in 0..3 {
                let u = X.yaw(i as f32 * 1.0472);
                ring(&mut m, V(0.02, 0.0, 0.40), (u, Z), 0.325, 0.022, GUNMETAL);
            }
            m.rod(V(0.02, 0.0, 0.68), V(0.02, 0.0, 0.74), 0.09, GUNMETAL);
            m.ball(V(0.02, 0.0, 0.76), V(0.05, 0.05, 0.04), CYAN);
            // The bridge.
            m.taper(
                V(0.40, -0.36, 0.26),
                V(0.22, 0.30, 0.26),
                [0.02, 0.06, 0.02, 0.02],
                GREY,
            );
            m.slab(V(0.42, -0.375, 0.40), V(0.19, 0.33, 0.075), GLASS);
            whip(&mut m, V(0.44, -0.30, 0.52), 0.30);
            // Its crane arm lies folded along the other side.
            limb(
                &mut m,
                &[
                    V(-0.22, 0.42, 0.32),
                    V(0.16, 0.46, 0.62),
                    V(0.56, 0.36, 0.40),
                ],
                0.055,
                0.045,
                HAZARD,
            );
            hatch(&mut m, V(0.44, 0.10, 0.268), 0.08, SLATE);
            lamp(&mut m, V(0.64, -0.24, 0.24));
            lamp(&mut m, V(0.64, 0.24, 0.24));
        }
        "MEGLEAN" => {
            // The harvester: a suction mouth ahead, a drum of ore amidships.
            cushion(&mut m, -0.48, 0.42, 0.29, 0.14);
            cans(&mut m, V(0.20, -0.22, 0.23));
            m.taper(
                V(-0.52, -0.31, 0.13),
                V(0.92, 0.62, 0.10),
                [0.03, 0.08, 0.03, 0.03],
                GREY,
            );
            m.taper(
                V(-0.34, -0.29, 0.22),
                V(0.48, 0.58, 0.24),
                [-0.04, -0.04, -0.05, -0.05],
                SLATE,
            );
            for s in SIDES {
                m.taper(
                    V(-0.36, 0.325 * s - 0.02, 0.25),
                    V(0.52, 0.04, 0.18),
                    [0.0, 0.0, -0.03 * s, 0.03 * s],
                    HOUSE,
                );
                for x in [-0.30, -0.10, 0.10] {
                    m.rod(V(x, 0.31 * s, 0.22), V(x, 0.36 * s, 0.47), 0.022, GUNMETAL);
                }
            }
            // The ore goes round in a drum behind glass, hooped with steel.
            let drum = |y: f32| V(-0.10, y, 0.47);
            m.rod(drum(-0.29), drum(0.29), 0.215, GLASS.dim(0.8));
            // It is open on top and heaped above its rim.
            for (i, y) in [-0.19f32, -0.02, 0.17].into_iter().enumerate() {
                let r = 0.150 + 0.02 * (i % 2) as f32;
                m.boulder(
                    drum(y) + V(0.0, 0.0, 0.150),
                    V(0.175, r, 0.150),
                    41 + i as i32,
                    ORE,
                );
            }
            for y in [-0.30, 0.30] {
                m.rod(drum(y - 0.030), drum(y + 0.030), 0.245, GREY);
            }
            for s in SIDES {
                m.rod(drum(0.32 * s), drum(0.36 * s), 0.17, HOUSE);
                m.ball(drum(0.36 * s), V(0.06, 0.035, 0.06), CHROME);
                // Two jet pipes push it from behind.
                jet(
                    &mut m,
                    V(-0.36, 0.17 * s, 0.31),
                    V(-0.60, 0.17 * s, 0.31),
                    0.085,
                    CYAN,
                );
            }
            // The cab hangs over the mouth.
            m.taper(
                V(0.20, -0.15, 0.22),
                V(0.24, 0.30, 0.24),
                [0.0, 0.08, 0.02, 0.02],
                GREY,
            );
            m.taper(
                V(0.30, -0.13, 0.31),
                V(0.135, 0.26, 0.11),
                [0.0, 0.045, 0.01, 0.01],
                GLASS,
            );
            // The mouth: a wide hood on two pipes, brushes glinting below.
            m.taper(
                V(0.46, -0.44, 0.03),
                V(0.26, 0.88, 0.20),
                [0.10, 0.02, 0.05, 0.05],
                HOUSE,
            );
            m.slab(V(0.70, -0.41, 0.04), V(0.03, 0.82, 0.10), PIT);
            for i in 0..8 {
                let y = -0.37 + 0.105 * i as f32;
                m.rod(V(0.71, y, 0.02), V(0.76, y, 0.12), 0.020, CHROME);
            }
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        V(0.56, 0.22 * s, 0.18),
                        V(0.42, 0.25 * s, 0.38),
                        V(0.16, 0.24 * s, 0.50),
                    ],
                    0.055,
                    0.055,
                    CHROME.dim(0.8),
                );
            }
        }
        "MESKIFF" => {
            // The scout: a hover sled like a tuning fork, long, narrow and
            // open to the front, with the driver between its prongs.
            let horn = |a: f32, r: f32, z: f32| V(0.02 - 1.62 * r * a.cos(), 0.66 * r * a.sin(), z);
            for s in SIDES {
                let line = |z: f32, r: f32| {
                    (0..=9)
                        .map(|i| horn(s * i as f32 * 0.235, r, z))
                        .collect::<Vec<V>>()
                };
                limb(&mut m, &line(0.035, 0.43), 0.055, 0.045, CYAN);
                limb(&mut m, &line(0.095, 0.40), 0.085, 0.060, RUBBER);
                let deck = line(0.170, 0.38);
                limb(&mut m, &deck[..5], 0.085, 0.074, HOUSE);
                limb(&mut m, &deck[4..], 0.078, 0.058, HOUSE);
                // Steel straps divide the tube into chambers.
                for (a, r) in [(0.42, 0.094), (1.05, 0.086), (1.68, 0.077)] {
                    let way = horn(s * (a + 0.07), 0.38, 0.17) - horn(s * (a - 0.07), 0.38, 0.17);
                    let c = horn(s * a, 0.38, 0.17);
                    let d = way.unit().times(0.014);
                    m.rod(c - d, c + d, r, GUNMETAL);
                }
                // The guns ride on the tips.
                let tip = horn(s * 2.1, 0.39, 0.19);
                m.ball(tip, V(0.075, 0.075, 0.075), GREY);
                gun(&mut m, tip, X, 0.21, 0.040);
                m.rod(
                    V(-0.10, 0.0, 0.17),
                    horn(s * 1.35, 0.36, 0.18),
                    0.040,
                    SLATE,
                );
            }
            // One great caged propeller stands astern, taller than the driver.
            let hub = V(-0.60, 0.0, 0.50);
            ring(&mut m, hub, (Y, Z), 0.265, 0.045, CHROME);
            m.rod(hub - V(0.02, 0.0, 0.0), hub, 0.235, PIT);
            for a in [0.6f32, 1.65, 2.70] {
                let d = V(0.0, 0.225 * a.cos(), 0.225 * a.sin());
                m.rod(
                    hub + V(0.02, 0.0, 0.0) - d,
                    hub + V(0.02, 0.0, 0.0) + d,
                    0.030,
                    CHROME,
                );
                m.rod(
                    hub - V(0.05, 0.0, 0.0) - d,
                    hub - V(0.05, 0.0, 0.0) + d,
                    0.030,
                    CHROME,
                );
            }
            m.cone(hub, hub + V(0.13, 0.0, 0.0), 0.075, 0.030, GREY);
            for s in SIDES {
                m.rod(
                    V(-0.50, 0.12 * s, 0.22),
                    hub + V(0.0, 0.16 * s, -0.20),
                    0.030,
                    GUNMETAL,
                );
            }
            // The engine at the crown of the arch.
            m.taper(
                V(-0.56, -0.13, 0.15),
                V(0.38, 0.26, 0.15),
                [0.04, 0.10, 0.04, 0.04],
                GREY,
            );
            m.slab(V(-0.572, -0.090, 0.18), V(0.03, 0.18, 0.08), CYAN);
            // The driver sits in the open behind a raked screen.
            m.ball(V(-0.05, 0.0, 0.17), V(0.21, 0.150, 0.09), GREY);
            m.taper(
                V(0.02, -0.12, 0.22),
                V(0.09, 0.24, 0.15),
                [0.0, 0.07, 0.03, 0.03],
                GLASS,
            );
            m.ball(V(-0.09, 0.0, 0.25), V(0.075, 0.095, 0.085), SLATE);
            m.ball(V(-0.08, 0.0, 0.365), V(0.062, 0.062, 0.066), HOUSE);
            m.slab(V(-0.045, -0.05, 0.345), V(0.035, 0.10, 0.030), CYAN);
            // A hoop over the seat carries a light gun.
            let hoop: Vec<V> = (0..=6)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::PI / 6.0;
                    V(-0.22, 0.135 * a.cos(), 0.27 + 0.235 * a.sin())
                })
                .collect();
            limb(&mut m, &hoop, 0.028, 0.028, CHROME);
            m.rod(V(-0.30, 0.0, 0.535), V(-0.10, 0.0, 0.535), 0.050, GUNMETAL);
            m.rod(V(-0.12, 0.0, 0.535), V(0.22, 0.0, 0.535), 0.030, STEEL);
        }
        "MEHALO" => {
            // The main tank: a floating ring, open inside but for the four
            // beams that hold its turret. Light falls out of the gap.
            let hoop = |a: f32, r: f32, z: f32| V(r * a.cos() * 1.10, r * a.sin(), z);
            let full: Vec<V> = (0..=20)
                .map(|i| hoop(i as f32 * 0.31416, 0.47, 0.17))
                .collect();
            limb(&mut m, &full, 0.125, 0.125, GREY);
            // The owner's plates lie on its shoulders.
            for (a, b) in [(0.55f32, 1.25f32), (1.90, 2.60)] {
                for s in SIDES {
                    let arc: Vec<V> = (0..=5)
                        .map(|i| hoop((a + (b - a) * i as f32 / 5.0) * s, 0.480, 0.240))
                        .collect();
                    limb(&mut m, &arc, 0.082, 0.082, HOUSE);
                }
            }
            for i in 0..8 {
                let a = (i as f32 + 0.5) * 0.7854;
                let (p, q) = (hoop(a, 0.40, 0.05), hoop(a, 0.52, 0.05));
                m.rod(p, q, 0.055, CYAN);
            }
            for d in [X, X.times(-1.0), Y, Y.times(-1.0)] {
                m.block(
                    (d.times(0.16) + Z.times(0.17), d.times(0.44) + Z.times(0.17)),
                    (Z, d.cross(Z)),
                    (0.07, 0.085),
                    (0.05, 0.060),
                    SLATE,
                );
            }
            m.rod(V(0.0, 0.0, 0.06), V(0.0, 0.0, 0.27), 0.24, SLATE);
            m.rod(V(0.0, 0.0, 0.03), V(0.0, 0.0, 0.07), 0.17, CYAN);
            // A forked prow with its lamps, and two engines astern.
            for s in SIDES {
                m.taper(
                    V(0.42, 0.20 * s - 0.075, 0.09),
                    V(0.34, 0.15, 0.17),
                    [0.0, 0.20, 0.02, 0.02],
                    GREY,
                );
                lamp(&mut m, V(0.70, 0.20 * s, 0.17));
                block(&mut m, V(-0.55, 0.20 * s, 0.24), V(0.24, 0.20, 0.10), SLATE);
                grille(&mut m, V(-0.55, 0.20 * s, 0.34), 0.18, 0.15);
                jet(
                    &mut m,
                    V(-0.62, 0.20 * s, 0.29),
                    V(-0.76, 0.20 * s, 0.29),
                    0.075,
                    CYAN,
                );
            }
            let mut t = Model::new();
            t.rod(V(0.0, 0.0, 0.26), V(0.0, 0.0, 0.32), 0.27, PIT);
            t.cone(V(0.0, 0.0, 0.30), V(0.0, 0.0, 0.47), 0.31, 0.21, GREY);
            t.taper(
                V(-0.02, -0.20, 0.33),
                V(0.34, 0.40, 0.13),
                [0.0, 0.10, 0.05, 0.05],
                SLATE,
            );
            ring(&mut t, V(0.0, 0.0, 0.38), (X, Y), 0.34, 0.050, HOUSE);
            for i in 0..8 {
                let d = V(0.345, 0.0, 0.0).yaw(i as f32 * 0.7854 + 0.39);
                t.ball(V(d.0, d.1, 0.38), V(0.042, 0.042, 0.060), GUNMETAL);
            }
            hatch(&mut t, V(-0.06, 0.08, 0.47), 0.085, SLATE);
            t.taper(
                V(-0.12, -0.15, 0.47),
                V(0.13, 0.10, 0.08),
                [0.02, 0.02, 0.01, 0.01],
                GUNMETAL,
            );
            t.slab(V(0.005, -0.135, 0.495), V(0.02, 0.07, 0.035), CYAN);
            whip(&mut t, V(-0.18, -0.06, 0.45), 0.34);
            let mut b = Model::new();
            for s in SIDES {
                let y = 0.095 * s;
                b.rod(V(0.18, y, 0.39), V(0.80, y, 0.40), 0.046, CHROME.dim(0.62));
                // One long jacket: narrow rings would break up at this size.
                b.rod(V(0.26, y, 0.395), V(0.54, y, 0.397), 0.070, GUNMETAL);
                b.rod(V(0.76, y, 0.40), V(0.88, y, 0.40), 0.068, SLATE);
                b.rod(V(0.87, y, 0.40), V(0.888, y, 0.40), 0.044, CYAN);
            }
            return armed(m, t, Some(b));
        }
        "MEVIGIL" => {
            // The air watch: a tilted plate of radar behind four missiles.
            // It rides on a blunt plate, a little narrower ahead.
            let at = |x: f32, z: f32| V(x, 0.0, z);
            m.block(
                (at(-0.42, 0.08), at(0.42, 0.08)),
                (Y, Z),
                (0.38, 0.065),
                (0.27, 0.065),
                RUBBER,
            );
            m.block(
                (at(-0.44, 0.16), at(0.45, 0.15)),
                (Y, Z),
                (0.40, 0.055),
                (0.29, 0.035),
                GREY,
            );
            let edge = [
                V(-0.45, -0.43, 0.030),
                V(0.45, -0.30, 0.030),
                V(0.45, 0.30, 0.030),
                V(-0.45, 0.43, 0.030),
                V(-0.45, -0.43, 0.030),
            ];
            // Lift pads along its edges, with dark gaps between them.
            limb(&mut m, &edge, 0.026, 0.026, GUNMETAL);
            // A fat rolled skirt runs all round, as on a dodgem.
            let skirt = edge.map(|e| V(e.0, e.1, 0.115));
            limb(&mut m, &skirt, 0.075, 0.075, GREY);
            for s in SIDES {
                m.rod(
                    V(-0.26, 0.402 * s, 0.115),
                    V(0.22, 0.333 * s, 0.115),
                    0.086,
                    HOUSE,
                );
            }
            for e in skirt {
                m.ball(e, V(0.105, 0.105, 0.085), CHROME);
            }
            for e in edge.windows(2) {
                let way = e[1] - e[0];
                let n = if way.len() > 0.6 { 3 } else { 1 };
                for i in 0..n {
                    let t = |k: f32| e[0] + way.times((i as f32 + k) / n as f32);
                    m.rod(t(0.04), t(0.96), 0.026, SPILL);
                    m.rod(t(0.34), t(0.66), 0.034, CYAN);
                }
            }
            for s in SIDES {
                limb(
                    &mut m,
                    &[V(-0.42, 0.40 * s, 0.17), V(0.42, 0.29 * s, 0.16)],
                    0.040,
                    0.034,
                    HOUSE,
                );
                lamp(&mut m, V(0.47, 0.20 * s, 0.155));
            }
            m.taper(
                V(0.12, -0.18, 0.20),
                V(0.22, 0.36, 0.15),
                [0.0, 0.09, 0.02, 0.02],
                SLATE,
            );
            m.taper(
                V(0.20, -0.16, 0.25),
                V(0.115, 0.32, 0.07),
                [0.0, 0.05, 0.01, 0.01],
                GLASS,
            );
            grille(&mut m, V(-0.38, 0.0, 0.212), 0.12, 0.34);
            // The mount turns in the ring that marks the Compact's work.
            ring(&mut m, V(-0.10, 0.0, 0.225), (X, Y), 0.235, 0.045, CHROME);
            let mut t = Model::new();
            t.rod(V(-0.10, 0.0, 0.20), V(-0.10, 0.0, 0.34), 0.13, GUNMETAL);
            block(&mut t, V(-0.10, 0.0, 0.34), V(0.18, 0.22, 0.15), SLATE);
            let d = V(0.64, 0.0, 0.77);
            for s in SIDES {
                // One fat missile on each arm, finned like a dream of a car.
                let c = V(-0.16, 0.24 * s, 0.38);
                for (dy, dz) in [(0.0, 0.0)] {
                    let foot = c + V(0.0, dy, dz);
                    t.rod(foot - d.times(0.06), foot + d.times(0.46), 0.098, CHROME);
                    for (a, b) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
                        let out = Y.times(a) + V(-0.77, 0.0, 0.64).times(b);
                        t.cone(
                            foot + d.times(0.10),
                            foot - d.times(0.12) + out.times(0.17),
                            0.045,
                            0.022,
                            HOUSE,
                        );
                    }
                    t.rod(foot + d.times(0.22), foot + d.times(0.32), 0.106, HOUSE);
                    t.cone(
                        foot + d.times(0.46),
                        foot + d.times(0.70),
                        0.090,
                        0.010,
                        CYAN,
                    );
                }
            }
            t.rod(V(-0.10, -0.24, 0.42), V(-0.10, 0.24, 0.42), 0.045, GUNMETAL);
            // A square slab of radar, tiled like a waffle iron.
            t.rod(V(-0.20, 0.0, 0.46), V(-0.30, 0.0, 0.62), 0.035, GUNMETAL);
            let n = V(0.907, 0.0, 0.42);
            let v = V(-0.42, 0.0, 0.907);
            let c = V(-0.30, 0.0, 0.72);
            t.block(
                (c - n.times(0.05), c),
                (Y, v),
                (0.21, 0.16),
                (0.21, 0.16),
                HOUSE,
            );
            t.block(
                (c, c + n.times(0.012)),
                (Y, v),
                (0.18, 0.13),
                (0.18, 0.13),
                SLATE,
            );
            for a in [-0.12, -0.04, 0.04, 0.12] {
                for b in [-0.085, 0.0, 0.085] {
                    let p = c + Y.times(a) + v.times(b);
                    t.block(
                        (p, p + n.times(0.030)),
                        (Y, v),
                        (0.028, 0.030),
                        (0.028, 0.030),
                        if (a * b) == 0.0 { CYAN } else { CHROME },
                    );
                }
            }
            return armed(m, t, None);
        }
        "MELENS" => {
            // The siege engine: a lighthouse lens on a gun carriage, banks
            // of capacitors behind it.
            // Two long pontoons, and the carriage bridges them.
            for s in SIDES {
                let y = 0.29 * s;
                m.rod(V(-0.60, y, 0.10), V(0.46, y, 0.10), 0.095, RUBBER);
                m.ball(V(0.46, y, 0.10), V(0.16, 0.095, 0.095), GREY);
                m.ball(V(-0.60, y, 0.10), V(0.10, 0.095, 0.095), GREY);
                m.rod(
                    V(-0.62, 0.36 * s, 0.03),
                    V(0.50, 0.36 * s, 0.03),
                    0.034,
                    CYAN,
                );
                for x in [-0.40, -0.05, 0.28] {
                    m.rod(V(x - 0.03, y, 0.10), V(x + 0.03, y, 0.10), 0.112, SLATE);
                }
            }
            m.slab(V(-0.58, -0.22, 0.14), V(0.92, 0.44, 0.08), GREY);
            for s in SIDES {
                m.slab(V(-0.46, 0.29 * s - 0.02, 0.13), V(0.72, 0.04, 0.075), HOUSE);
                // Yoke.
                m.taper(
                    V(0.00, 0.27 * s - 0.035, 0.21),
                    V(0.24, 0.07, 0.32),
                    [0.07, 0.07, 0.0, 0.0],
                    SLATE,
                );
                m.rod(
                    V(0.12, 0.23 * s, 0.50),
                    V(0.12, 0.32 * s, 0.50),
                    0.055,
                    CHROME,
                );
                for x in [-0.48, -0.36, -0.24] {
                    m.rod(V(x, 0.15 * s, 0.21), V(x, 0.15 * s, 0.40), 0.055, GUNMETAL);
                    m.rod(V(x, 0.15 * s, 0.39), V(x, 0.15 * s, 0.425), 0.038, CHROME);
                }
            }
            let d = V(0.94, 0.0, 0.342);
            let c = V(0.12, 0.0, 0.50);
            let up = V(-0.342, 0.0, 0.94);
            let p = |k: f32| c + d.times(k);
            m.cone(p(-0.34), p(-0.10), 0.09, 0.20, GUNMETAL);
            m.cone(p(-0.10), p(0.22), 0.20, 0.275, GREY);
            ring(&mut m, p(0.22), (Y, up), 0.275, 0.045, HOUSE);
            m.rod(p(0.20), p(0.235), 0.245, GLASS);
            for (r, k) in [(0.19, 0.016), (0.12, 0.014)] {
                ring(&mut m, p(0.235), (Y, up), r, k, CHROME);
            }
            m.rod(p(0.23), p(0.255), 0.075, CYAN);
            limb(
                &mut m,
                &[p(-0.32), V(-0.32, 0.0, 0.44), V(-0.36, 0.0, 0.24)],
                0.05,
                0.05,
                RUBBER,
            );
            m.taper(
                V(0.26, -0.27, 0.21),
                V(0.14, 0.16, 0.11),
                [0.0, 0.05, 0.02, 0.02],
                GLASS,
            );
        }
        "MEBARGE" => {
            // The troop ferry: an open well deck between two side houses,
            // a ramp at the bow, two fans astern.
            cushion(&mut m, -0.60, 0.50, 0.36, 0.15);
            m.slab(V(-0.62, -0.38, 0.14), V(1.12, 0.76, 0.08), GREY);
            m.slab(V(-0.40, -0.20, 0.215), V(0.92, 0.40, 0.015), GUNMETAL);
            for s in SIDES {
                m.taper(
                    V(-0.60, 0.29 * s - 0.09, 0.22),
                    V(1.04, 0.18, 0.20),
                    [0.0, 0.10, 0.02, 0.02],
                    HOUSE,
                );
                m.slab(
                    V(-0.44, 0.385 * s - 0.012, 0.27),
                    V(0.70, 0.024, 0.09),
                    HOUSE,
                );
                for x in [-0.36, -0.14, 0.08] {
                    hatch(&mut m, V(x, 0.29 * s, 0.42), 0.055, SLATE);
                }
            }
            // Two great fans in round ducts stand astern.
            for s in SIDES {
                let c = V(-0.54, 0.235 * s, 0.68);
                let at = |x: f32| c + V(x, 0.0, 0.0);
                m.cone(at(-0.12), at(0.06), 0.225, 0.250, GREY);
                m.rod(at(0.04), at(0.105), 0.262, SLATE);
                m.rod(at(0.09), at(0.110), 0.215, PIT);
                m.rod(at(-0.125), at(-0.11), 0.190, PIT);
                for i in 0..2 {
                    let a = i as f32 * 1.5708 + 0.5;
                    let d = V(0.0, 0.205 * a.cos(), 0.205 * a.sin());
                    for x in [0.115, -0.125] {
                        m.rod(at(x) - d, at(x) + d, 0.030, STEEL);
                    }
                }
                m.cone(at(0.10), at(0.19), 0.070, 0.020, CHROME);
            }
            for s in SIDES {
                m.rod(
                    V(-0.56, 0.29 * s, 0.40),
                    V(-0.56, 0.20 * s, 0.50),
                    0.03,
                    GUNMETAL,
                );
                m.slab(V(-0.72, 0.13 * s - 0.012, 0.44), V(0.13, 0.024, 0.36), GREY);
            }
            // The wheelhouse stands on the starboard house.
            m.taper(
                V(0.18, -0.38, 0.42),
                V(0.20, 0.18, 0.15),
                [0.02, 0.05, 0.02, 0.02],
                GREY,
            );
            m.slab(V(0.20, -0.375, 0.47), V(0.18, 0.17, 0.055), GLASS);
            whip(&mut m, V(0.22, -0.30, 0.57), 0.26);
            // Two rows of helmets in the well.
            for x in [-0.28, -0.12, 0.04, 0.20] {
                for y in [-0.10, 0.10] {
                    m.ball(V(x, y, 0.29), V(0.056, 0.056, 0.075), HOUSE);
                }
            }
            // The ramp lies down on its chains.
            m.block(
                (V(0.69, 0.0, 0.085), V(0.70, 0.0, 0.115)),
                (Y, V(0.93, 0.0, -0.36).unit()),
                (0.27, 0.20),
                (0.27, 0.20),
                HAZARD,
            );
            for s in SIDES {
                m.rod(
                    V(0.44, 0.27 * s, 0.42),
                    V(0.84, 0.26 * s, 0.06),
                    0.012,
                    CHROME,
                );
            }
        }
        "MEKEEL" => {
            // The patrol boat: a knife of a hull with a high raked bow, a
            // white bow wave, a tall bridge with its mast amidships and one
            // gun on the foredeck.
            hull(&mut m, -0.90, 0.92, 0.200, 0.21, GREY);
            hull(&mut m, -0.91, 0.90, 0.212, 0.075, RUBBER);
            // The raised forecastle runs out to the stem.
            m.block(
                (V(0.30, 0.0, 0.25), V(1.06, 0.0, 0.36)),
                (Y, Z),
                (0.165, 0.055),
                (0.012, 0.065),
                GREY,
            );
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        V(-0.88, 0.200 * s, 0.205),
                        V(0.28, 0.195 * s, 0.215),
                        V(0.36, 0.165 * s, 0.300),
                        V(1.06, 0.0, 0.420),
                    ],
                    0.030,
                    0.028,
                    HOUSE,
                );
                // The lift lamps of the Compact, all along the waterline.
                m.rod(
                    V(-0.80, 0.222 * s, 0.085),
                    V(0.30, 0.222 * s, 0.085),
                    0.024,
                    CYAN,
                );
                // Foam: a wave parted by the bow, dying along the side.
                limb(
                    &mut m,
                    &[
                        V(0.94, 0.02 * s, 0.030),
                        V(0.62, 0.190 * s, 0.040),
                        V(0.20, 0.285 * s, 0.018),
                    ],
                    0.050,
                    0.018,
                    FOAM,
                );
                // Depth charges in their racks at the stern.
                for k in 0..3 {
                    let x = -0.80 + 0.095 * k as f32;
                    m.rod(V(x, 0.07 * s, 0.25), V(x, 0.17 * s, 0.25), 0.042, GUNMETAL);
                }
            }
            // The gun house, no higher than the bridge windows.
            m.rod(V(0.34, 0.0, 0.29), V(0.34, 0.0, 0.33), 0.130, SLATE);
            ring(&mut m, V(0.34, 0.0, 0.335), (X, Y), 0.165, 0.030, CHROME);
            m.ball(V(0.33, 0.0, 0.34), V(0.135, 0.125, 0.115), HOUSE);
            gun(&mut m, V(0.42, 0.0, 0.39), V(0.96, 0.0, 0.28), 0.40, 0.044);
            // The bridge: a drum with a ring of windows under a dome.
            m.slab(V(-0.46, -0.125, 0.20), V(0.54, 0.25, 0.13), GREY);
            m.rod(V(-0.06, 0.0, 0.30), V(-0.06, 0.0, 0.46), 0.140, GREY);
            m.rod(V(-0.06, 0.0, 0.46), V(-0.06, 0.0, 0.53), 0.150, GLASS);
            m.ball(V(-0.06, 0.0, 0.53), V(0.145, 0.145, 0.085), GREY);
            // The mast astern of it, with a yard and the ring of its radar.
            m.cone(
                V(-0.30, 0.0, 0.30),
                V(-0.36, 0.0, 0.98),
                0.040,
                0.018,
                GUNMETAL,
            );
            m.rod(V(-0.34, -0.17, 0.72), V(-0.34, 0.17, 0.72), 0.020, GUNMETAL);
            ring(&mut m, V(-0.36, 0.0, 0.94), (Y, Z), 0.190, 0.036, HOUSE);
            m.ball(V(-0.36, 0.0, 0.94), V(0.05, 0.05, 0.05), CYAN);
            m.slab(V(-0.60, -0.012, 0.50), V(0.24, 0.024, 0.15), HOUSE);
            for s in SIDES {
                jet(
                    &mut m,
                    V(-0.84, 0.10 * s, 0.11),
                    V(-0.98, 0.10 * s, 0.11),
                    0.062,
                    CYAN,
                );
            }
        }
        "MESPIRE" => {
            // The cruiser: two knife-thin hulls that carry a deck between
            // them, and a radar tower that is also its gun.
            for s in SIDES {
                let mut h = Model::new();
                hull(&mut h, -0.92, 0.98, 0.125, 0.19, GREY);
                hull(&mut h, -0.93, 0.99, 0.135, 0.07, RUBBER);
                h.rod(
                    V(-0.84, 0.138 * s, 0.080),
                    V(0.42, 0.138 * s, 0.080),
                    0.024,
                    CYAN,
                );
                m.add(&h.at(V(0.0, 0.225 * s, 0.0)));
                limb(
                    &mut m,
                    &[
                        V(-0.96, 0.325 * s, 0.185),
                        V(0.36, 0.325 * s, 0.185),
                        V(0.72, 0.29 * s, 0.205),
                        V(0.96, 0.225 * s, 0.25),
                    ],
                    0.036,
                    0.030,
                    HOUSE,
                );
                // Blue light under the deck, where the lift fans blow.
                m.rod(
                    V(-0.80, 0.10 * s, 0.09),
                    V(0.52, 0.10 * s, 0.09),
                    0.022,
                    CYAN,
                );
            }
            m.taper(
                V(-0.92, -0.24, 0.14),
                V(1.52, 0.48, 0.065),
                [0.02, 0.10, 0.02, 0.02],
                GREY,
            );
            m.rod(V(0.58, -0.22, 0.15), V(0.58, 0.22, 0.15), 0.045, HOUSE);
            m.taper(
                V(-0.44, -0.18, 0.19),
                V(0.72, 0.36, 0.13),
                [0.04, 0.10, 0.02, 0.02],
                GREY,
            );
            m.taper(
                V(-0.28, -0.14, 0.32),
                V(0.42, 0.28, 0.13),
                [0.03, 0.06, 0.02, 0.02],
                SLATE,
            );
            m.taper(
                V(-0.02, -0.145, 0.37),
                V(0.165, 0.29, 0.05),
                [0.0, 0.03, 0.005, 0.005],
                GLASS,
            );
            // The tower narrows in steps to the emitter in its hoop.
            m.taper(
                V(-0.24, -0.11, 0.45),
                V(0.24, 0.22, 0.24),
                [0.05, 0.05, 0.04, 0.04],
                GREY,
            );
            for s in SIDES {
                m.slab(
                    V(-0.21, 0.10 * s - 0.012, 0.50),
                    V(0.17, 0.024, 0.13),
                    HOUSE,
                );
            }
            m.cone(V(-0.12, 0.0, 0.66), V(-0.12, 0.0, 0.96), 0.130, 0.075, GREY);
            m.rod(V(-0.12, 0.0, 0.80), V(-0.12, 0.0, 0.85), 0.125, HOUSE);
            ring(&mut m, V(-0.12, 0.0, 1.08), (X, Y), 0.330, 0.066, HOUSE);
            m.ball(V(-0.12, 0.0, 1.09), V(0.190, 0.190, 0.215), CYAN);
            for i in 0..3 {
                let d = V(0.320, 0.0, 0.0).yaw(i as f32 * 2.0944);
                m.rod(
                    V(-0.12, 0.0, 0.88),
                    V(-0.12 + d.0, d.1, 1.08),
                    0.028,
                    CHROME,
                );
            }
            // Twin ring engines on the quarters.
            for s in SIDES {
                ring(
                    &mut m,
                    V(-0.92, 0.15 * s, 0.32),
                    (Y, Z),
                    0.110,
                    0.030,
                    HOUSE,
                );
                m.rod(
                    V(-0.94, 0.15 * s, 0.32),
                    V(-0.91, 0.15 * s, 0.32),
                    0.082,
                    CYAN,
                );
            }
            m.ball(V(0.10, 0.0, 0.42), V(0.12, 0.11, 0.09), GREY);
            // Launch hatches ahead, a helicopter's deck astern.
            for x in [0.36, 0.46] {
                for y in [-0.10, 0.10] {
                    block(&mut m, V(x, y, 0.205), V(0.09, 0.10, 0.025), SLATE);
                    block(&mut m, V(x, y, 0.225), V(0.05, 0.06, 0.012), CHROME);
                }
            }
            m.rod(V(-0.72, 0.0, 0.195), V(-0.72, 0.0, 0.215), 0.19, SLATE);
            ring(&mut m, V(-0.72, 0.0, 0.212), (X, Y), 0.13, 0.016, CHROME);
            for x in [-0.50, 0.30] {
                m.rod(V(x, 0.0, 0.20), V(x, 0.0, 0.28), 0.07, GUNMETAL);
                let d = if x < 0.0 { -1.0 } else { 1.0 };
                gun(&mut m, V(x, 0.0, 0.27), V(d, 0.0, 0.10).unit(), 0.24, 0.024);
            }
        }
        "MESWIFT" => {
            // The strike jet: a cranked delta on two engines.
            m.taper(
                V(-0.50, -0.13, 0.10),
                V(0.64, 0.26, 0.11),
                [0.0, 0.12, 0.05, 0.05],
                GREY,
            );
            m.cone(V(0.02, 0.0, 0.155), V(0.40, 0.0, 0.145), 0.085, 0.055, GREY);
            m.cone(
                V(0.38, 0.0, 0.146),
                V(0.66, 0.0, 0.135),
                0.056,
                0.008,
                SLATE,
            );
            m.ball(V(0.22, 0.0, 0.205), V(0.16, 0.050, 0.060), GLASS);
            for s in SIDES {
                // Wing, narrowing in strips from the root to the tip.
                for i in 0..13 {
                    let t = i as f32 / 12.0;
                    let y = 0.11 + 0.46 * t;
                    let front = 0.20 - 0.50 * t - 0.10 * (0.3 - t).max(0.0);
                    let back = -0.44 - 0.04 * t;
                    let tone = if t > 0.55 { HOUSE } else { GREY };
                    m.slab(
                        V(back, if s > 0.0 { y } else { -y - 0.042 }, 0.125),
                        V(front - back, 0.042, 0.034),
                        tone,
                    );
                }
                // Intake, engine, fin, missile, foreplane.
                m.taper(
                    V(-0.16, 0.105 * s - 0.045, 0.07),
                    V(0.26, 0.09, 0.11),
                    [0.0, 0.04, 0.0, 0.0],
                    SLATE,
                );
                m.slab(V(0.085, 0.105 * s - 0.035, 0.085), V(0.02, 0.07, 0.07), PIT);
                jet(
                    &mut m,
                    V(-0.40, 0.075 * s, 0.155),
                    V(-0.60, 0.075 * s, 0.155),
                    0.070,
                    CYAN,
                );
                m.rod(
                    V(-0.26, 0.32 * s, 0.09),
                    V(0.06, 0.32 * s, 0.09),
                    0.026,
                    CHROME,
                );
                m.cone(
                    V(0.05, 0.32 * s, 0.09),
                    V(0.13, 0.32 * s, 0.09),
                    0.026,
                    0.004,
                    HOUSE,
                );
            }
            // A hoop of a wing round the tail.
            ring(&mut m, V(-0.42, 0.0, 0.19), (Y, Z), 0.250, 0.040, HOUSE);
            ring(&mut m, V(-0.475, 0.0, 0.19), (Y, Z), 0.235, 0.018, CYAN);
            // The lift ring set in its back.
            m.rod(V(-0.22, 0.0, 0.20), V(-0.22, 0.0, 0.222), 0.095, CYAN);
            ring(&mut m, V(-0.22, 0.0, 0.222), (X, Y), 0.110, 0.026, CHROME);
            m.slab(V(-0.44, -0.035, 0.20), V(0.42, 0.07, 0.03), SLATE);
        }
        "MEKITE" => {
            // The gunship: four shrouded rotors about a glazed nose.
            m.ball(V(0.02, 0.0, 0.14), V(0.28, 0.12, 0.11), GREY);
            m.ball(V(0.20, 0.0, 0.14), V(0.14, 0.10, 0.09), GLASS);
            m.cone(V(-0.20, 0.0, 0.16), V(-0.50, 0.0, 0.20), 0.07, 0.035, GREY);
            m.wedge(
                V(-0.58, -0.016, 0.19),
                V(0.16, 0.032, 0.17),
                0.04,
                0.0,
                HOUSE,
            );
            for s in SIDES {
                for x in [-0.22, 0.24] {
                    let c = V(x, 0.36 * s, 0.17);
                    m.rod(V(x * 0.5, 0.0, 0.17), c, 0.034, SLATE);
                    ring(&mut m, c, (X, Y), 0.165, 0.040, HOUSE);
                    for i in 0..3 {
                        let d = V(0.145, 0.0, 0.0).yaw(i as f32 * 1.0472 + x);
                        m.rod(c - d, c + d, 0.012, CHROME);
                    }
                    m.ball(c, V(0.045, 0.045, 0.04), GUNMETAL);
                }
                // Gun pods under the chin and rocket drums inboard.
                gun(&mut m, V(0.02, 0.10 * s, 0.03), X, 0.42, 0.034);
                m.rod(
                    V(-0.14, 0.17 * s, 0.07),
                    V(0.10, 0.17 * s, 0.07),
                    0.050,
                    SLATE,
                );
                m.rod(
                    V(0.095, 0.17 * s, 0.07),
                    V(0.105, 0.17 * s, 0.07),
                    0.036,
                    PIT,
                );
            }
        }
        "METURR" | "MEFLAKT" => {
            // Base-defence turrets stand on their pedestal's top.
            let z = 0.42;
            if id == "METURR" {
                m.cone(
                    V(0.0, 0.0, z - 0.02),
                    V(0.0, 0.0, z + 0.17),
                    0.20,
                    0.13,
                    GREY,
                );
                m.taper(
                    V(-0.22, -0.11, z + 0.02),
                    V(0.16, 0.22, 0.15),
                    [0.02, 0.0, 0.03, 0.03],
                    HOUSE,
                );
                m.rod(
                    V(0.08, 0.0, z + 0.10),
                    V(0.52, 0.0, z + 0.11),
                    0.045,
                    CHROME,
                );
                for k in 0..3 {
                    let x = 0.18 + 0.11 * k as f32;
                    m.rod(
                        V(x, 0.0, z + 0.10),
                        V(x + 0.05, 0.0, z + 0.10),
                        0.072,
                        GUNMETAL,
                    );
                }
                m.rod(V(0.50, 0.0, z + 0.11), V(0.56, 0.0, z + 0.11), 0.065, SLATE);
                m.rod(V(0.555, 0.0, z + 0.11), V(0.57, 0.0, z + 0.11), 0.042, CYAN);
            } else {
                m.rod(V(0.0, 0.0, z - 0.04), V(0.0, 0.0, z + 0.10), 0.09, GUNMETAL);
                block(&mut m, V(-0.02, 0.0, z + 0.05), V(0.16, 0.20, 0.13), SLATE);
                let d = V(0.70, 0.0, 0.714);
                for s in SIDES {
                    for dz in [0.0, 0.115] {
                        let f = V(-0.12 - 0.5 * dz, 0.17 * s, z + 0.03 + dz);
                        m.rod(f, f + d.times(0.36), 0.052, GREY);
                        m.rod(f + d.times(0.08), f + d.times(0.15), 0.060, HOUSE);
                        m.cone(f + d.times(0.35), f + d.times(0.48), 0.040, 0.005, CHROME);
                    }
                }
                m.ball(V(0.07, 0.0, z + 0.14), V(0.035, 0.05, 0.035), CYAN);
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

// ---------------------------------------------------------------------------
// The Kiln Combine

/// A pair of tracks `w` apart, from the rear `x` over length `l`, each `k`
/// wide and `h` high.
fn tracks(m: &mut Model, x: f32, l: f32, w: f32, k: f32, h: f32) {
    for s in SIDES {
        let y = s * w;
        let r = h / 2.0;
        let (a, b) = (V(x + r, y, r), V(x + l - r, y, r));
        let across = V(0.0, k / 2.0, 0.0);
        // The belt around its two end wheels.
        for c in [a, b] {
            m.rod(c - across, c + across, r, TREAD);
        }
        block(m, V((a.0 + b.0) / 2.0, y, 0.0), V(l - h, k, h), TREAD);
        // Cleats stand out along the top and the ends.
        let n = (l / 0.095) as i32;
        for i in 0..n {
            let u = a.0 + (b.0 - a.0) * i as f32 / (n - 1) as f32;
            block(m, V(u, y, h - 0.006), V(0.030, k, 0.024), GUNMETAL);
        }
        // Road wheels in the shadow of the side.
        let out = V(0.0, s * (k / 2.0 - 0.006), 0.0);
        let step = V(0.0, s * 0.026, 0.0);
        block(
            m,
            V((a.0 + b.0) / 2.0, y + out.1, r * 0.35),
            V(l - h, 0.018, h * 0.62),
            PIT,
        );
        let wheels = ((l - h) / (h * 0.66)).round().max(2.0) as i32;
        for i in 0..=wheels {
            let u = a.0 + (b.0 - a.0) * i as f32 / wheels as f32;
            let c = V(u, y, r * 0.92) + out;
            m.rod(c, c + step, h * 0.31, soft(0.27, 0.25, 0.23));
            m.rod(c, c + step.times(1.6), h * 0.11, GUNMETAL);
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
    // The bow, bent from five plates a side that sweep up to the stem.
    const N: i32 = 5;
    let at = |i: i32| {
        let u = (i as f32 / N as f32 * 1.5).sin() / 1.5f32.sin();
        let k = (1.0 - u * u).max(0.0004).sqrt();
        (x0 + l * (0.62 + 0.38 * u), w * k, h * (1.0 + 0.40 * u * u))
    };
    for i in 0..N {
        let ((xa, wa, ha), (xb, wb, hb)) = (at(i), at(i + 1));
        m.block(
            (V(xa, 0.0, ha / 2.0), V(xb, 0.0, hb / 2.0)),
            (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0)),
            (wa, ha / 2.0),
            (wb, hb / 2.0),
            tone,
        );
    }
}

/// A smoke stack with a banded lip.
fn stack(m: &mut Model, x: f32, y: f32, z: f32, h: f32, r: f32) {
    m.rod(V(x, y, z), V(x, y, z + h), r, GUNMETAL);
    m.rod(V(x, y, z + h - 0.045), V(x, y, z + h), r * 1.30, IRON);
    m.rod(
        V(x, y, z + h * 0.40),
        V(x, y, z + h * 0.40 + 0.03),
        r * 1.18,
        PLATE,
    );
    m.rod(V(x, y, z + h - 0.01), V(x, y, z + h + 0.008), r * 0.85, PIT);
}

/// A furnace door: fire behind bars, facing along `x` if `side` is 0 and
/// outward to that side otherwise.
fn firebox(m: &mut Model, c: V, w: f32, h: f32, side: f32) {
    if side == 0.0 {
        m.slab(V(c.0 - 0.012, c.1 - w / 2.0, c.2), V(0.024, w, h), EMBER);
        m.slab(
            V(c.0 - 0.026, c.1 - 0.024, c.2),
            V(0.052, 0.048, h),
            GUNMETAL,
        );
    } else {
        m.slab(V(c.0 - w / 2.0, c.1 - 0.012, c.2), V(w, 0.024, h), EMBER);
        m.slab(
            V(c.0 - 0.024, c.1 - 0.026, c.2),
            V(0.048, 0.052, h),
            GUNMETAL,
        );
    }
}

fn kiln(id: &str) -> Craft {
    let mut m = Model::new();
    match id {
        "KIWORKS" => {
            // The base on tracks: a railway crane over a boiler house.
            tracks(&mut m, -0.68, 1.34, 0.37, 0.21, 0.26);
            m.slab(V(-0.68, -0.33, 0.17), V(1.30, 0.66, 0.16), IRON);
            for s in SIDES {
                m.slab(
                    V(-0.62, 0.37 * s - 0.12, 0.275),
                    V(1.14, 0.24, 0.028),
                    OXIDE,
                );
            }
            m.slab(V(-0.60, -0.31, 0.33), V(0.70, 0.62, 0.24), BRICK);
            m.taper(
                V(-0.63, -0.34, 0.57),
                V(0.76, 0.68, 0.09),
                [0.08, 0.08, 0.14, 0.14],
                HOUSE,
            );
            firebox(&mut m, V(-0.61, 0.0, 0.38), 0.30, 0.12, 0.0);
            for s in SIDES {
                firebox(&mut m, V(-0.28, 0.315 * s, 0.40), 0.24, 0.10, s);
                stack(&mut m, -0.48, 0.20 * s, 0.62, 0.36, 0.055);
            }
            // The driver's cab, low at the front.
            m.taper(
                V(0.24, -0.29, 0.33),
                V(0.30, 0.26, 0.25),
                [0.0, 0.05, 0.02, 0.02],
                HOUSE,
            );
            m.slab(V(0.30, -0.30, 0.43), V(0.245, 0.28, 0.08), GLASS);
            grille(&mut m, V(0.38, 0.16, 0.335), 0.22, 0.20);
            // The boom: two lattice girders from the turntable over the bow.
            let mut c = Model::new();
            c.rod(V(-0.10, 0.0, 0.62), V(-0.10, 0.0, 0.72), 0.20, GUNMETAL);
            let p = |t: f32, s: f32, up: f32| {
                V(
                    -0.16 + 1.02 * t,
                    s * (0.11 - 0.06 * t),
                    0.72 + 0.30 * t + up * (0.11 - 0.05 * t),
                )
            };
            for s in SIDES {
                for up in [0.0, 1.0] {
                    c.rod(p(0.0, s, up), p(1.0, s, up), 0.026, BOOM);
                }
                for k in 0..4 {
                    let t = k as f32 / 4.0;
                    let up = (k % 2) as f32;
                    c.rod(p(t, s, up), p(t + 0.25, s, 1.0 - up), 0.018, BOOM);
                }
            }
            block(&mut c, V(-0.32, 0.0, 0.68), V(0.22, 0.34, 0.20), IRON);
            c.slab(V(-0.44, -0.18, 0.72), V(0.03, 0.36, 0.12), HOUSE);
            c.rod(V(-0.16, 0.0, 0.84), V(-0.08, 0.0, 1.14), 0.022, GUNMETAL);
            c.rod(V(-0.08, 0.0, 1.14), V(0.86, 0.0, 1.08), 0.012, GUNMETAL);
            c.rod(V(-0.08, 0.0, 1.14), V(-0.36, 0.0, 0.88), 0.012, GUNMETAL);
            c.rod(V(0.84, 0.0, 1.04), V(0.84, 0.0, 0.66), 0.013, GUNMETAL);
            c.slab(V(0.76, -0.07, 0.54), V(0.16, 0.14, 0.13), HOUSE);
            // It swings to one side, so that it shows from ahead as well.
            m.add(&c.at(V(0.10, 0.0, 0.0)).yaw(0.42).at(V(-0.10, 0.0, 0.0)));
            firebox(&mut m, V(0.622, 0.0, 0.18), 0.30, 0.10, 0.0);
            lamp(&mut m, V(0.64, -0.24, 0.29));
            lamp(&mut m, V(0.64, 0.24, 0.29));
        }
        "KIHAUL" => {
            // The harvester: a tipping bin behind a coal cutter's drum.
            tracks(&mut m, -0.52, 0.94, 0.29, 0.17, 0.22);
            m.slab(V(-0.52, -0.26, 0.15), V(0.88, 0.52, 0.12), IRON);
            m.taper(
                V(-0.50, -0.27, 0.27),
                V(0.58, 0.54, 0.24),
                [-0.05, -0.05, -0.07, -0.07],
                OXIDE,
            );
            for s in SIDES {
                m.taper(
                    V(-0.52, 0.315 * s - 0.018, 0.33),
                    V(0.62, 0.036, 0.15),
                    [0.0, 0.0, -0.03 * s, 0.03 * s],
                    HOUSE,
                );
                for x in [-0.46, -0.22, 0.02] {
                    m.rod(V(x, 0.28 * s, 0.27), V(x, 0.36 * s, 0.52), 0.024, PLATE);
                }
            }
            firebox(&mut m, V(-0.535, 0.0, 0.17), 0.34, 0.10, 0.0);
            m.slab(V(-0.56, -0.36, 0.505), V(0.70, 0.72, 0.035), IRON);
            m.slab(V(-0.51, -0.31, 0.515), V(0.60, 0.62, 0.03), PIT);
            m.wedge(V(-0.48, -0.28, 0.52), V(0.54, 0.56, 0.14), 0.15, 0.16, ORE);
            m.taper(
                V(0.16, -0.24, 0.27),
                V(0.22, 0.28, 0.27),
                [0.0, 0.04, 0.02, 0.02],
                PLATE,
            );
            m.slab(V(0.20, -0.25, 0.39), V(0.165, 0.30, 0.08), GLASS);
            stack(&mut m, 0.26, 0.17, 0.26, 0.42, 0.045);
            firebox(&mut m, V(0.372, 0.0, 0.165), 0.30, 0.085, 0.0);
            // The cutter: a toothed drum between two heavy arms.
            for s in SIDES {
                limb(
                    &mut m,
                    &[V(0.24, 0.37 * s, 0.26), V(0.60, 0.37 * s, 0.15)],
                    0.050,
                    0.045,
                    HOUSE,
                );
                m.rod(
                    V(0.26, 0.31 * s, 0.38),
                    V(0.50, 0.36 * s, 0.22),
                    0.020,
                    FORGED,
                );
            }
            m.rod(V(0.60, -0.34, 0.15), V(0.60, 0.34, 0.15), 0.115, GUNMETAL);
            for i in 0..3 {
                let y = -0.23 + 0.23 * i as f32;
                for k in 0..5 {
                    let a = k as f32 * 1.2566 + 0.6 * i as f32;
                    let d = V(a.cos(), 0.0, a.sin());
                    let c = V(0.60, y, 0.15);
                    m.cone(c + d.times(0.08), c + d.times(0.205), 0.082, 0.016, PLATE);
                }
            }
        }
        "KIRIVET" => {
            // The scout: an armoured motor tricycle with a naval gun on it.
            for s in SIDES {
                m.rod(
                    V(-0.20, 0.16 * s, 0.17),
                    V(-0.20, 0.28 * s, 0.17),
                    0.175,
                    RUBBER,
                );
                m.rod(
                    V(-0.20, 0.27 * s, 0.17),
                    V(-0.20, 0.292 * s, 0.17),
                    0.105,
                    PLATE,
                );
                m.rod(
                    V(-0.20, 0.27 * s, 0.17),
                    V(-0.20, 0.31 * s, 0.17),
                    0.040,
                    GUNMETAL,
                );
                m.taper(
                    V(-0.40, 0.22 * s - 0.07, 0.34),
                    V(0.40, 0.14, 0.05),
                    [0.08, 0.08, 0.0, 0.0],
                    PLATE,
                );
                m.rod(
                    V(0.18, 0.055 * s, 0.33),
                    V(0.44, 0.065 * s, 0.13),
                    0.022,
                    FORGED,
                );
            }
            m.rod(V(0.44, -0.05, 0.13), V(0.44, 0.05, 0.13), 0.135, RUBBER);
            m.rod(V(0.44, -0.06, 0.13), V(0.44, 0.06, 0.13), 0.060, PLATE);
            m.taper(
                V(0.32, -0.065, 0.27),
                V(0.26, 0.13, 0.035),
                [0.04, 0.04, 0.0, 0.0],
                HOUSE,
            );
            m.taper(
                V(-0.44, -0.15, 0.12),
                V(0.66, 0.30, 0.16),
                [0.03, 0.18, 0.04, 0.04],
                IRON,
            );
            m.taper(
                V(0.02, -0.12, 0.26),
                V(0.20, 0.24, 0.12),
                [0.06, 0.02, 0.03, 0.03],
                HOUSE,
            );
            lamp(&mut m, V(0.27, 0.0, 0.34));
            firebox(&mut m, V(-0.445, 0.0, 0.16), 0.18, 0.08, 0.0);
            for s in SIDES {
                m.rod(
                    V(-0.20, 0.10 * s, 0.18),
                    V(-0.48, 0.10 * s, 0.28),
                    0.030,
                    FORGED.dim(0.8),
                );
            }
            // A little boiler and its stack ride behind.
            m.rod(V(-0.42, -0.13, 0.30), V(-0.42, 0.13, 0.30), 0.075, OXIDE);
            m.rod(V(-0.42, 0.15, 0.30), V(-0.42, 0.15, 0.56), 0.036, GUNMETAL);
            m.rod(V(-0.42, 0.15, 0.53), V(-0.42, 0.15, 0.57), 0.046, IRON);
            // The rider's helmet behind the shield.
            m.ball(
                V(-0.06, 0.0, 0.37),
                V(0.07, 0.08, 0.10),
                soft(0.20, 0.17, 0.13),
            );
            m.ball(V(-0.05, 0.0, 0.48), V(0.070, 0.070, 0.065), GUNMETAL);
            let mut t = Model::new();
            t.rod(V(-0.27, 0.0, 0.28), V(-0.27, 0.0, 0.56), 0.045, GUNMETAL);
            t.taper(
                V(-0.25, -0.15, 0.50),
                V(0.05, 0.30, 0.20),
                [0.03, 0.0, 0.05, 0.05],
                HOUSE,
            );
            let mut b = Model::new();
            gun(
                &mut b,
                V(-0.40, 0.0, 0.61),
                V(1.0, 0.0, 0.03).unit(),
                0.66,
                0.030,
            );
            return armed(m, t, Some(b));
        }
        "KIANVIL" => {
            // The main tank: twice the armour anyone needs and two guns.
            tracks(&mut m, -0.64, 1.28, 0.42, 0.25, 0.29);
            m.taper(
                V(-0.64, -0.36, 0.12),
                V(1.26, 0.72, 0.22),
                [0.06, 0.20, 0.0, 0.0],
                IRON,
            );
            for s in SIDES {
                // Side skirts hung over the tracks.
                m.slab(
                    V(-0.58, 0.42 * s - 0.14, 0.295),
                    V(1.12, 0.28, 0.030),
                    OXIDE,
                );
                for x in [-0.56, -0.19, 0.18] {
                    m.taper(
                        V(x, 0.555 * s - 0.016, 0.13),
                        V(0.34, 0.032, 0.18),
                        [0.015, 0.015, 0.0, 0.0],
                        HOUSE,
                    );
                }
                stack(&mut m, -0.58, 0.16 * s, 0.30, 0.24, 0.050);
                lamp(&mut m, V(0.52, 0.28 * s, 0.31));
            }
            m.taper(
                V(0.44, -0.33, 0.12),
                V(0.16, 0.66, 0.15),
                [0.02, 0.12, 0.0, 0.0],
                PLATE,
            );
            grille(&mut m, V(-0.44, 0.0, 0.342), 0.24, 0.50);
            firebox(&mut m, V(-0.645, 0.0, 0.17), 0.36, 0.10, 0.0);
            firebox(&mut m, V(0.592, 0.0, 0.135), 0.32, 0.085, 0.0);
            block(&mut m, V(0.36, 0.42, 0.325), V(0.22, 0.14, 0.07), GUNMETAL);
            block(&mut m, V(0.36, -0.42, 0.325), V(0.18, 0.16, 0.08), CANVAS);
            let mut t = Model::new();
            t.rod(V(-0.02, 0.0, 0.33), V(-0.02, 0.0, 0.37), 0.29, PIT);
            t.taper(
                V(-0.36, -0.31, 0.36),
                V(0.66, 0.62, 0.13),
                [0.06, 0.16, 0.05, 0.05],
                IRON,
            );
            t.taper(
                V(-0.32, -0.27, 0.48),
                V(0.50, 0.54, 0.09),
                [0.04, 0.12, 0.09, 0.09],
                HOUSE,
            );
            t.slab(V(-0.46, -0.22, 0.38), V(0.12, 0.44, 0.12), GUNMETAL);
            for s in SIDES {
                firebox(&mut t, V(-0.16, 0.302 * s, 0.385), 0.24, 0.060, s);
            }
            t.slab(V(-0.455, -0.20, 0.49), V(0.10, 0.40, 0.035), CANVAS);
            hatch(&mut t, V(-0.12, 0.13, 0.565), 0.090, PLATE);
            t.rod(V(-0.14, -0.13, 0.56), V(-0.14, -0.13, 0.62), 0.075, IRON);
            gun(&mut t, V(-0.12, -0.13, 0.64), X, 0.24, 0.016);
            whip(&mut t, V(-0.30, 0.22, 0.52), 0.36);
            let mut b = Model::new();
            block(&mut b, V(0.24, 0.0, 0.39), V(0.14, 0.44, 0.14), GUNMETAL);
            for s in SIDES {
                gun(&mut b, V(0.24, 0.125 * s, 0.46), X, 0.78, 0.055);
            }
            return armed(m, t, Some(b));
        }
        "KIRATTLE" => {
            // The flak wagon: a half-track under four long barrels.
            tracks(&mut m, -0.52, 0.62, 0.24, 0.14, 0.21);
            for s in SIDES {
                m.rod(
                    V(0.36, 0.17 * s, 0.12),
                    V(0.36, 0.29 * s, 0.12),
                    0.125,
                    RUBBER,
                );
                m.rod(
                    V(0.36, 0.28 * s, 0.12),
                    V(0.36, 0.30 * s, 0.12),
                    0.065,
                    PLATE,
                );
                m.taper(
                    V(0.22, 0.23 * s - 0.07, 0.24),
                    V(0.28, 0.14, 0.04),
                    [0.05, 0.05, 0.0, 0.0],
                    HOUSE,
                );
                // Rolled tarpaulins over the tracks.
                m.rod(
                    V(-0.52, 0.255 * s, 0.245),
                    V(0.08, 0.255 * s, 0.245),
                    0.058,
                    CANVAS.dim(0.85),
                );
                lamp(&mut m, V(0.55, 0.10 * s, 0.24));
            }
            m.slab(V(-0.54, -0.20, 0.14), V(1.04, 0.40, 0.10), IRON);
            m.taper(
                V(0.08, -0.19, 0.24),
                V(0.20, 0.38, 0.19),
                [0.02, 0.05, 0.02, 0.02],
                HOUSE,
            );
            m.slab(V(0.12, -0.20, 0.32), V(0.145, 0.40, 0.065), GLASS);
            m.taper(
                V(0.26, -0.15, 0.22),
                V(0.28, 0.30, 0.12),
                [0.0, 0.05, 0.03, 0.03],
                IRON,
            );
            m.slab(V(0.535, -0.11, 0.14), V(0.02, 0.22, 0.14), GUNMETAL);
            firebox(&mut m, V(0.560, 0.0, 0.155), 0.18, 0.10, 0.0);
            for s in SIDES {
                firebox(&mut m, V(-0.34, 0.236 * s, 0.25), 0.24, 0.055, s);
            }
            m.slab(V(-0.54, -0.23, 0.24), V(0.60, 0.03, 0.08), IRON);
            m.slab(V(-0.54, 0.20, 0.24), V(0.60, 0.03, 0.08), IRON);
            // Its boiler behind the cab.
            firebox(&mut m, V(-0.545, 0.0, 0.16), 0.26, 0.09, 0.0);
            m.rod(V(0.02, 0.14, 0.24), V(0.02, 0.14, 0.60), 0.045, GUNMETAL);
            m.rod(V(0.02, 0.14, 0.56), V(0.02, 0.14, 0.61), 0.057, IRON);
            let mut t = Model::new();
            t.rod(V(-0.22, 0.0, 0.23), V(-0.22, 0.0, 0.30), 0.17, GUNMETAL);
            block(&mut t, V(-0.24, 0.0, 0.30), V(0.20, 0.20, 0.18), IRON);
            for s in SIDES {
                t.taper(
                    V(-0.22, 0.24 * s - 0.09, 0.34),
                    V(0.05, 0.18, 0.24),
                    [0.02, 0.0, 0.02, 0.02],
                    HOUSE,
                );
                for (y, z) in [(0.12, 0.44), (0.25, 0.52)] {
                    let foot = V(-0.30, y * s, z - 0.08);
                    let d = V(0.70, 0.16 * s, 0.71).unit();
                    t.rod(foot, foot + d.times(0.30), 0.062, GUNMETAL);
                    t.rod(foot, foot + d.times(0.70), 0.036, PLATE);
                    t.cone(
                        foot + d.times(0.64),
                        foot + d.times(0.76),
                        0.042,
                        0.066,
                        GUNMETAL,
                    );
                }
                t.rod(
                    V(-0.34, 0.16 * s, 0.40),
                    V(-0.24, 0.16 * s, 0.40),
                    0.075,
                    OXIDE,
                );
            }
            return armed(m, t, None);
        }
        "KITHUMP" => {
            // The siege mortar: a bore a man could sleep in.
            tracks(&mut m, -0.58, 1.12, 0.30, 0.18, 0.23);
            m.taper(
                V(-0.56, -0.29, 0.13),
                V(1.08, 0.58, 0.16),
                [0.03, 0.12, 0.0, 0.0],
                IRON,
            );
            for s in SIDES {
                m.slab(
                    V(-0.52, 0.30 * s - 0.10, 0.235),
                    V(0.94, 0.20, 0.028),
                    HOUSE,
                );
                // The cheeks that carry the trunnions.
                m.taper(
                    V(-0.26, 0.24 * s - 0.035, 0.28),
                    V(0.44, 0.07, 0.30),
                    [0.12, 0.12, 0.0, 0.0],
                    OXIDE,
                );
                firebox(&mut m, V(-0.06, 0.285 * s, 0.33), 0.20, 0.075, s);
                m.rod(
                    V(-0.04, 0.20 * s, 0.52),
                    V(-0.04, 0.31 * s, 0.52),
                    0.060,
                    FORGED,
                );
                m.rod(
                    V(0.26, 0.12 * s, 0.30),
                    V(0.10, 0.12 * s, 0.62),
                    0.030,
                    FORGED,
                );
            }
            let d = V(0.60, 0.0, 0.80);
            let p = |k: f32| V(-0.20, 0.0, 0.34) + d.times(k);
            m.ball(p(0.0), V(0.20, 0.19, 0.19), GUNMETAL);
            m.cone(p(0.0), p(0.50), 0.195, 0.165, PLATE);
            for k in [0.14, 0.32] {
                m.rod(p(k), p(k + 0.06), 0.205, GUNMETAL);
            }
            m.rod(p(0.46), p(0.62), 0.215, HOUSE);
            m.rod(p(0.61), p(0.632), 0.160, PIT);
            // Two spades dig it in, and the next bomb waits.
            for s in SIDES {
                m.block(
                    (V(-0.52, 0.20 * s, 0.22), V(-0.80, 0.24 * s, 0.03)),
                    (Y, V(0.55, 0.0, 0.83)),
                    (0.045, 0.045),
                    (0.110, 0.030),
                    GUNMETAL,
                );
            }
            m.cone(V(-0.50, 0.0, 0.40), V(-0.28, 0.0, 0.40), 0.10, 0.10, OXIDE);
            m.ball(V(0.42, 0.17, 0.35), V(0.10, 0.10, 0.10), GUNMETAL);
            m.taper(
                V(0.32, -0.25, 0.29),
                V(0.18, 0.20, 0.15),
                [0.0, 0.05, 0.02, 0.02],
                PLATE,
            );
            m.slab(V(0.36, -0.26, 0.36), V(0.135, 0.22, 0.04), GLASS);
            lamp(&mut m, V(0.52, 0.18, 0.24));
            firebox(&mut m, V(0.515, -0.04, 0.145), 0.24, 0.08, 0.0);
        }
        "KICRATE" => {
            // The amphibious carrier: a floating iron shed.
            tracks(&mut m, -0.54, 1.02, 0.30, 0.17, 0.21);
            m.taper(
                V(-0.60, -0.29, 0.10),
                V(1.22, 0.58, 0.20),
                [0.06, -0.10, 0.0, 0.0],
                IRON,
            );
            m.taper(
                V(-0.58, -0.36, 0.29),
                V(0.92, 0.72, 0.20),
                [0.05, 0.10, 0.08, 0.08],
                IRON,
            );
            for s in SIDES {
                m.taper(
                    V(-0.50, 0.345 * s - 0.03, 0.30),
                    V(0.74, 0.06, 0.12),
                    [0.02, 0.06, 0.03 + 0.03 * s, 0.03 - 0.03 * s],
                    HOUSE,
                );
                // Drums along the side keep it afloat.
                m.rod(
                    V(-0.54, 0.41 * s, 0.24),
                    V(0.34, 0.41 * s, 0.24),
                    0.075,
                    OXIDE,
                );
                for x in [-0.40, -0.12, 0.16] {
                    m.rod(
                        V(x, 0.41 * s, 0.24),
                        V(x + 0.04, 0.41 * s, 0.24),
                        0.084,
                        GUNMETAL,
                    );
                }
                m.rod(
                    V(-0.62, 0.17 * s, 0.16),
                    V(-0.68, 0.17 * s, 0.16),
                    0.075,
                    BRASS,
                );
            }
            // Lit portholes along the sides, and a ramp let down behind.
            for s in SIDES {
                for x in [-0.44, -0.28, -0.12, 0.04] {
                    m.rod(V(x, 0.33 * s, 0.43), V(x, 0.362 * s, 0.43), 0.042, EMBER);
                }
            }
            m.slab(V(-0.60, -0.16, 0.22), V(0.03, 0.32, 0.24), PIT);
            m.wedge(V(-0.86, -0.16, 0.07), V(0.28, 0.32, 0.04), 0.0, 0.0, CANVAS);
            // An open hold with the crew's helmets in rows between benches.
            m.slab(V(-0.52, -0.27, 0.480), V(0.48, 0.54, 0.040), GUNMETAL);
            m.slab(V(-0.49, -0.24, 0.485), V(0.42, 0.48, 0.040), PIT);
            for x in [-0.42, -0.28, -0.14] {
                for y in [-0.15, 0.0, 0.13] {
                    m.ball(V(x, y, 0.530), V(0.058, 0.058, 0.060), HOUSE);
                }
            }
            hatch(&mut m, V(0.06, 0.12, 0.488), 0.075, IRON);
            m.taper(
                V(0.40, -0.25, 0.28),
                V(0.10, 0.50, 0.12),
                [0.0, 0.07, 0.03, 0.03],
                GLASS,
            );
            // A boat's prow, plated and blunt, with a rubbing strake.
            m.block(
                (V(0.44, 0.0, 0.24), V(0.86, 0.0, 0.31)),
                (Y, Z),
                (0.35, 0.15),
                (0.07, 0.075),
                IRON,
            );
            for s in SIDES {
                m.rod(
                    V(0.42, 0.355 * s, 0.375),
                    V(0.87, 0.075 * s, 0.385),
                    0.040,
                    HOUSE,
                );
            }
            m.ball(V(0.87, 0.0, 0.33), V(0.06, 0.085, 0.09), RUBBER);
            // A snorkel as tall as a mast bends over the deck.
            limb(
                &mut m,
                &[
                    V(-0.44, 0.20, 0.44),
                    V(-0.44, 0.20, 0.98),
                    V(-0.36, 0.20, 1.06),
                    V(-0.24, 0.20, 1.04),
                ],
                0.055,
                0.055,
                OXIDE,
            );
            m.cone(
                V(-0.26, 0.20, 1.04),
                V(-0.16, 0.20, 1.00),
                0.055,
                0.105,
                HOUSE,
            );
            for z in [0.62, 0.80] {
                m.rod(V(-0.44, 0.20, z), V(-0.44, 0.20, z + 0.04), 0.068, GUNMETAL);
            }
            m.rod(V(0.06, -0.13, 0.48), V(0.06, -0.13, 0.57), 0.085, HOUSE);
            gun(&mut m, V(0.08, -0.13, 0.545), X, 0.28, 0.020);
        }
        "KITUG" => {
            // The patrol boat: a harbour tug with a howitzer.
            hull(&mut m, -0.62, 0.66, 0.24, 0.21, IRON);
            hull(&mut m, -0.63, 0.67, 0.252, 0.06, OXIDE);
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        V(-0.60, 0.245 * s, 0.21),
                        V(0.18, 0.250 * s, 0.21),
                        V(0.48, 0.15 * s, 0.24),
                        V(0.65, 0.0, 0.28),
                    ],
                    0.036,
                    0.034,
                    HOUSE,
                );
                for x in [-0.44, -0.20, 0.04] {
                    ring(&mut m, V(x, 0.26 * s, 0.14), (X, Z), 0.055, 0.024, RUBBER);
                }
            }
            m.taper(
                V(-0.40, -0.16, 0.20),
                V(0.48, 0.32, 0.12),
                [0.0, 0.04, 0.02, 0.02],
                BRICK,
            );
            m.taper(
                V(-0.12, -0.13, 0.32),
                V(0.22, 0.26, 0.16),
                [0.0, 0.03, 0.01, 0.01],
                PLATE,
            );
            m.slab(V(-0.08, -0.14, 0.40), V(0.185, 0.28, 0.05), GLASS);
            m.slab(V(-0.15, -0.16, 0.48), V(0.28, 0.32, 0.025), OXIDE);
            m.rod(V(-0.27, 0.0, 0.30), V(-0.29, 0.0, 0.84), 0.105, IRON);
            m.rod(V(-0.283, 0.0, 0.62), V(-0.287, 0.0, 0.74), 0.113, HOUSE);
            m.rod(V(-0.29, 0.0, 0.835), V(-0.29, 0.0, 0.845), 0.078, PIT);
            m.ball(V(-0.29, 0.0, 0.840), V(0.045, 0.045, 0.012), EMBER);
            m.rod(V(0.30, 0.0, 0.20), V(0.30, 0.0, 0.29), 0.12, GUNMETAL);
            m.taper(
                V(0.20, -0.12, 0.28),
                V(0.22, 0.24, 0.12),
                [0.03, 0.06, 0.03, 0.03],
                HOUSE,
            );
            gun(&mut m, V(0.36, 0.0, 0.34), V(0.97, 0.0, 0.24), 0.34, 0.042);
            m.rod(V(-0.50, 0.0, 0.20), V(-0.50, 0.0, 0.30), 0.07, GUNMETAL);
        }
        "KIDREAD" => {
            // The battleship: a brick of iron, a tower of bridges, three
            // great turrets.
            hull(&mut m, -1.08, 1.12, 0.29, 0.21, IRON);
            hull(&mut m, -1.09, 1.13, 0.302, 0.06, OXIDE);
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        V(-1.06, 0.295 * s, 0.205),
                        V(0.30, 0.300 * s, 0.205),
                        V(0.78, 0.19 * s, 0.23),
                        V(1.11, 0.0, 0.29),
                    ],
                    0.034,
                    0.032,
                    HOUSE,
                );
                // Casemate guns along the waist.
                for x in [-0.42, -0.18, 0.06] {
                    m.ball(V(x, 0.25 * s, 0.25), V(0.065, 0.055, 0.055), STEEL);
                    m.rod(
                        V(x, 0.27 * s, 0.26),
                        V(x + 0.10, 0.40 * s, 0.28),
                        0.020,
                        GUNMETAL,
                    );
                }
            }
            m.slab(
                V(-1.00, -0.25, 0.208),
                V(1.60, 0.50, 0.012),
                soft(0.34, 0.26, 0.18),
            );
            m.taper(
                V(-0.52, -0.21, 0.21),
                V(0.78, 0.42, 0.12),
                [0.03, 0.05, 0.02, 0.02],
                BRICK,
            );
            for s in SIDES {
                // Fire doors of the boiler rooms.
                for x in [-0.36, -0.20, -0.04] {
                    block(&mut m, V(x, 0.202 * s, 0.235), V(0.07, 0.03, 0.055), EMBER);
                }
            }
            // The bridge tower.
            m.taper(
                V(0.00, -0.14, 0.33),
                V(0.24, 0.28, 0.16),
                [0.03, 0.03, 0.02, 0.02],
                IRON,
            );
            m.slab(V(-0.02, -0.17, 0.48), V(0.27, 0.34, 0.03), HOUSE);
            m.taper(
                V(0.03, -0.11, 0.51),
                V(0.17, 0.22, 0.13),
                [0.02, 0.02, 0.01, 0.01],
                STEEL,
            );
            m.slab(V(0.05, -0.12, 0.55), V(0.155, 0.24, 0.045), GLASS);
            m.slab(V(0.02, -0.13, 0.64), V(0.20, 0.26, 0.025), OXIDE);
            m.rod(V(0.10, 0.0, 0.66), V(0.10, 0.0, 0.96), 0.024, GUNMETAL);
            m.slab(V(0.08, -0.13, 0.80), V(0.03, 0.26, 0.025), GUNMETAL);
            m.rod(V(0.10, 0.0, 0.93), V(0.10, 0.0, 0.97), 0.045, STEEL);
            for x in [-0.36, -0.16] {
                m.rod(V(x, 0.0, 0.32), V(x - 0.03, 0.0, 0.70), 0.088, IRON);
                m.rod(
                    V(x - 0.018, 0.0, 0.55),
                    V(x - 0.024, 0.0, 0.63),
                    0.096,
                    HOUSE,
                );
                m.rod(V(x - 0.03, 0.0, 0.695), V(x - 0.03, 0.0, 0.708), 0.070, PIT);
            }
            for (x, d, z) in [(0.42, 1.0, 0.31), (0.74, 1.0, 0.22), (-0.76, -1.0, 0.22)] {
                m.rod(V(x, 0.0, 0.20), V(x, 0.0, z), 0.15, GUNMETAL);
                let front = if d > 0.0 { [0.03, 0.09] } else { [0.09, 0.03] };
                m.taper(
                    V(x - 0.17, -0.16, z),
                    V(0.34, 0.32, 0.12),
                    [front[0], front[1], 0.04, 0.04],
                    if x == 0.42 { STEEL } else { HOUSE },
                );
                for y in [-0.085, 0.0, 0.085] {
                    m.rod(
                        V(x + 0.10 * d, y, z + 0.06),
                        V(x + 0.46 * d, y, z + 0.11),
                        0.029,
                        GUNMETAL,
                    );
                    m.rod(
                        V(x + 0.45 * d, y, z + 0.108),
                        V(x + 0.465 * d, y, z + 0.111),
                        0.018,
                        PIT,
                    );
                }
            }
        }
        "KIBOMB" => {
            // The strike aircraft: a flying boxcar on four engines.
            m.cone(V(-0.10, 0.0, 0.16), V(0.34, 0.0, 0.15), 0.115, 0.115, STEEL);
            m.cone(
                V(-0.10, 0.0, 0.16),
                V(-0.62, 0.0, 0.22),
                0.115,
                0.045,
                STEEL,
            );
            m.ball(V(0.33, 0.0, 0.15), V(0.16, 0.128, 0.128), IRON);
            ring(&mut m, V(0.36, 0.0, 0.15), (Y, Z), 0.120, 0.022, OXIDE);
            // Fire behind the grate of its nose.
            m.rod(V(0.44, 0.0, 0.15), V(0.482, 0.0, 0.15), 0.078, EMBER);
            m.slab(V(0.44, -0.085, 0.138), V(0.055, 0.17, 0.024), GUNMETAL);
            m.slab(V(0.44, -0.012, 0.07), V(0.055, 0.024, 0.16), GUNMETAL);
            m.ball(V(0.20, 0.0, 0.25), V(0.13, 0.065, 0.055), GLASS);
            m.slab(V(-0.30, -0.05, 0.255), V(0.36, 0.10, 0.02), HOUSE);
            // The furnace in its spine: a stack and a glowing belly door.
            m.rod(V(-0.22, 0.0, 0.24), V(-0.30, 0.0, 0.44), 0.052, GUNMETAL);
            m.rod(V(-0.285, 0.0, 0.40), V(-0.305, 0.0, 0.45), 0.064, IRON);
            m.rod(V(-0.303, 0.0, 0.445), V(-0.306, 0.0, 0.456), 0.036, EMBER);
            m.rod(V(-0.12, 0.0, 0.16), V(0.10, 0.0, 0.16), 0.122, BRICK);
            m.rod(V(-0.14, 0.0, 0.16), V(-0.10, 0.0, 0.16), 0.128, OXIDE);
            m.rod(V(0.08, 0.0, 0.16), V(0.12, 0.0, 0.16), 0.128, OXIDE);
            for s in SIDES {
                firebox(&mut m, V(-0.01, 0.112 * s, 0.12), 0.16, 0.08, s);
            }
            for s in SIDES {
                for i in 0..12 {
                    let t = i as f32 / 11.0;
                    let y = 0.09 + 0.56 * t;
                    let front = 0.17 - 0.10 * t;
                    let l = 0.30 - 0.12 * t;
                    m.slab(
                        V(front - l, if s > 0.0 { y } else { -y - 0.054 }, 0.17),
                        V(l, 0.054, 0.060),
                        if t > 0.60 {
                            HOUSE
                        } else if (0.05..0.20).contains(&t) {
                            GUNMETAL
                        } else {
                            IRON
                        },
                    );
                }
                for (y, x) in [(0.24, 0.20), (0.45, 0.14)] {
                    m.cone(
                        V(x - 0.24, y * s, 0.17),
                        V(x, y * s, 0.17),
                        0.060,
                        0.092,
                        PLATE,
                    );
                    m.rod(V(x, y * s, 0.17), V(x + 0.03, y * s, 0.17), 0.055, PIT);
                    m.rod(
                        V(x - 0.255, y * s, 0.17),
                        V(x - 0.23, y * s, 0.17),
                        0.034,
                        EMBER,
                    );
                    m.cone(
                        V(x, y * s, 0.17),
                        V(x + 0.09, y * s, 0.17),
                        0.030,
                        0.008,
                        HOUSE,
                    );
                    m.rod(
                        V(x + 0.055, y * s - 0.10, 0.14),
                        V(x + 0.055, y * s + 0.10, 0.20),
                        0.016,
                        GUNMETAL,
                    );
                }
                m.slab(
                    V(-0.64, if s > 0.0 { 0.02 } else { -0.26 }, 0.22),
                    V(0.16, 0.24, 0.03),
                    STEEL,
                );
                m.wedge(
                    V(-0.68, 0.25 * s - 0.016, 0.15),
                    V(0.20, 0.032, 0.24),
                    0.04,
                    0.0,
                    HOUSE,
                );
                // Bombs on the racks.
                m.cone(
                    V(-0.14, 0.055 * s, 0.03),
                    V(0.12, 0.055 * s, 0.03),
                    0.030,
                    0.055,
                    OXIDE,
                );
                m.ball(V(0.12, 0.055 * s, 0.03), V(0.06, 0.055, 0.055), GUNMETAL);
            }
            m.rod(V(-0.62, 0.0, 0.22), V(-0.72, 0.0, 0.25), 0.030, GUNMETAL);
        }
        "KIGYRO" => {
            // The gunship: a boiler with a rotor and a chin gun.
            m.rod(V(-0.28, 0.0, 0.16), V(0.20, 0.0, 0.16), 0.165, IRON);
            m.ball(V(-0.28, 0.0, 0.16), V(0.07, 0.155, 0.155), IRON);
            // Firebrick about the boiler, between its hoops.
            m.rod(V(-0.24, 0.0, 0.16), V(0.12, 0.0, 0.16), 0.184, BRICK);
            for x in [-0.27, -0.07, 0.13] {
                m.rod(V(x, 0.0, 0.16), V(x + 0.04, 0.0, 0.16), 0.200, GUNMETAL);
            }
            m.taper(
                V(0.18, -0.13, 0.05),
                V(0.22, 0.26, 0.20),
                [0.0, 0.14, 0.05, 0.05],
                GLASS,
            );
            m.taper(
                V(0.14, -0.14, 0.02),
                V(0.26, 0.28, 0.08),
                [0.0, 0.03, 0.02, 0.02],
                HOUSE,
            );
            m.cone(V(-0.22, 0.0, 0.20), V(-0.68, 0.0, 0.26), 0.085, 0.038, IRON);
            m.wedge(V(-0.78, -0.02, 0.24), V(0.18, 0.04, 0.20), 0.05, 0.0, HOUSE);
            m.rod(
                V(-0.70, -0.045, 0.36),
                V(-0.70, 0.03, 0.36),
                0.030,
                GUNMETAL,
            );
            m.rod(V(-0.70, -0.05, 0.24), V(-0.70, -0.05, 0.48), 0.014, FORGED);
            for s in SIDES {
                // Stacks, raked back, and a grate in each flank.
                m.rod(
                    V(-0.18, 0.08 * s, 0.26),
                    V(-0.32, 0.12 * s, 0.48),
                    0.082,
                    GUNMETAL,
                );
                m.rod(
                    V(-0.315, 0.119 * s, 0.472),
                    V(-0.326, 0.122 * s, 0.489),
                    0.052,
                    EMBER,
                );
                firebox(&mut m, V(-0.09, 0.160 * s, 0.13), 0.12, 0.09, s);
                m.slab(
                    V(-0.16, if s > 0.0 { 0.13 } else { -0.37 }, 0.11),
                    V(0.18, 0.24, 0.035),
                    HOUSE,
                );
                m.rod(
                    V(-0.18, 0.29 * s, 0.06),
                    V(0.08, 0.29 * s, 0.06),
                    0.066,
                    GUNMETAL,
                );
                m.rod(
                    V(0.07, 0.29 * s, 0.06),
                    V(0.085, 0.29 * s, 0.06),
                    0.048,
                    PIT,
                );
                m.rod(
                    V(-0.16, 0.15 * s, -0.02),
                    V(0.24, 0.15 * s, -0.02),
                    0.020,
                    GUNMETAL,
                );
                m.rod(
                    V(-0.08, 0.11 * s, 0.06),
                    V(-0.08, 0.15 * s, -0.02),
                    0.016,
                    GUNMETAL,
                );
            }
            gun(
                &mut m,
                V(0.26, 0.0, 0.01),
                V(1.0, 0.0, -0.08).unit(),
                0.32,
                0.028,
            );
            m.rod(V(-0.04, 0.0, 0.26), V(-0.04, 0.0, 0.40), 0.036, GUNMETAL);
            m.rod(V(-0.04, 0.0, 0.38), V(-0.04, 0.0, 0.42), 0.070, FORGED);
            for i in 0..4 {
                let d = V(0.64, 0.0, 0.0).yaw(i as f32 * 1.5708 + 0.5);
                let c = V(-0.04, 0.0, 0.40);
                m.rod(c, c + d + V(0.0, 0.0, 0.03), 0.034, soft(0.16, 0.16, 0.17));
                m.rod(c + d.times(0.90), c + d + V(0.0, 0.0, 0.03), 0.040, HAZARD);
            }
        }
        "KITURR" | "KIFLAKT" => {
            let z = 0.42;
            if id == "KITURR" {
                m.taper(
                    V(-0.24, -0.21, z - 0.03),
                    V(0.46, 0.42, 0.20),
                    [0.05, 0.10, 0.06, 0.06],
                    IRON,
                );
                m.taper(
                    V(-0.19, -0.14, z + 0.165),
                    V(0.28, 0.28, 0.05),
                    [0.02, 0.02, 0.02, 0.02],
                    HOUSE,
                );
                block(
                    &mut m,
                    V(0.20, 0.0, z + 0.02),
                    V(0.10, 0.24, 0.13),
                    GUNMETAL,
                );
                gun(&mut m, V(0.20, 0.0, z + 0.09), X, 0.50, 0.056);
                hatch(&mut m, V(-0.06, 0.05, z + 0.21), 0.065, PLATE);
            } else {
                m.rod(V(0.0, 0.0, z - 0.05), V(0.0, 0.0, z + 0.06), 0.12, GUNMETAL);
                block(&mut m, V(-0.04, 0.0, z + 0.04), V(0.18, 0.18, 0.14), IRON);
                let d = V(0.70, 0.0, 0.714);
                for s in SIDES {
                    m.taper(
                        V(0.02, 0.17 * s - 0.08, z + 0.03),
                        V(0.04, 0.16, 0.20),
                        [0.02, 0.0, 0.02, 0.02],
                        HOUSE,
                    );
                    for y in [0.08, 0.20] {
                        let f = V(-0.10, y * s, z + 0.08);
                        m.rod(f, f + d.times(0.20), 0.045, GUNMETAL);
                        m.rod(f, f + d.times(0.50), 0.023, FORGED.dim(0.75));
                        m.cone(f + d.times(0.45), f + d.times(0.54), 0.028, 0.044, GUNMETAL);
                    }
                }
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

// ---------------------------------------------------------------------------
// The Verdant Choir

/// Jointed legs at the places `at` along the body, both sides: they leave
/// it at `hip`, stand at `foot`, and the hip is `h` high. Neighbours step
/// in turn.
fn legs(at: &[f32], hip: f32, foot: f32, h: f32, r: f32) -> Vec<Section> {
    legs_in(at, hip, foot, h, r, [PATINA, GUNMETAL, COPPER])
}

/// The same with thighs, shins and greaves of the materials given, so that
/// each walker has a colour of its own in a crowd.
fn legs_in(
    at: &[f32],
    hip: f32,
    foot: f32,
    h: f32,
    r: f32,
    [thigh, shin, greave]: [Mat; 3],
) -> Vec<Section> {
    let mut out = Vec::new();
    for s in SIDES {
        for phase in 0..2 {
            let mut m = Model::new();
            for (i, &x) in at.iter().enumerate() {
                if i % 2 != phase {
                    continue;
                }
                let lean = (x - (at[0] + at[at.len() - 1]) / 2.0) * 0.55;
                let a = V(x, hip * s, h);
                let knee = V(x + lean * 0.7, (hip + foot) * 0.55 * s, h * 1.42);
                let toe = V(
                    x + lean * if foot > 0.6 { 1.9 } else { 1.0 },
                    foot * s,
                    0.03,
                );
                // Armoured thigh, brass joints, a bright piston for a shin.
                m.ball(a, V(r * 1.2, r * 1.2, r * 1.2), JOINT);
                m.cone(a, knee, r * 1.12, r * 1.34, thigh);
                if r > 0.08 {
                    m.ball(knee, V(r * 1.36, r * 1.15, r * 1.36), thigh);
                } else {
                    m.rod(
                        knee - V(r * 1.3, 0.0, 0.0),
                        knee + V(r * 1.3, 0.0, 0.0),
                        r * 1.30,
                        JOINT,
                    );
                }
                m.cone(knee, toe, r * 1.34, r * 0.96, shin);
                // A greave on it.
                m.cone(
                    knee + (toe - knee).times(0.22),
                    knee + (toe - knee).times(0.60),
                    r * 1.44,
                    r * 1.26,
                    greave,
                );
                let mid = (knee + toe).times(0.5);
                m.rod(
                    (a + knee).times(0.5) - V(0.0, 0.0, r),
                    mid,
                    r * 0.42,
                    GUNMETAL,
                );
                m.cone(
                    toe - V(0.0, 0.0, 0.03),
                    toe + V(0.0, 0.0, 0.03),
                    r * 1.5,
                    r * 0.8,
                    GUNMETAL,
                );
            }
            let step = if s > 0.0 { phase } else { 1 - phase };
            out.push(Section {
                model: m,
                pivot: V((at[0] + at[at.len() - 1]) / 2.0, hip * s, 0.0),
                swing: 0.16 * s,
                lift: 0.05,
                phase: step as f32 * 0.5,
            });
        }
    }
    out
}

fn walker(m: Model, mut legs: Vec<Section>, turret: Option<Model>) -> Craft {
    legs.push(Section::fixed(m));
    Craft {
        body: legs,
        turret,
        barrel: None,
    }
}

/// A glass tank of acid in brass hoops, from `a` to `b`.
fn tank(m: &mut Model, a: V, b: V, r: f32) {
    let d = b - a;
    let k = (0.030 / d.len()).min(0.2);
    m.rod(a, b, r, SAP);
    for t in [0.0, 0.5 - k / 2.0, 1.0 - k] {
        m.rod(a + d.times(t), a + d.times(t + k), r * 1.18, BRASS);
    }
    for e in [a, b] {
        m.ball(e, V(r * 0.9, r * 0.9, r * 0.9), COPPER);
    }
}

/// A hooded lamp that looks along `d`: a riveted can with a slit of green
/// light, as on a vehicle that drives by night.
fn eye(m: &mut Model, c: V, d: V, r: f32) {
    let at = |k: f32| c + d.times(r * k);
    m.cone(at(-1.2), at(0.5), r * 1.15, r * 1.35, GUNMETAL);
    m.rod(at(0.2), at(0.58), r * 1.45, BRASS);
    m.rod(at(0.5), at(0.62), r * 1.12, PIT);
    let side = V(0.0, r * 0.82, 0.0);
    m.rod(
        at(0.62) - side,
        at(0.62) + side,
        r * 0.44,
        glow(0.40, 0.86, 0.24),
    );
    // The hood keeps the light off the sky.
    m.slab(
        at(0.2) + V(-r * 0.6, -r * 1.4, r * 0.85),
        V(r * 2.0, r * 2.8, r * 0.55),
        PATINA,
    );
}

/// A round ship's lamp: a brass port with a bulging lens.
fn port(m: &mut Model, c: V, d: V, r: f32) {
    let at = |k: f32| c + d.times(r * k);
    m.cone(at(-1.0), at(0.4), r * 1.05, r * 1.30, GUNMETAL);
    m.rod(at(0.2), at(0.50), r * 1.40, BRASS);
    m.ball(at(0.45), V(r * 0.55, r, r), glow(0.40, 0.86, 0.24));
}

/// A tank driver's slit: one bar of light across the brow under an iron lid.
fn visor(m: &mut Model, c: V, half: f32, r: f32) {
    let side = V(0.0, half, 0.0);
    m.rod(
        c - side.times(1.25),
        c + side.times(1.25),
        r * 1.5,
        GUNMETAL,
    );
    let q = c + V(r * 1.15, 0.0, 0.0);
    m.rod(q - side, q + side, r * 0.62, glow(0.40, 0.86, 0.24));
    m.slab(
        c + V(-r, -half * 1.3, r * 1.1),
        V(r * 3.1, half * 2.6, r * 0.7),
        BRASS,
    );
}

fn choir(id: &str) -> Craft {
    let mut m = Model::new();
    match id {
        "VCMOTHER" => {
            // The base that walks: a boiler dome on six legs, crowned by the
            // folded petals of the hall it will open into.
            for s in SIDES {
                cans(&mut m, V(-0.07, 0.41 * s, 0.36));
            }
            m.ball(V(0.0, 0.0, 0.40), V(0.56, 0.42, 0.20), PATINA);
            m.rod(V(0.0, 0.0, 0.30), V(0.0, 0.0, 0.36), 0.40, MOSS);
            m.rod(V(0.0, 0.0, 0.42), V(0.0, 0.0, 0.58), 0.33, MOSS);
            m.rod(V(0.0, 0.0, 0.50), V(0.0, 0.0, 0.55), 0.345, BRASS);
            m.ball(V(0.0, 0.0, 0.60), V(0.25, 0.25, 0.34), COPPER);
            for i in 0..6 {
                let d = X.yaw(i as f32 * 1.0472 + 0.52);
                let c = V(0.0, 0.0, 0.0);
                limb(
                    &mut m,
                    &[
                        c + d.times(0.32) + V(0.0, 0.0, 0.56),
                        c + d.times(0.32) + V(0.0, 0.0, 0.74),
                        c + d.times(0.20) + V(0.0, 0.0, 0.94),
                        c + d.times(0.05) + V(0.0, 0.0, 1.06),
                    ],
                    0.105,
                    0.045,
                    if i % 2 == 0 { HOUSE } else { PATINA },
                );
            }
            m.rod(V(0.0, 0.0, 1.02), V(0.0, 0.0, 1.14), 0.060, BRASS);
            m.ball(V(0.0, 0.0, 1.15), V(0.045, 0.045, 0.045), SAP);
            for s in SIDES {
                tank(
                    &mut m,
                    V(-0.42, 0.30 * s, 0.46),
                    V(-0.12, 0.38 * s, 0.46),
                    0.070,
                );
                eye(&mut m, V(0.55, 0.13 * s, 0.42), V(0.94, 0.0, -0.34), 0.055);
                stack(&mut m, -0.44, 0.13 * s, 0.48, 0.40, 0.042);
            }
            m.taper(
                V(0.36, -0.20, 0.30),
                V(0.24, 0.40, 0.16),
                [0.0, 0.10, 0.06, 0.06],
                HOUSE,
            );
            return walker(m, legs(&[-0.40, 0.0, 0.40], 0.34, 0.66, 0.34, 0.055), None);
        }
        "VCGRAZE" => {
            // The harvester: three copper retorts on six legs, sucking ore
            // through a jointed trunk.
            cans(&mut m, V(0.20, -0.25, 0.22));
            m.taper(
                V(-0.54, -0.24, 0.12),
                V(0.98, 0.48, 0.13),
                [0.06, 0.10, 0.05, 0.05],
                PATINA,
            );
            for s in SIDES {
                m.slab(
                    V(-0.46, 0.235 * s - 0.018, 0.15),
                    V(0.76, 0.036, 0.09),
                    HOUSE,
                );
            }
            for x in [-0.36, -0.08, 0.20] {
                m.ball(V(x, 0.0, 0.33), V(0.145, 0.22, 0.17), COPPER);
                m.rod(V(x, 0.0, 0.45), V(x, 0.0, 0.52), 0.080, BRASS);
                m.rod(V(x, 0.0, 0.51), V(x, 0.0, 0.535), 0.060, ORE);
                ring(&mut m, V(x, 0.0, 0.33), (Y, Z), 0.195, 0.024, HOUSE);
            }
            // Its hopper is open and heaped with ore.
            m.taper(
                V(-0.46, -0.20, 0.44),
                V(0.70, 0.40, 0.12),
                [-0.03, -0.03, -0.03, -0.03],
                HOUSE,
            );
            for (i, x) in [-0.34, -0.20, -0.06, 0.08, 0.17].into_iter().enumerate() {
                let y = [0.05, -0.06, 0.03, -0.04, 0.05][i];
                let z = 0.120 - 0.012 * (i as f32 - 2.0).abs();
                m.boulder(V(x, y, 0.56), V(0.125, 0.150, z), 31 + i as i32, ORE);
            }
            m.taper(
                V(0.32, -0.15, 0.20),
                V(0.18, 0.30, 0.19),
                [0.0, 0.06, 0.04, 0.04],
                MOSS,
            );
            // A painted bonnet over its head, and pads over its hips.
            m.taper(
                V(0.27, -0.21, 0.40),
                V(0.27, 0.42, 0.07),
                [0.0, 0.12, 0.07, 0.07],
                HOUSE,
            );
            port(&mut m, V(0.50, 0.0, 0.30), X, 0.075);
            limb(
                &mut m,
                &[
                    V(0.30, 0.0, 0.42),
                    V(0.52, 0.0, 0.52),
                    V(0.72, 0.0, 0.40),
                    V(0.76, 0.0, 0.08),
                ],
                0.052,
                0.060,
                BRASS,
            );
            m.cone(V(0.76, 0.0, 0.10), V(0.77, 0.0, -0.08), 0.06, 0.175, HOUSE);
            m.rod(V(0.77, 0.0, -0.09), V(0.77, 0.0, -0.06), 0.185, GUNMETAL);
            // It wades through the ore on two pairs of high stilts.
            let m = m.at(V(0.0, 0.0, 0.14));
            return walker(
                m,
                legs_in(
                    &[-0.40, 0.24],
                    0.22,
                    0.56,
                    0.40,
                    0.054,
                    [PATINA, COPPER, GUNMETAL],
                ),
                None,
            );
        }
        "VCBEETLE" => {
            // The scout: a round-backed beetle close to the ground, all shell
            // and horn.
            m.ball(V(-0.12, 0.0, 0.15), V(0.45, 0.250, 0.07), MOSS);
            // Two wing cases with a brass seam between them.
            for s in SIDES {
                m.ball(V(-0.19, 0.085 * s, 0.18), V(0.42, 0.165, 0.135), HOUSE);
                m.ball(V(-0.42, 0.085 * s, 0.18), V(0.20, 0.158, 0.128), HOUSE);
            }
            m.rod(V(-0.52, 0.0, 0.20), V(0.08, 0.0, 0.29), 0.026, GUNMETAL);
            m.rod(V(0.10, 0.0, 0.155), V(0.155, 0.0, 0.155), 0.165, GUNMETAL);
            // A flask of sap glows in its tail.
            tank(&mut m, V(-0.70, 0.0, 0.17), V(-0.54, 0.0, 0.17), 0.075);
            m.ball(V(0.21, 0.0, 0.17), V(0.145, 0.150, 0.105), PATINA);
            visor(&mut m, V(0.325, 0.0, 0.215), 0.105, 0.034);
            for s in SIDES {
                // The jaws.
                limb(
                    &mut m,
                    &[
                        V(0.28, 0.12 * s, 0.13),
                        V(0.42, 0.13 * s, 0.12),
                        V(0.50, 0.05 * s, 0.11),
                    ],
                    0.030,
                    0.014,
                    BONE,
                );
                m.rod(
                    V(-0.52, 0.09 * s, 0.13),
                    V(-0.64, 0.09 * s, 0.15),
                    0.036,
                    COPPER,
                );
            }
            // The gun sits on its shoulders in a ball mount.
            m.ball(V(0.02, 0.0, 0.315), V(0.13, 0.115, 0.085), PATINA);
            m.rod(V(0.02, 0.0, 0.29), V(0.02, 0.0, 0.31), 0.135, GUNMETAL);
            gun(
                &mut m,
                V(0.08, 0.0, 0.345),
                V(0.88, 0.0, 0.365),
                0.32,
                0.046,
            );
            return walker(
                m,
                legs_in(
                    &[-0.40, -0.12, 0.16],
                    0.13,
                    0.50,
                    0.19,
                    0.052,
                    [PATINA, GUNMETAL, GUNMETAL],
                ),
                None,
            );
        }
        "VCBEHEM" => {
            // The main tank, low and broad: a crab under one great shell, with
            // crushing claws and an acid gun.
            m.ball(V(-0.04, 0.0, 0.27), V(0.46, 0.54, 0.10), MOSS);
            ring(
                &mut m,
                V(-0.04, 0.0, 0.29),
                (X.times(0.84), Y),
                0.51,
                0.030,
                BRASS,
            );
            m.ball(V(-0.04, 0.0, 0.32), V(0.43, 0.52, 0.17), MOSS);
            // One broad band of the owner's paint over the back.
            // Slices through the shell, a little proud of it.
            for (x, k) in [(-0.29, 0.80), (0.15, 0.890)] {
                m.ball(V(x, 0.0, 0.325), V(0.105, 0.525 * k, 0.182 * k), HOUSE);
            }
            for s in SIDES {
                port(&mut m, V(0.43, 0.070 * s, 0.35), X, 0.046);
                port(&mut m, V(0.40, 0.185 * s, 0.31), X, 0.034);
                // Arms that end in crushing jaws.
                limb(
                    &mut m,
                    &[
                        V(0.22, 0.44 * s, 0.30),
                        V(0.44, 0.60 * s, 0.34),
                        V(0.60, 0.52 * s, 0.26),
                    ],
                    0.085,
                    0.085,
                    MOSS,
                );
                m.ball(V(0.66, 0.48 * s, 0.25), V(0.19, 0.145, 0.145), HOUSE);
                m.ball(V(0.58, 0.50 * s, 0.25), V(0.14, 0.148, 0.148), MOSS);
                for (y, k) in [(0.59, 0.066), (0.36, 0.052)] {
                    limb(
                        &mut m,
                        &[
                            V(0.74, y * s, 0.25),
                            V(0.92, (y + 0.01) * s, 0.24),
                            V(1.07, 0.46 * s, 0.20),
                        ],
                        k,
                        0.018,
                        BONE,
                    );
                }
            }
            // Bolted plates over the shoulders of its shell.
            for s in SIDES {
                m.taper(
                    V(-0.22, 0.42 * s - 0.09, 0.30),
                    V(0.30, 0.18, 0.12),
                    [0.05, 0.05, 0.03, 0.03],
                    GUNMETAL,
                );
                m.taper(
                    V(0.33, 0.20 * s - 0.08, 0.36),
                    V(0.05, 0.16, 0.08),
                    [0.02, 0.0, 0.0, 0.0],
                    HAZARD,
                );
            }
            let mut t = Model::new();
            t.rod(V(-0.04, 0.0, 0.46), V(-0.04, 0.0, 0.52), 0.21, BRASS);
            t.ball(V(-0.04, 0.0, 0.54), V(0.26, 0.21, 0.15), HOUSE);
            t.rod(V(-0.13, 0.0, 0.54), V(-0.08, 0.0, 0.54), 0.215, BRASS);
            t.rod(V(-0.04, 0.0, 0.67), V(-0.04, 0.0, 0.70), 0.080, BRASS);
            t.ball(V(-0.04, 0.0, 0.70), V(0.055, 0.055, 0.040), SAP);
            t.cone(
                V(0.10, 0.0, 0.57),
                V(0.66, 0.0, 0.60),
                0.100,
                0.075,
                GUNMETAL,
            );
            for x in [0.24, 0.42] {
                t.rod(V(x, 0.0, 0.58), V(x + 0.06, 0.0, 0.58), 0.115, BRASS);
            }
            t.rod(V(0.64, 0.0, 0.60), V(0.78, 0.0, 0.605), 0.105, GUNMETAL);
            t.rod(V(0.775, 0.0, 0.605), V(0.788, 0.0, 0.606), 0.070, SAP);
            return walker(
                m,
                // Four pillars, thick as gun barrels.
                legs_in(
                    &[-0.36, 0.14],
                    0.46,
                    0.76,
                    0.22,
                    0.092,
                    [MOSS, GUNMETAL, JOINT],
                ),
                Some(t),
            );
        }
        "VCTHORN" => {
            // The air watch: a sheaf of harpoons on a four-legged stand.
            m.rod(V(0.0, 0.0, 0.22), V(0.0, 0.0, 0.34), 0.25, PALE);
            m.rod(V(0.0, 0.0, 0.24), V(0.0, 0.0, 0.345), 0.268, HOUSE);
            m.ball(V(0.0, 0.0, 0.22), V(0.20, 0.20, 0.09), COPPER);
            m.taper(
                V(0.14, -0.10, 0.22),
                V(0.20, 0.20, 0.13),
                [0.0, 0.07, 0.03, 0.03],
                MOSS,
            );
            // Painted aprons before and behind slope up to the launcher.
            for q in SIDES {
                m.taper(
                    V(if q > 0.0 { 0.12 } else { -0.38 }, -0.21, 0.27),
                    V(0.26, 0.42, 0.10),
                    [
                        if q > 0.0 { 0.0 } else { 0.16 },
                        if q > 0.0 { 0.16 } else { 0.0 },
                        0.07,
                        0.07,
                    ],
                    HOUSE,
                );
            }
            eye(&mut m, V(0.38, 0.0, 0.27), X, 0.050);
            let mut t = Model::new();
            t.rod(V(0.0, 0.0, 0.33), V(0.0, 0.0, 0.38), 0.17, BRASS);
            // Ribbed blast plates to both sides, a flask of gas behind.
            for s in SIDES {
                t.slab(
                    V(-0.18, 0.225 * s - 0.018, 0.36),
                    V(0.34, 0.036, 0.20),
                    HOUSE,
                );
            }
            tank(&mut t, V(-0.24, -0.15, 0.44), V(-0.24, 0.15, 0.44), 0.065);
            t.taper(
                V(-0.17, -0.21, 0.37),
                V(0.30, 0.42, 0.13),
                [0.03, 0.03, 0.04, 0.04],
                MOSS,
            );
            let d = V(0.46, 0.0, 0.888);
            for i in 0..2 {
                for j in 0..3 {
                    let (u, v) = (2.0 * i as f32 - 1.0, j as f32 - 1.0);
                    let f = V(-0.02 + 0.085 * u, 0.125 * v, 0.44);
                    let d = (d + V(0.07 * u, 0.16 * v, 0.0)).unit();
                    t.rod(f, f + d.times(0.26), 0.060, COPPER);
                    t.rod(f, f + d.times(0.42), 0.030, GUNMETAL);
                    t.cone(f + d.times(0.36), f + d.times(0.64), 0.064, 0.012, BONE);
                    t.ball(f + d.times(0.375), V(0.066, 0.066, 0.030), BRASS);
                }
            }
            return walker(
                m,
                legs_in(
                    &[-0.18, 0.18],
                    0.20,
                    0.44,
                    0.26,
                    0.050,
                    [PATINA, GUNMETAL, PATINA],
                ),
                Some(t),
            );
        }
        "VCSNAIL" => {
            // The siege engine: a coiled still that lobs acid, creeping on a
            // jointed foot of brass and rubber.
            for i in 0..9 {
                let x = -0.60 + 0.15 * i as f32;
                let w = 0.27 - 0.010 * (i as f32 - 3.5).powi(2);
                m.ball(V(x, 0.0, 0.055), V(0.085, w + 0.02, 0.085), BRASS);
                m.ball(V(x + 0.075, 0.0, 0.06), V(0.070, w, 0.095), RUBBER);
            }
            m.taper(
                V(-0.58, -0.23, 0.11),
                V(1.16, 0.46, 0.11),
                [0.06, 0.18, 0.04, 0.04],
                MOSS,
            );
            // The coil: copper pipe wound flat on each side of a drum.
            let c = V(-0.10, 0.0, 0.52);
            m.rod(V(-0.10, -0.30, 0.52), V(-0.10, 0.30, 0.52), 0.33, JOINT);
            // Whorls on the rim show from ahead as well.
            for y in [-0.27f32, -0.17, 0.17, 0.27] {
                let tone = if y.abs() > 0.2 { PATINA } else { COPPER };
                ring(&mut m, V(-0.10, y, 0.52), (X, Z), 0.335, 0.036, tone);
            }
            m.rod(V(-0.10, -0.085, 0.52), V(-0.10, 0.085, 0.52), 0.375, HOUSE);
            for s in SIDES {
                let turn: Vec<V> = (0..34)
                    .map(|i| {
                        let a = i as f32 * 0.46;
                        let r = 0.33 - 0.0088 * i as f32;
                        c + V(r * a.cos(), (0.300 + 0.0062 * i as f32) * s, r * a.sin())
                    })
                    .collect();
                limb(&mut m, &turn[..15], 0.040, 0.038, COPPER.dim(1.12));
                limb(&mut m, &turn[14..], 0.040, 0.034, PATINA.dim(1.15));
                m.rod(
                    V(-0.10, 0.40 * s, 0.52),
                    V(-0.10, 0.56 * s, 0.52),
                    0.050,
                    BRASS,
                );
                m.ball(V(-0.10, 0.56 * s, 0.52), V(0.044, 0.044, 0.044), SAP);
                m.taper(
                    V(-0.26, 0.315 * s - 0.03, 0.20),
                    V(0.32, 0.06, 0.22),
                    [0.10, 0.10, 0.0, 0.0],
                    PATINA,
                );
            }
            // The mortar over its brow.
            let d = V(0.70, 0.0, 0.714);
            let p = |k: f32| V(-0.02, 0.0, 0.66) + d.times(k);
            m.cone(p(0.0), p(0.46), 0.140, 0.165, GUNMETAL);
            m.rod(p(0.20), p(0.27), 0.160, BRASS);
            // Its recoil cylinders and a heavy banded muzzle.
            for s in SIDES {
                let q = |k: f32| p(k) + V(0.0, 0.150 * s, 0.0);
                m.rod(q(0.06), q(0.40), 0.036, BRONZE);
            }
            m.rod(p(0.42), p(0.64), 0.210, GUNMETAL);
            m.rod(p(0.46), p(0.54), 0.225, HOUSE);
            m.rod(p(0.630), p(0.644), 0.170, PIT);
            m.rod(p(0.635), p(0.648), 0.085, SAP);
            // The driver's hood with its lamps on stalks.
            m.ball(V(0.46, 0.0, 0.24), V(0.17, 0.16, 0.13), PATINA);
            m.taper(
                V(0.40, -0.12, 0.30),
                V(0.18, 0.24, 0.05),
                [0.04, 0.04, 0.03, 0.03],
                HOUSE,
            );
            for s in SIDES {
                m.rod(
                    V(0.48, 0.09 * s, 0.32),
                    V(0.57, 0.17 * s, 0.40),
                    0.022,
                    BRASS,
                );
                port(&mut m, V(0.58, 0.17 * s, 0.41), X, 0.056);
            }
            tank(&mut m, V(-0.52, -0.13, 0.30), V(-0.52, 0.13, 0.30), 0.080);
            kit(&mut m, V(-0.48, 0.0, 0.36), 0.9);
            for s in SIDES {
                m.taper(
                    V(0.10, 0.23 * s - 0.02, 0.10),
                    V(0.34, 0.04, 0.13),
                    [0.04, 0.04, 0.0, 0.0],
                    HAZARD,
                );
            }
        }
        "VCLOUSE" => {
            // The carrier: an armoured train of five hoops on many feet.
            for i in 0..5 {
                let x = -0.46 + 0.215 * i as f32;
                let k = 1.0 - 0.05 * (i as f32 - 2.0).abs();
                m.rod(
                    V(x, 0.0, 0.22),
                    V(x + 0.17, 0.0, 0.22),
                    0.255 * k,
                    if i % 2 == 0 { MOSS } else { PATINA },
                );
                // A saddle of plate in the owner's paint on every hoop.
                m.taper(
                    V(x - 0.01, -0.185 * k, 0.395 * k),
                    V(0.165, 0.370 * k, 0.10),
                    [0.01, 0.01, 0.08, 0.08],
                    HOUSE,
                );
                m.rod(
                    V(x + 0.155, 0.0, 0.22),
                    V(x + 0.185, 0.0, 0.22),
                    0.275 * k,
                    BRASS,
                );
                m.rod(
                    V(x + 0.17, 0.0, 0.22),
                    V(x + 0.22, 0.0, 0.22),
                    0.22 * k,
                    PIT,
                );
                for s in SIDES {
                    let y = 0.250 * k * s;
                    m.rod(
                        V(x + 0.08, y, 0.26),
                        V(x + 0.08, y + 0.018 * s, 0.26),
                        0.052,
                        BRASS,
                    );
                    m.rod(
                        V(x + 0.08, y, 0.26),
                        V(x + 0.08, y + 0.024 * s, 0.26),
                        0.034,
                        SAP,
                    );
                }
            }
            m.ball(V(0.62, 0.0, 0.21), V(0.15, 0.21, 0.19), PATINA);
            m.taper(
                V(0.60, -0.17, 0.27),
                V(0.16, 0.34, 0.07),
                [0.0, 0.08, 0.05, 0.05],
                HOUSE,
            );
            port(&mut m, V(0.72, 0.0, 0.24), X, 0.085);
            for s in SIDES {
                m.rod(
                    V(-0.40, 0.09 * s, 0.44),
                    V(-0.48, 0.09 * s, 0.60),
                    0.030,
                    COPPER,
                );
            }
            m.taper(
                V(0.72, -0.18, 0.06),
                V(0.06, 0.36, 0.09),
                [0.0, 0.02, 0.03, 0.03],
                HAZARD,
            );
            // The door astern.
            m.rod(V(-0.50, 0.0, 0.22), V(-0.45, 0.0, 0.22), 0.19, GUNMETAL);
            // It stands open: a lit hold over a ribbed brass ramp let down behind.
            m.rod(
                V(-0.515, 0.0, 0.25),
                V(-0.49, 0.0, 0.25),
                0.135,
                SAP.dim(0.7),
            );
            m.block(
                (V(-0.50, 0.0, 0.12), V(-0.80, 0.0, 0.0)),
                (Y, V(-0.37, 0.0, 0.93)),
                (0.19, 0.022),
                (0.17, 0.020),
                BRASS.with(Pattern::Ribs(0.07)),
            );
            // A gunner's cupola rides on its shoulders.
            m.rod(V(0.36, 0.0, 0.42), V(0.36, 0.0, 0.54), 0.115, GUNMETAL);
            m.ball(V(0.36, 0.0, 0.54), V(0.105, 0.105, 0.07), MOSS);
            for s in SIDES {
                m.rod(
                    V(0.42, 0.05 * s, 0.55),
                    V(0.72, 0.05 * s, 0.60),
                    0.026,
                    GUNMETAL,
                );
            }
            return walker(
                m,
                legs_in(
                    &[-0.38, -0.17, 0.05, 0.26, 0.48],
                    0.20,
                    0.38,
                    0.15,
                    0.046,
                    [GUNMETAL, BRASS, GUNMETAL],
                ),
                None,
            );
        }
        "VCEEL" => {
            // The patrol boat: a thin jointed eel that swims in bends, with
            // a comb of fins along its back and an arc between its horns.
            let bend = |x: f32| {
                V(
                    x,
                    0.20 * (x * 5.0).sin() * (0.62 - 0.70 * x).clamp(0.0, 0.90),
                    0.06 + 0.10 * (x - 0.10).max(0.0),
                )
            };
            for i in 0..11 {
                let x = -1.10 + 0.162 * i as f32;
                let r = 0.084 + 0.0110 * i as f32;
                let (p, q) = (bend(x), bend(x + 0.162));
                m.cone(
                    p,
                    q,
                    r,
                    r + 0.012,
                    if (3..9).contains(&i) { HOUSE } else { PATINA },
                );
                if i % 3 == 1 {
                    m.ball(p, V(0.024 + r * 0.34, r * 1.16, r * 1.16), GUNMETAL);
                }
                if i > 0 {
                    // The comb of fins.
                    let up = V(0.0, 0.0, r * 0.8);
                    m.wedge(
                        p + up + V(-0.02, -0.018, 0.0),
                        V(0.150, 0.036, 0.07 + 0.09 * (i as f32 * 0.29).sin()),
                        0.03,
                        0.0,
                        PATINA,
                    );
                }
            }
            // A flat fluke astern.
            let t = bend(-1.12);
            m.taper(
                t + V(-0.18, -0.20, -0.01),
                V(0.24, 0.40, 0.040),
                [0.0, 0.16, 0.10, 0.10],
                PATINA,
            );
            let c = bend(0.72);
            m.ball(c + V(0.02, 0.0, 0.04), V(0.24, 0.225, 0.165), PATINA);
            m.rod(
                c + V(-0.13, 0.0, 0.02),
                c + V(-0.06, 0.0, 0.02),
                0.160,
                BRASS,
            );
            // A bridge behind the brow, and a bow wave.
            m.taper(
                c + V(-0.20, -0.105, 0.10),
                V(0.24, 0.21, 0.20),
                [0.05, 0.07, 0.03, 0.03],
                COPPER,
            );
            m.slab(c + V(-0.015, -0.08, 0.20), V(0.03, 0.16, 0.05), GLASS);
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        c + V(0.26, 0.03 * s, -0.10),
                        c + V(0.10, 0.24 * s, -0.11),
                        c + V(-0.16, 0.33 * s, -0.12),
                    ],
                    0.045,
                    0.020,
                    FOAM,
                );
            }
            for s in SIDES {
                eye(&mut m, c + V(0.195, 0.125 * s, 0.09), X, 0.064);
                // Copper horns bow outward to the arc between their tips.
                limb(
                    &mut m,
                    &[
                        c + V(-0.05, 0.11 * s, 0.10),
                        c + V(-0.02, 0.33 * s, 0.26),
                        c + V(0.04, 0.30 * s, 0.46),
                        c + V(0.08, 0.13 * s, 0.57),
                    ],
                    0.062,
                    0.044,
                    COPPER,
                );
                m.ball(c + V(0.08, 0.110 * s, 0.57), V(0.052, 0.052, 0.052), BRASS);
            }
            m.ball(c + V(0.08, 0.0, 0.57), V(0.085, 0.085, 0.085), SAP);
        }
        "VCKRAKEN" => {
            // The heavy ship: a bathysphere behind six grappling arms.
            m.ball(V(-0.30, 0.0, 0.14), V(0.62, 0.30, 0.24), PATINA);
            m.ball(V(0.28, 0.0, 0.18), V(0.30, 0.30, 0.27), COPPER);
            for x in [-0.58_f32, -0.24, 0.10] {
                let k = 0.30 * (1.0 - ((x + 0.30) / 0.75).powi(2)).max(0.2).sqrt();
                ring(
                    &mut m,
                    V(x, 0.0, 0.14),
                    (Y, V(0.0, 0.0, 0.82)),
                    k + 0.012,
                    0.028,
                    BRASS,
                );
            }
            m.taper(
                V(-0.62, -0.13, 0.34),
                V(0.62, 0.26, 0.10),
                [0.12, 0.05, 0.05, 0.05],
                HOUSE,
            );
            m.taper(
                V(-0.36, -0.11, 0.40),
                V(0.34, 0.22, 0.44),
                [0.04, 0.06, 0.03, 0.03],
                MOSS,
            );
            m.slab(V(-0.33, -0.10, 0.80), V(0.27, 0.20, 0.035), BRASS);
            m.rod(V(-0.26, 0.0, 0.62), V(-0.26, 0.0, 0.70), 0.165, HOUSE);
            for s in SIDES {
                eye(&mut m, V(-0.05, 0.05 * s, 0.75), X, 0.036);
            }
            m.rod(V(-0.24, 0.03, 0.82), V(-0.24, 0.03, 1.08), 0.020, GUNMETAL);
            // It shoulders the water aside.
            for s in SIDES {
                let wave = [
                    V(0.62, 0.02 * s, -0.02),
                    V(0.40, 0.36 * s, -0.03),
                    V(-0.05, 0.50 * s, -0.04),
                    V(-0.60, 0.44 * s, -0.05),
                ];
                limb(&mut m, &wave, 0.055, 0.022, FOAM);
            }
            // The great window.
            ring(
                &mut m,
                V(0.50, 0.0, 0.24),
                (Y, V(-0.34, 0.0, 0.94)),
                0.155,
                0.040,
                BRASS,
            );
            m.ball(V(0.48, 0.0, 0.235), V(0.10, 0.145, 0.145), SAP);
            for s in SIDES {
                // Vats of acid ride on the flanks.
                tank(
                    &mut m,
                    V(-0.62, 0.225 * s, 0.30),
                    V(-0.06, 0.225 * s, 0.30),
                    0.085,
                );
                m.taper(
                    V(-0.88, 0.22 * s - 0.12, 0.10),
                    V(0.28, 0.24, 0.035),
                    [0.10, 0.02, 0.0, 0.0],
                    HOUSE,
                );
                for (y, z, out) in [(0.10, 0.02, 0.05), (0.22, 0.08, 0.14), (0.28, 0.19, 0.24)] {
                    let line = [
                        V(0.36, y * s, z),
                        V(0.62, (y + out * 0.5) * s, z + 0.14),
                        V(0.86, (y + out * 0.8) * s, z + 0.06),
                        V(1.08, (y + out * 0.15) * s, z * 0.6 + 0.06),
                    ];
                    limb(&mut m, &line, 0.076, 0.036, PATINA);
                    for p in &line[1..3] {
                        m.ball(*p, V(0.074, 0.074, 0.074), COPPER);
                    }
                    m.cone(
                        line[3],
                        line[3] + V(0.10, -0.05 * s, 0.03),
                        0.036,
                        0.006,
                        BRONZE,
                    );
                }
            }
            m.wedge(
                V(-1.04, -0.025, 0.04),
                V(0.30, 0.05, 0.56),
                0.10,
                0.0,
                HOUSE,
            );
        }
        "VCMOTH" => {
            // The bomber: ribbed wings of oiled canvas on a copper body.
            m.cone(
                V(-0.10, 0.0, 0.16),
                V(0.30, 0.0, 0.16),
                0.100,
                0.085,
                PATINA,
            );
            m.cone(
                V(-0.10, 0.0, 0.16),
                V(-0.52, 0.0, 0.14),
                0.100,
                0.040,
                COPPER,
            );
            m.ball(V(0.34, 0.0, 0.16), V(0.13, 0.10, 0.09), MOSS);
            for s in SIDES {
                // Guns in its cheeks, brass at its wingtips.
                m.rod(
                    V(0.36, 0.085 * s, 0.12),
                    V(0.60, 0.085 * s, 0.11),
                    0.024,
                    GUNMETAL,
                );
                m.slab(
                    V(-0.20, 0.665 * s - 0.03, 0.265),
                    V(0.26, 0.06, 0.045),
                    BRASS,
                );
            }
            for x in [-0.36, -0.22, -0.08] {
                m.rod(V(x, 0.0, 0.155), V(x + 0.03, 0.0, 0.155), 0.105, BRASS);
            }
            for s in SIDES {
                port(
                    &mut m,
                    V(0.40, 0.075 * s, 0.19),
                    V(0.80, 0.60 * s, 0.0),
                    0.056,
                );
                // Wing: two broad plates, the owner's between dark ones, on
                // a single brass spar.
                let root = V(0.20, 0.07 * s, 0.21);
                for i in 0..14 {
                    let t = i as f32 / 13.0;
                    let y = 0.07 + 0.60 * t;
                    let front = 0.27 - 0.20 * t * t;
                    let back = -0.36 - 0.06 * (t * std::f32::consts::PI).sin() + 0.16 * t * t;
                    let z = 0.20 + 0.07 * t;
                    m.slab(
                        V(back, if s > 0.0 { y } else { -y - 0.048 }, z),
                        V(front - back, 0.048, 0.034),
                        if (0.42..0.86).contains(&t) {
                            HOUSE
                        } else {
                            PATINA
                        },
                    );
                }
                m.rod(root, V(0.08, 0.69 * s, 0.285), 0.036, PALE);
                jet(
                    &mut m,
                    V(-0.06, 0.13 * s, 0.10),
                    V(-0.36, 0.15 * s, 0.10),
                    0.058,
                    SAP,
                );
                // Flasks of acid under each wing.
                tank(
                    &mut m,
                    V(-0.10, 0.30 * s, 0.13),
                    V(0.10, 0.30 * s, 0.13),
                    0.046,
                );
                limb(
                    &mut m,
                    &[V(0.40, 0.03 * s, 0.22), V(0.54, 0.12 * s, 0.32)],
                    0.016,
                    0.010,
                    BRASS,
                );
            }
            m.wedge(
                V(-0.60, -0.015, 0.14),
                V(0.20, 0.03, 0.17),
                0.05,
                0.0,
                HOUSE,
            );
        }
        "VCWASP" => {
            // The gunship: two pairs of whirring blades, a nozzle gun and a
            // barrel of acid for a tail.
            m.ball(V(0.0, 0.0, 0.18), V(0.20, 0.13, 0.13), PATINA);
            m.ball(V(0.20, 0.0, 0.18), V(0.13, 0.115, 0.105), GLASS);
            ring(&mut m, V(0.14, 0.0, 0.18), (Y, Z), 0.115, 0.022, BRASS);
            m.taper(
                V(-0.18, -0.11, 0.24),
                V(0.32, 0.22, 0.10),
                [0.03, 0.03, 0.03, 0.03],
                HOUSE,
            );
            m.cone(V(-0.16, 0.0, 0.18), V(-0.50, 0.0, 0.08), 0.085, 0.105, SAP);
            for k in [0.0, 0.46, 0.92] {
                let p = |k: f32| V(-0.16 - 0.34 * k, 0.0, 0.18 - 0.10 * k);
                m.rod(p(k), p(k + 0.26), 0.100 + 0.020 * k, COPPER);
            }
            m.cone(
                V(-0.52, 0.0, 0.075),
                V(-0.68, 0.0, 0.03),
                0.080,
                0.010,
                COPPER,
            );
            for s in SIDES {
                m.rod(
                    V(-0.02, 0.05 * s, 0.30),
                    V(-0.04, 0.18 * s, 0.36),
                    0.032,
                    BRASS,
                );
                for (x, y) in [(0.20, 0.62), (-0.30, 0.58)] {
                    let hub = V(-0.04, 0.18 * s, 0.36);
                    let tip = V(x, y * s, 0.40);
                    let d = (tip - hub).unit();
                    let side = Z.cross(d);
                    for k in 0..4 {
                        let o = side.times(0.030 * (k as f32 - 1.5));
                        m.rod(hub + d.times(0.10) + o, tip + o.times(1.4), 0.020, PATINA);
                    }
                    m.rod(hub, tip, 0.026, GUNMETAL);
                    m.rod(hub + d.times(0.34), tip, 0.036, HOUSE);
                }
                gun(&mut m, V(0.02, 0.12 * s, 0.05), X, 0.44, 0.024);
                m.ball(V(0.0, 0.12 * s, 0.06), V(0.10, 0.055, 0.055), MOSS);
                limb(
                    &mut m,
                    &[
                        V(-0.02, 0.09 * s, 0.10),
                        V(-0.06, 0.22 * s, 0.02),
                        V(-0.12, 0.20 * s, -0.10),
                    ],
                    0.022,
                    0.014,
                    GUNMETAL,
                );
            }
        }
        "VCTURR" | "VCFLAKT" => {
            let z = 0.42;
            if id == "VCTURR" {
                m.ball(V(0.0, 0.0, z + 0.07), V(0.21, 0.19, 0.14), PATINA);
                m.taper(
                    V(-0.15, -0.12, z + 0.13),
                    V(0.24, 0.24, 0.09),
                    [0.05, 0.05, 0.05, 0.05],
                    HOUSE,
                );
                for s in SIDES {
                    tank(
                        &mut m,
                        V(-0.16, 0.19 * s, z + 0.07),
                        V(0.08, 0.19 * s, z + 0.07),
                        0.050,
                    );
                }
                m.cone(
                    V(0.10, 0.0, z + 0.08),
                    V(0.48, 0.0, z + 0.10),
                    0.075,
                    0.055,
                    GUNMETAL,
                );
                for x in [0.20, 0.32] {
                    m.rod(
                        V(x, 0.0, z + 0.09),
                        V(x + 0.045, 0.0, z + 0.09),
                        0.088,
                        BRASS,
                    );
                }
                m.cone(
                    V(0.46, 0.0, z + 0.10),
                    V(0.56, 0.0, z + 0.10),
                    0.06,
                    0.095,
                    HOUSE,
                );
                m.rod(V(0.555, 0.0, z + 0.10), V(0.572, 0.0, z + 0.10), 0.066, SAP);
            } else {
                m.rod(V(0.0, 0.0, z - 0.03), V(0.0, 0.0, z + 0.05), 0.15, BRASS);
                m.taper(
                    V(-0.13, -0.15, z + 0.04),
                    V(0.24, 0.30, 0.12),
                    [0.03, 0.03, 0.04, 0.04],
                    HOUSE,
                );
                for i in 0..7 {
                    let d = V(0.10, 0.0, 0.0).yaw(i as f32 * 1.0472);
                    let d = if i == 6 { V(0.0, 0.0, 0.0) } else { d };
                    let f = V(d.0, d.1, z + 0.12);
                    let a = V(0.42 + 1.1 * d.0, 1.4 * d.1, 0.90).unit();
                    m.rod(f, f + a.times(0.20), 0.036, GUNMETAL);
                    m.rod(f, f + a.times(0.32), 0.016, BRASS);
                    m.cone(f + a.times(0.31), f + a.times(0.43), 0.036, 0.004, BRONZE);
                    m.ball(f + a.times(0.30), V(0.024, 0.024, 0.024), SAP);
                }
            }
        }
        _ => panic!("no craft {id}"),
    }
    single(m)
}

// ---------------------------------------------------------------------------

/// The unaligned traffic of the maps.
fn stray(id: &str) -> Craft {
    let mut m = Model::new();
    let wheel = |m: &mut Model, x: f32, y: f32, r: f32| {
        let s = y.signum();
        m.rod(V(x, y - 0.05 * s, r), V(x, y, r), r, RUBBER);
        m.rod(
            V(x, y - 0.01 * s, r),
            V(x, y + 0.010 * s, r),
            r * 0.5,
            CHROME.dim(0.8),
        );
    };
    match id {
        "CVCAR" => {
            // A finned saloon with too much chrome.
            let body = mat(0.40, 0.33, 0.19).metal(0.35);
            let roof = mat(0.50, 0.46, 0.36);
            for s in SIDES {
                wheel(&mut m, -0.22, 0.165 * s, 0.070);
                wheel(&mut m, 0.23, 0.165 * s, 0.070);
                m.wedge(
                    V(-0.40, 0.145 * s - 0.014, 0.15),
                    V(0.24, 0.028, 0.09),
                    0.08,
                    0.0,
                    body,
                );
                m.slab(
                    V(-0.40, 0.165 * s - 0.006, 0.115),
                    V(0.78, 0.012, 0.018),
                    CHROME,
                );
                m.ball(V(0.385, 0.115 * s, 0.135), V(0.018, 0.026, 0.026), LAMP);
            }
            m.slab(V(-0.40, -0.165, 0.07), V(0.78, 0.33, 0.10), body);
            m.taper(
                V(-0.17, -0.135, 0.17),
                V(0.30, 0.27, 0.10),
                [0.05, 0.08, 0.025, 0.025],
                GLASS,
            );
            m.slab(V(-0.11, -0.115, 0.262), V(0.165, 0.23, 0.018), roof);
            m.slab(V(0.37, -0.16, 0.065), V(0.03, 0.32, 0.035), CHROME);
        }
        "CVLORRY" => {
            // A canvas-topped lorry on six wheels.
            let cab = mat(0.24, 0.33, 0.38);
            for s in SIDES {
                for x in [-0.38, -0.19, 0.34] {
                    wheel(&mut m, x, 0.185 * s, 0.085);
                }
                m.ball(V(0.505, 0.125 * s, 0.175), V(0.018, 0.028, 0.028), LAMP);
            }
            m.slab(V(-0.52, -0.13, 0.09), V(1.02, 0.26, 0.05), GUNMETAL);
            m.slab(
                V(-0.52, -0.19, 0.15),
                V(0.70, 0.38, 0.06),
                soft(0.36, 0.26, 0.17),
            );
            m.slab(V(-0.50, -0.175, 0.20), V(0.66, 0.35, 0.10), CANVAS);
            m.rod(V(-0.50, 0.0, 0.28), V(0.16, 0.0, 0.28), 0.175, CANVAS);
            m.slab(V(0.22, -0.17, 0.13), V(0.28, 0.34, 0.12), cab);
            m.slab(V(0.22, -0.155, 0.24), V(0.18, 0.31, 0.14), cab);
            m.slab(V(0.29, -0.16, 0.27), V(0.115, 0.32, 0.08), GLASS);
            m.slab(V(0.49, -0.09, 0.14), V(0.025, 0.18, 0.08), CHROME);
        }
        _ => panic!("no craft {id}"),
    }
    // Big enough for the people who stand beside them.
    single(m.scale(1.30))
}
