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
use crate::voxels::{Craft, Footprint, Section};

const X: V = V(1.0, 0.0, 0.0);
const Y: V = V(0.0, 1.0, 0.0);
const Z: V = V(0.0, 0.0, 1.0);

/// Gloss paint in the owner's colour, in riveted plates.
const HOUSE: Mat = PAINT.with(Pattern::Hull(0.51));
/// Black openings.
const PIT: Mat = soft(0.05, 0.05, 0.06);
const RUBBER: Mat = soft(0.10, 0.10, 0.11);
const GUNMETAL: Mat = mat(0.22, 0.23, 0.25).metal(0.8);
/// Oiled gun barrels of the Combine, browner than the Compact's.
const BARREL: Mat = mat(0.262, 0.240, 0.222).metal(1.0);
/// The Choir's machines stand on dark legs under lighter bodies.
const LIMB: Mat = mat(0.225, 0.220, 0.180).metal(0.95);
const CHROME: Mat = mat(0.424, 0.453, 0.49).metal(0.92);
/// Ceramic leading edges, hatches and recognition bands.
const IVORY: Mat = mat(0.72, 0.71, 0.64).metal(0.34);
const ENAMEL: Mat = mat(0.473, 0.522, 0.576).metal(0.44);
const TREAD: Mat = mat(0.38, 0.355, 0.33).with(Pattern::Ribs(0.085));

const GREY: Mat = mat(0.302, 0.351, 0.414)
    .with(Pattern::Hull(0.52))
    .metal(0.65);
const SLATE: Mat = mat(0.195, 0.225, 0.265).with(Pattern::Hull(0.36));
const GLASS: Mat = mat(0.07, 0.18, 0.27).metal(0.88);
const SKY: Mat = mat(0.26, 0.49, 0.63).metal(0.72);
const CYAN: Mat = glow(0.35, 1.0, 0.95);
/// Where that light falls off.
const SPILL: Mat = soft(0.07, 0.25, 0.29);

const IRON: Mat = mat(0.31, 0.295, 0.262)
    .with(Pattern::Hull(0.38))
    .metal(0.95);
/// Blackened boiler plate, beside all the rust.
const STEEL: Mat = mat(0.31, 0.28, 0.255).with(Pattern::Hull(0.46)).metal(0.9);
const PLATE: Mat = mat(0.36, 0.338, 0.31).with(Pattern::Hull(0.30)).metal(0.9);
/// The Combine's bright work is oily iron, the Choir's a greenish bronze.
const FORGED: Mat = mat(0.44, 0.415, 0.38).metal(0.88);
const BRONZE: Mat = mat(0.29, 0.29, 0.20).metal(0.9);
/// Firebrick about a boiler.
const BRICK: Mat = soft(0.50, 0.24, 0.15).with(Pattern::Bricks(0.075));
const OXIDE: Mat = mat(0.445, 0.275, 0.155)
    .with(Pattern::Hull(0.30))
    .metal(0.25);
const CANVAS: Mat = soft(0.40, 0.35, 0.24).with(Pattern::Ribs(0.15));
const EMBER: Mat = glow(1.0, 0.38, 0.08);
const LAMP: Mat = glow(1.0, 0.97, 0.55);
const HAZARD: Mat = mat(0.72, 0.52, 0.12).with(Pattern::Hazard(0.13));

const PATINA: Mat = mat(0.188, 0.316, 0.288)
    .with(Pattern::Hull(0.34))
    .metal(0.65);
const MOSS: Mat = mat(0.141, 0.224, 0.199)
    .with(Pattern::Hull(0.30))
    .metal(0.60);
const BRASS: Mat = mat(0.368, 0.303, 0.218).metal(0.55);
/// Oiled brass of the joints, darker than the plates they carry.
const JOINT: Mat = mat(0.21, 0.18, 0.135).metal(0.7);
/// Ground steel, for points.
const BONE: Mat = mat(0.482, 0.47, 0.413).metal(0.42);
/// Bare zinc, for the machines that look at the sky.
const PALE: Mat = mat(0.47, 0.48, 0.41).with(Pattern::Hull(0.30)).metal(0.7);
const COPPER: Mat = mat(0.318, 0.198, 0.125).metal(0.76);
const SAP: Mat = glow(0.45, 1.0, 0.30);

const ORE: Mat = mat(0.59, 0.415, 0.10)
    .metal(0.45)
    .with(Pattern::Mottle(0.06));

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
    c.turret_offset = turret_offset(id);
    c.footprint = match id {
        "MEBARGE" | "KICRATE" | "VCLOUSE" => Footprint::Skirt,
        _ if crate::rules::naval(id) => Footprint::Waterline,
        _ => Footprint::Body,
    };
    // A tactical number or badge, where there is a deck for it.
    let place = IDS.iter().position(|i| *i == id).unwrap_or(0);
    let mark = match &id[..2] {
        // Skip narrow decks, and the Thumper where the highest flat
        // surface is the inside of the mortar.
        _ if matches!(
            id,
            "MESKIFF" | "MESWIFT" | "MEKITE" | "KIBOMB" | "KIGYRO" | "KIRIVET" | "KITHUMP"
        ) =>
        {
            None
        }
        "ME" => Some(Mark::digit(3 + 7 * place)),
        "KI" => Some(Mark::digit(5 + 3 * place)),
        "VC" => Some(Mark::eye()),
        _ => None,
    };
    // On a walker the legs come first. Put the badge on the fixed body.
    let deck = c
        .body
        .iter_mut()
        .find(|part| part.swing == 0.0 && part.lift == 0.0);
    if let (Some(mark), Some(hull)) = (mark, deck) {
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
        "MELENS" | "MEBARGE" | "MEKEEL" => 1.09,
        "MESPIRE" | "MESKIFF" => 1.03,
        "VCTHORN" | "VCBEHEM" => 0.97,
        "VCBEETLE" | "VCLOUSE" => 1.05,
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
        "VCBEETLE" => 1.15,
        "MEVIGIL" | "KIRATTLE" | "VCTHORN" | "MEKITE" | "KIGYRO" | "VCWASP" => 1.20,
        "MELENS" | "KITHUMP" | "VCSNAIL" | "MEGLEAN" | "KIHAUL" | "VCGRAZE" => 1.12,
        "MESWIFT" | "KIBOMB" => 1.26,
        "VCMOTH" | "KITUG" => 1.15,
        // A patrol boat is two thirds of its fleet's cruiser.
        "MEKEEL" => 0.96,
        "MESPIRE" => 1.20,
        "MEHALO" | "KIANVIL" | "MEFOUND" | "KIWORKS" | "VCMOTHER" => 1.10,
        "KIDREAD" => 1.12,
        "VCEEL" => 0.94,
        "VCKRAKEN" => 1.18,
        _ => 1.0,
    })
}

/// The pivot on the finished hull in leptons. For the stationary
/// emitters this is the foot of the mast or the centre of the horns.
/// The engine adds this displacement in the body's frame, before the
/// turret turns, for both the voxel and the fire point.
// spec: S-0313 claims 1, 11, S-0105 claim 3
pub fn turret_offset(id: &str) -> i32 {
    match id {
        "MEVIGIL" => -31,
        "MELENS" => 34,
        "MEKEEL" => 84,
        "MESPIRE" => -37,
        "KIRIVET" => -87,
        "KIRATTLE" => -61,
        "KITUG" => 88,
        "KIDREAD" => 212,
        "VCBEETLE" => 16,
        "VCEEL" => 193,
        "VCKRAKEN" => -59,
        _ => 0,
    }
}

/// Assemble a gun post for a still picture. The pedestal starts at the
/// top corner of the cell and the turntable sits over its centre.
// spec: S-0105 (turret anchor), S-0313 claim 8
pub(crate) fn mount_gun(base: &mut Model, id: &str, bearing: f32) {
    let gun = craft(id).whole().yaw(bearing);
    let deck = base.bounds().map_or(0.0, |b| b.1.2);
    let foot = gun.bounds().map_or(0.0, |b| b.0.2);
    base.add(&gun.at(V(0.5, 0.5, deck - foot - 0.05)));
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

/// One side's mobile units in role order. The unnamed models at the
/// end of the list are emplacements for buildings.
pub fn fleet(prefix: &str) -> impl Iterator<Item = &'static str> + '_ {
    IDS.into_iter()
        .filter(move |id| id.starts_with(prefix) && crate::rules::name_of(id) != "?")
}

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
        ..Craft::default()
    }
}

/// A box given by its middle, seen from above, and its foot.
fn block(m: &mut Model, c: V, size: V, tone: Mat) {
    m.slab(V(c.0 - size.0 / 2.0, c.1 - size.1 / 2.0, c.2), size, tone);
}

/// An armoured panel on a shadowed backing. The short slope around its
/// edge catches the light even when the broad face points away from it.
fn armour(m: &mut Model, c: V, size: V, paint: Mat) {
    let lip = (size.0.min(size.1) * 0.18).min(0.043);
    block(m, c, V(size.0, size.1, size.2 * 0.45), GUNMETAL);
    m.wedge(
        c + V(-size.0 / 2.0, -size.1 / 2.0, size.2 * 0.4),
        V(size.0, size.1, size.2 * 0.6),
        lip,
        lip,
        paint,
    );
}

/// A framed cab window with a sloping reflection at the top. The sill
/// stays dark and a centre bar divides the two panes.
fn windscreen(m: &mut Model, c: V, w: f32, h: f32, frame: Mat) {
    let pane = |u: f32, v: f32| c + V(-0.31 * h * v, u * w, v * h);
    for (a, b, d, depth, tone) in [
        (-0.66, 0.68, 0.55, 0.026, frame),
        (-0.5, 0.5, 0.49, 0.037, GLASS),
        (0.18, 0.48, 0.48, 0.044, SKY),
    ] {
        m.block(
            (pane(0.0, a), pane(0.0, b)),
            (X, Y),
            (depth, d * w),
            (depth, d * w * 0.94),
            tone,
        );
    }
    m.rod(
        pane(0.0, -0.5) + X.times(0.04),
        pane(0.0, 0.54) + X.times(0.04),
        0.014,
        frame,
    );
}

/// The crystal facets break the flat top of a load of ore. Each machine
/// carries a different arrangement, and the same brass-yellow mineral.
fn nuggets(m: &mut Model, c: V, size: V, seed: i32) {
    for i in 0..3 {
        for j in 0..3 {
            let k = seed + i * 3 + j;
            let t = crate::solid::noise(i, j, seed);
            let at = c + V(
                (i as f32 - 1.0) * size.0 * 0.32,
                (j as f32 - 1.0) * size.1 * 0.32,
                size.2 * t * 0.4,
            );
            m.boulder(
                at,
                V(size.0 * 0.25, size.1 * 0.24, size.2 * (0.46 + 0.6 * t)),
                k,
                if k % 3 == 0 {
                    BOOM
                } else {
                    ORE.dim(0.85 + 0.45 * t)
                },
            );
        }
    }
}

/// A grating let into a deck: a dark pit under bright slats.
fn grille(m: &mut Model, c: V, w: f32, d: f32) {
    block(m, c, V(w, d, 0.015), PIT);
    let n = (w / 0.072).round().max(2.0) as i32;
    for i in 0..n {
        let x = c.0 - w / 2.0 + (i as f32 + 0.5) * w / n as f32;
        block(m, V(x, c.1, c.2), V(0.035, d, 0.036), CHROME);
    }
}

/// A round hatch with a bright rim.
fn hatch(m: &mut Model, c: V, r: f32, tone: Mat) {
    m.rod(c, c + Z.times(0.023), r * 1.16, PIT);
    m.rod(c + Z.times(0.022), c + Z.times(0.044), r, CHROME);
    m.cone(
        c + Z.times(0.04),
        c + Z.times(0.058),
        r * 0.78,
        r * 0.69,
        tone,
    );
    let hinge = c + V(-0.85 * r, 0.0, 0.044);
    m.rod(
        hinge - Y.times(0.55 * r),
        hinge + Y.times(0.55 * r),
        r * 0.24,
        GUNMETAL,
    );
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
    m.rod(p(0.40), p(1.0), r, CHROME.dim(0.86));
    m.rod(p(0.36), p(0.45), r * 1.48, FORGED);
    m.cone(p(0.81), p(0.89), r, r * 1.55, BARREL);
    m.rod(p(0.88), p(1.0), r * 1.55, GUNMETAL);
    m.rod(p(0.96), p(1.0), r * 1.58, FORGED);
    m.rod(p(0.99), p(1.01), r * 0.98, PIT);
}

/// A shrouded fan of radius `r` that blows along x.
fn fan(m: &mut Model, c: V, r: f32, tone: Mat) {
    ring(m, c, (Y, Z), r, 0.040, tone);
    m.rod(c - V(0.012, 0.0, 0.0), c + V(0.012, 0.0, 0.0), r, PIT);
    for i in 0..5 {
        let a = i as f32 * std::f32::consts::TAU / 5.0 + 0.5;
        let d = V(0.0, a.cos(), a.sin());
        let tip = c + d.times(r * 0.88);
        m.block(
            (c, tip),
            (X, X.cross(d)),
            (0.024, 0.013),
            (0.021, 0.034),
            CHROME,
        );
    }
    m.ball(c, V(0.06, 0.05, 0.05), ENAMEL);
}

/// A jet pipe that ends at `to`.
fn jet(m: &mut Model, from: V, to: V, r: f32, fire: Mat) {
    let d = (to - from).unit();
    m.cone(from, to, r * 1.12, r, GUNMETAL);
    m.rod(to - d.times(0.048), to, r * 1.08, FORGED);
    m.rod(to - d.times(0.03), to + d.times(0.006), r * 0.80, PIT);
    m.rod(to - d.times(0.03), to + d.times(0.012), r * 0.50, fire);
}

// ---------------------------------------------------------------------------
// The Meridian Compact

/// A banded power conduit with two pale collars and a strip of cold glass.
fn conduit(m: &mut Model, a: V, b: V, r: f32) {
    let p = |t: f32| a + (b - a).times(t);
    m.rod(a, b, r, SLATE);
    m.rod(p(0.27), p(0.73), r * 1.03, CYAN);
    for t in [0.12, 0.73] {
        m.rod(p(t), p(t + 0.15), r * 1.18, ENAMEL);
    }
}

/// Short lift jets set into a dark collar. At playing size the gaps
/// between nozzles should still be three or four pixels wide.
fn lift_ports(m: &mut Model, a: V, b: V, r: f32) {
    let way = b - a;
    let n = (way.len() / 0.29).round().max(1.0) as i32;
    m.rod(a, b, r, RUBBER);
    for i in 0..n {
        let at = |t| a + way.times((t + i as f32) / n as f32);
        m.rod(at(0.13), at(0.87), r * 1.05, SPILL);
        m.rod(at(0.29), at(0.71), r * 1.10, CYAN);
    }
}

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
        let corner = V(x1 - nose, w * 1.02 * s, 0.028);
        lift_ports(m, V(x0, w * 1.02 * s, 0.028), corner, 0.037);
        lift_ports(m, corner, V(x1, w * 0.55 * s, 0.028), 0.037);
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
            // A pair of lift ports under each compass point.
            let port = |i| V(0.63, 0.0, 0.035).yaw(i as f32 * std::f32::consts::TAU / 16.0);
            for i in 0..16 {
                lift_ports(&mut m, port(i), port(i + 1), 0.039);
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
            m.ball(V(0.02, 0.0, 0.40), V(0.33, 0.33, 0.30), ENAMEL);
            ring(&mut m, z(0.02, 0.435), (X, Y), 0.335, 0.024, GUNMETAL);
            for i in 0..3 {
                let u = X.yaw(i as f32 * 1.0472);
                ring(&mut m, V(0.02, 0.0, 0.40), (u, Z), 0.325, 0.022, GUNMETAL);
            }
            // Folded ribs clamp the sections of the dome to the turntable.
            for i in 0..6 {
                let d = X.yaw(i as f32 * std::f32::consts::TAU / 6.0);
                let p = |r: f32, h: f32| z(0.02, h) + d.times(r);
                m.block(
                    (p(0.35, 0.36), p(0.31, 0.535)),
                    (d, Z.cross(d)),
                    (0.045, 0.058),
                    (0.036, 0.038),
                    HOUSE,
                );
                m.rod(p(0.36, 0.45), p(0.39, 0.46), 0.024, ENAMEL);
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
            m.slab(V(0.42, -0.375, 0.40), V(0.17, 0.33, 0.075), GLASS);
            windscreen(&mut m, V(0.59, -0.21, 0.435), 0.29, 0.088, SLATE);
            armour(&mut m, V(0.49, -0.21, 0.51), V(0.21, 0.33, 0.05), HOUSE);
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
            m.rod(V(0.16, 0.414, 0.62), V(0.16, 0.518, 0.62), 0.066, SLATE);
            m.rod(V(-0.15, 0.43, 0.33), V(0.42, 0.37, 0.44), 0.021, CHROME);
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
            nuggets(&mut m, V(-0.10, 0.0, 0.715), V(0.29, 0.52, 0.115), 41);
            // The broad hoops stay visible above the exhausts and the load.
            m.rod(drum(-0.334), drum(-0.232), 0.247, HOUSE);
            m.rod(drum(0.232), drum(0.334), 0.247, HOUSE);
            for s in SIDES {
                m.rod(drum(0.324 * s), drum(0.347 * s), 0.209, ENAMEL);
                m.rod(drum(0.34 * s), drum(0.36 * s), 0.17, HOUSE);
                m.rod(drum(0.355 * s), drum(0.378 * s), 0.114, SLATE);
                m.ball(drum(0.38 * s), V(0.07, 0.035, 0.07), ENAMEL);
                armour(
                    &mut m,
                    V(-0.109, 0.318 * s, 0.151),
                    V(0.784, 0.137, 0.109),
                    HOUSE,
                );
                // The raised rails lead right up to the drum.
                conduit(
                    &mut m,
                    V(-0.35, 0.35 * s, 0.28),
                    V(0.14, 0.35 * s, 0.28),
                    0.034,
                );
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
            windscreen(&mut m, V(0.405, 0.0, 0.368), 0.26, 0.103, SLATE);
            armour(&mut m, V(0.29, 0.0, 0.452), V(0.228, 0.32, 0.057), ENAMEL);
            // The mouth: a wide hood on two pipes, brushes glinting below.
            m.taper(
                V(0.46, -0.44, 0.03),
                V(0.26, 0.88, 0.20),
                [0.10, 0.02, 0.05, 0.05],
                HOUSE,
            );
            m.slab(V(0.70, -0.41, 0.04), V(0.03, 0.82, 0.10), PIT);
            block(&mut m, V(0.622, 0.0, 0.223), V(0.13, 0.66, 0.028), ENAMEL);
            grille(&mut m, V(0.62, 0.0, 0.247), 0.105, 0.255);
            for s in SIDES {
                lamp(&mut m, V(0.709, 0.342 * s, 0.18));
            }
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
                let rail = line(0.036, 0.43);
                for (i, j) in [(0, 3), (3, 5), (5, 7), (7, 9)] {
                    lift_ports(&mut m, rail[i], rail[j], 0.044);
                }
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
                // Raise the guns clear of the bow and the lip of a ramp.
                let base = horn(s * 2.1, 0.39, 0.19);
                let tip = base + Z.times(0.214);
                m.cone(base, tip, 0.074, 0.046, SLATE);
                m.rod(base + Z.times(0.07), base + Z.times(0.14), 0.066, HOUSE);
                m.ball(tip, V(0.075, 0.075, 0.075), GREY);
                gun(&mut m, tip, X, 0.21, 0.040);
                m.rod(
                    V(-0.10, 0.0, 0.17),
                    horn(s * 1.35, 0.36, 0.18),
                    0.040,
                    SLATE,
                );
            }
            // One long jet lies over the stern, under a swept tail fin.
            let at = |x: f32| V(x, 0.0, 0.43);
            m.cone(at(-0.74), at(-0.30), 0.105, 0.150, GREY);
            m.cone(at(-0.30), at(-0.12), 0.150, 0.110, ENAMEL);
            m.rod(at(-0.126), at(-0.108), 0.095, PIT);
            m.cone(at(-0.118), at(-0.056), 0.052, 0.012, CHROME);
            m.rod(at(-0.50), at(-0.43), 0.150, HOUSE);
            m.rod(at(-0.73), at(-0.62), 0.127, GUNMETAL);
            m.rod(at(-0.765), at(-0.735), 0.085, CYAN);
            m.block(
                (V(-0.52, 0.0, 0.54), V(-0.77, 0.0, 0.845)),
                (X, Y),
                (0.170, 0.026),
                (0.075, 0.016),
                HOUSE,
            );
            m.block(
                (V(-0.685, 0.0, 0.746), V(-0.72, 0.0, 0.79)),
                (X, Y),
                (0.125, 0.025),
                (0.115, 0.025),
                ENAMEL,
            );
            for s in SIDES {
                armour(&mut m, V(0.09, 0.238 * s, 0.19), V(0.32, 0.12, 0.086), GREY);
                block(
                    &mut m,
                    V(0.15, 0.238 * s, 0.276),
                    V(0.05, 0.086, 0.02),
                    ENAMEL,
                );
                m.rod(
                    V(-0.46, 0.13 * s, 0.24),
                    V(-0.42, 0.06 * s, 0.38),
                    0.032,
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
            m.ball(V(-0.026, 0.0, 0.37), V(0.075, 0.075, 0.077), HOUSE);
            m.slab(V(0.016, -0.068, 0.362), V(0.045, 0.136, 0.038), CYAN);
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
            for (a, b) in [(0.415f32, 1.36f32), (1.79, 2.725)] {
                for s in SIDES {
                    let arc: Vec<V> = (0..=5)
                        .map(|i| hoop((a + (b - a) * i as f32 / 5.0) * s, 0.480, 0.240))
                        .collect();
                    limb(&mut m, &arc, 0.092, 0.092, HOUSE);
                }
            }
            let port = |i| hoop(i as f32 * std::f32::consts::TAU / 12.0, 0.53, 0.035);
            for i in 0..12 {
                lift_ports(&mut m, port(i), port(i + 1), 0.039);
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
            // White fairings break up the continuous rim. Two deep intakes
            // sit between the forward and aft quarters of the lift ring.
            for s in SIDES {
                let rail = V(0.0, s * 0.483, 0.23);
                armour(&mut m, rail, V(0.34, 0.23, 0.106), ENAMEL);
                grille(&mut m, rail + Z.times(0.102), 0.224, 0.116);
                for x in [-0.30, 0.30] {
                    let a = V(x, 0.385 * s, 0.305);
                    m.rod(
                        a - V(0.023, 0.03 * s, 0.0),
                        a + V(0.023, 0.03 * s, 0.0),
                        0.042,
                        ENAMEL,
                    );
                }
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
            // A dark cupola stands clear of both the lift ring and the
            // gun jackets in the near-vertical light on snow.
            t.cone(V(0.0, 0.0, 0.30), V(0.0, 0.0, 0.47), 0.319, 0.246, SLATE);
            t.rod(V(0.0, 0.0, 0.44), V(0.0, 0.0, 0.466), 0.259, GUNMETAL);
            t.taper(
                V(-0.02, -0.20, 0.33),
                V(0.34, 0.40, 0.13),
                [0.0, 0.10, 0.05, 0.05],
                SLATE,
            );
            ring(&mut t, V(0.0, 0.0, 0.371), (X, Y), 0.331, 0.067, HOUSE);
            for i in 0..4 {
                let d = V(0.35, 0.0, 0.0).yaw((i as f32 + 0.5) * std::f32::consts::FRAC_PI_2);
                t.ball(V(d.0, d.1, 0.37), V(0.044, 0.044, 0.074), GUNMETAL);
            }
            hatch(&mut t, V(-0.083, 0.09, 0.47), 0.091, GREY);
            armour(&mut t, V(-0.285, 0.0, 0.37), V(0.21, 0.40, 0.112), SLATE);
            for s in SIDES {
                t.rod(
                    V(-0.34, s * 0.16, 0.44),
                    V(-0.16, s * 0.225, 0.48),
                    0.041,
                    GREY,
                );
            }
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
                let y = 0.115 * s;
                let p = |x: f32| V(x, y, 0.40 + 0.048 * x);
                b.rod(p(0.18), p(0.82), 0.048, CHROME);
                b.rod(p(0.23), p(0.56), 0.077, SLATE);
                b.rod(p(0.34), p(0.54), 0.081, GREY);
                b.rod(p(0.51), p(0.559), 0.083, ENAMEL);
                b.rod(p(0.78), p(0.96), 0.077, GUNMETAL);
                b.rod(p(0.81), p(0.87), 0.082, HOUSE);
                b.rod(p(0.95), p(0.97), 0.061, PIT);
                b.rod(p(0.965), p(0.977), 0.040, CYAN);
            }
            return armed(m, t, Some(b));
        }
        "MEVIGIL" => {
            // The air watch: a tilted plate of radar behind two missiles.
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
                lift_ports(&mut m, e[0], e[1], 0.039);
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
            windscreen(&mut m, V(0.287, 0.0, 0.28), 0.30, 0.08, GUNMETAL);
            for s in SIDES {
                armour(
                    &mut m,
                    V(-0.074, 0.338 * s, 0.18),
                    V(0.55, 0.178, 0.104),
                    HOUSE,
                );
                grille(&mut m, V(-0.20, 0.338 * s, 0.28), 0.16, 0.10);
                armour(
                    &mut m,
                    V(0.24, 0.275 * s, 0.18),
                    V(0.16, 0.152, 0.08),
                    ENAMEL,
                );
            }
            grille(&mut m, V(-0.38, 0.0, 0.212), 0.12, 0.34);
            // The mount turns in the ring that marks the Compact's work.
            ring(&mut m, V(-0.10, 0.0, 0.225), (X, Y), 0.235, 0.045, CHROME);
            let mut t = Model::new();
            t.rod(V(-0.10, 0.0, 0.20), V(-0.10, 0.0, 0.34), 0.13, GUNMETAL);
            block(&mut t, V(-0.10, 0.0, 0.34), V(0.18, 0.22, 0.15), SLATE);
            let d = V(0.64, 0.0, 0.77);
            for s in SIDES {
                // One fat missile on each arm, finned like a dream of a car.
                let foot = V(-0.16, 0.24 * s, 0.38);
                t.rod(foot - d.times(0.06), foot + d.times(0.46), 0.098, ENAMEL);
                t.rod(foot - d.times(0.11), foot + d.times(0.01), 0.090, SLATE);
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
                    0.094,
                    0.012,
                    GREY,
                );
                t.rod(foot + d.times(0.42), foot + d.times(0.51), 0.101, GUNMETAL);
                t.rod(foot + d.times(0.475), foot + d.times(0.518), 0.104, CYAN);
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
                lift_ports(
                    &mut m,
                    V(-0.62, 0.36 * s, 0.03),
                    V(0.50, 0.36 * s, 0.03),
                    0.034,
                );
                for x in [-0.40, -0.05, 0.28] {
                    m.rod(V(x - 0.03, y, 0.10), V(x + 0.03, y, 0.10), 0.112, SLATE);
                }
            }
            m.slab(V(-0.58, -0.22, 0.14), V(0.92, 0.44, 0.08), GREY);
            for s in SIDES {
                armour(
                    &mut m,
                    V(-0.115, 0.296 * s, 0.14),
                    V(0.88, 0.203, 0.109),
                    HOUSE,
                );
                for x in [-0.5, -0.23, 0.34] {
                    block(
                        &mut m,
                        V(x, 0.304 * s, 0.21),
                        V(0.052, 0.174, 0.045),
                        ENAMEL,
                    );
                }
                // Yoke.
                m.taper(
                    V(0.00, 0.27 * s - 0.035, 0.21),
                    V(0.24, 0.07, 0.32),
                    [0.07, 0.07, 0.0, 0.0],
                    SLATE,
                );
                m.rod(
                    V(0.12, 0.18 * s, 0.50),
                    V(0.12, 0.325 * s, 0.50),
                    0.105,
                    ENAMEL,
                );
                m.rod(
                    V(0.12, 0.32 * s, 0.50),
                    V(0.12, 0.35 * s, 0.50),
                    0.065,
                    GUNMETAL,
                );
                conduit(
                    &mut m,
                    V(-0.47, 0.27 * s, 0.305),
                    V(-0.05, 0.27 * s, 0.35),
                    0.039,
                );
                for x in [-0.48, -0.36, -0.24] {
                    m.rod(V(x, 0.15 * s, 0.21), V(x, 0.15 * s, 0.40), 0.055, GUNMETAL);
                    m.rod(V(x, 0.15 * s, 0.39), V(x, 0.15 * s, 0.425), 0.038, CHROME);
                }
            }
            let mut t = Model::new();
            let d = V(0.94, 0.0, 0.342);
            let c = V(0.12, 0.0, 0.50);
            let up = V(-0.342, 0.0, 0.94);
            let p = |k: f32| c + d.times(k);
            t.cone(p(-0.34), p(-0.10), 0.09, 0.20, GUNMETAL);
            t.cone(p(-0.10), p(0.22), 0.20, 0.275, ENAMEL);
            for k in [-0.165, -0.082, 0.018] {
                t.rod(p(k), p(k + 0.045), 0.243 + 0.29 * k, SLATE);
            }
            ring(&mut t, p(0.22), (Y, up), 0.275, 0.045, HOUSE);
            t.rod(p(0.20), p(0.235), 0.245, GLASS);
            for (r, k) in [(0.19, 0.016), (0.12, 0.014)] {
                ring(&mut t, p(0.235), (Y, up), r, k, CHROME);
            }
            t.rod(p(0.23), p(0.255), 0.075, CYAN);
            t.ball(p(0.255), V(0.044, 0.056, 0.056), glow(0.82, 1.0, 1.0));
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
            return armed(m, t, None);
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
                grille(&mut m, V(-0.295, 0.29 * s, 0.419), 0.236, 0.138);
                hatch(&mut m, V(0.052, 0.29 * s, 0.42), 0.067, SLATE);
                // White gunwales lead the eye down to the ramp.
                m.rod(
                    V(-0.43, 0.365 * s, 0.42),
                    V(0.34, 0.365 * s, 0.42),
                    0.023,
                    ENAMEL,
                );
                lamp(&mut m, V(0.407, 0.305 * s, 0.305));
            }
            // Two great fans in round ducts stand astern.
            for s in SIDES {
                let c = V(-0.54, 0.235 * s, 0.68);
                let at = |x: f32| c + V(x, 0.0, 0.0);
                m.cone(at(-0.12), at(0.06), 0.225, 0.250, GREY);
                m.rod(at(0.04), at(0.105), 0.262, ENAMEL);
                m.rod(at(-0.085), at(-0.016), 0.246, HOUSE);
                m.rod(at(0.09), at(0.110), 0.215, PIT);
                m.rod(at(-0.125), at(-0.11), 0.190, PIT);
                for i in 0..3 {
                    let a = i as f32 * std::f32::consts::FRAC_PI_3 + 0.5;
                    let d = V(0.0, 0.205 * a.cos(), 0.205 * a.sin());
                    for x in [0.115, -0.125] {
                        m.rod(at(x) - d, at(x) + d, 0.022, CHROME);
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
            windscreen(&mut m, V(0.35, -0.29, 0.495), 0.17, 0.065, SLATE);
            whip(&mut m, V(0.22, -0.30, 0.57), 0.26);
            // Two rows of helmets in the well.
            for x in [-0.28, -0.12, 0.04, 0.20] {
                for y in [-0.10, 0.10] {
                    m.ball(V(x, y, 0.29), V(0.065, 0.070, 0.075), SLATE);
                    m.ball(V(x, y, 0.366), V(0.047, 0.048, 0.044), ENAMEL);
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
            // bow wave, a tall bridge with its mast amidships and one
            // gun on the foredeck.
            hull(&mut m, -0.90, 0.92, 0.200, 0.21, GREY);
            // A dark hull, then an unbroken band of paint under white rails.
            hull(&mut m, -0.915, 0.93, 0.223, 0.166, HOUSE);
            hull(&mut m, -0.93, 0.94, 0.238, 0.067, RUBBER);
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
                    0.027,
                    0.024,
                    ENAMEL,
                );
                lift_ports(
                    &mut m,
                    V(-0.80, 0.222 * s, 0.085),
                    V(0.30, 0.222 * s, 0.085),
                    0.024,
                );
                bow_wave(
                    &mut m,
                    V(0.94, 0.02 * s, 0.012),
                    V(0.67, 0.24 * s, 0.014),
                    V(0.20, 0.29 * s, 0.009),
                );
                stern_wash(&mut m, -0.927, 0.253 * s);
                // Depth charges in their racks at the stern.
                for k in 0..3 {
                    let x = -0.80 + 0.095 * k as f32;
                    m.rod(V(x, 0.07 * s, 0.25), V(x, 0.17 * s, 0.25), 0.042, GUNMETAL);
                }
            }
            // The gun house, no higher than the bridge windows.
            m.rod(V(0.34, 0.0, 0.29), V(0.34, 0.0, 0.33), 0.130, SLATE);
            ring(&mut m, V(0.34, 0.0, 0.335), (X, Y), 0.165, 0.030, CHROME);
            let mut t = Model::new();
            t.ball(V(0.33, 0.0, 0.37), V(0.166, 0.15, 0.152), HOUSE);
            gun(&mut t, V(0.39, 0.0, 0.422), V(0.96, 0.0, 0.28), 0.56, 0.051);
            // The bridge: a drum with a ring of windows under a dome.
            m.slab(V(-0.46, -0.125, 0.20), V(0.54, 0.25, 0.13), GREY);
            m.rod(V(-0.06, 0.0, 0.30), V(-0.06, 0.0, 0.46), 0.155, ENAMEL);
            m.rod(V(-0.06, 0.0, 0.46), V(-0.06, 0.0, 0.56), 0.180, GLASS);
            windscreen(&mut m, V(0.113, 0.0, 0.51), 0.265, 0.082, SLATE);
            m.ball(V(-0.06, 0.0, 0.58), V(0.189, 0.193, 0.073), ENAMEL);
            hatch(&mut m, V(-0.062, 0.0, 0.637), 0.08, SLATE);
            // The mast astern of it, with a yard and the ring of its radar.
            m.cone(
                V(-0.30, 0.0, 0.30),
                V(-0.36, 0.0, 0.98),
                0.040,
                0.018,
                GUNMETAL,
            );
            m.rod(V(-0.34, -0.17, 0.72), V(-0.34, 0.17, 0.72), 0.020, GUNMETAL);
            for s in SIDES {
                m.rod(
                    V(-0.32, s * 0.164, 0.30),
                    V(-0.345, s * 0.065, 0.738),
                    0.026,
                    ENAMEL,
                );
                m.rod(
                    V(-0.34, s * 0.17, 0.68),
                    V(-0.34, s * 0.17, 0.83),
                    0.018,
                    SLATE,
                );
            }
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
            return armed(m, t, None);
        }
        "MESPIRE" => {
            // The cruiser: two knife-thin hulls that carry a deck between
            // them, and a radar tower that is also its gun.
            for s in SIDES {
                let mut h = Model::new();
                hull(&mut h, -0.92, 0.98, 0.125, 0.19, GREY);
                hull(&mut h, -0.93, 0.99, 0.135, 0.07, RUBBER);
                lift_ports(
                    &mut h,
                    V(-0.84, 0.138 * s, 0.080),
                    V(0.42, 0.138 * s, 0.080),
                    0.024,
                );
                m.add(&h.at(V(0.0, 0.225 * s, 0.0)));
                bow_wave(
                    &mut m,
                    V(0.98, 0.23 * s, 0.010),
                    V(0.71, 0.365 * s, 0.012),
                    V(0.22, 0.407 * s, 0.008),
                );
                stern_wash(&mut m, -0.926, 0.365 * s);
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
                lift_ports(
                    &mut m,
                    V(-0.80, 0.10 * s, 0.09),
                    V(0.52, 0.10 * s, 0.09),
                    0.022,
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
            // A lens in a bank of three focusing coils. The cut in each
            // winding and the porcelain shoes give the hoop some depth.
            ring(&mut m, V(-0.12, 0.0, 1.045), (X, Y), 0.325, 0.057, SLATE);
            ring(&mut m, V(-0.12, 0.0, 1.10), (X, Y), 0.330, 0.048, HOUSE);
            m.ball(V(-0.12, 0.0, 1.09), V(0.204, 0.204, 0.166), GLASS);
            m.ball(V(-0.12, 0.0, 1.132), V(0.138, 0.138, 0.145), CYAN);
            for i in 0..3 {
                let d = V(0.320, 0.0, 0.0).yaw(i as f32 * 2.0944);
                let foot = V(-0.12, 0.0, 1.10);
                m.rod(foot + d.times(0.76), foot + d.times(1.16), 0.072, ENAMEL);
                m.rod(foot + d.times(0.58), foot + d.times(0.85), 0.036, SLATE);
                m.rod(
                    V(-0.12, 0.0, 0.88),
                    V(-0.12 + d.0, d.1, 1.08),
                    0.028,
                    CHROME,
                );
            }
            for s in SIDES {
                armour(
                    &mut m,
                    V(-0.12, 0.21 * s, 0.18),
                    V(0.68, 0.185, 0.14),
                    HOUSE,
                );
                grille(&mut m, V(-0.29, 0.21 * s, 0.32), 0.20, 0.12);
                conduit(
                    &mut m,
                    V(0.11, 0.175 * s, 0.27),
                    V(-0.075, 0.104 * s, 0.67),
                    0.034,
                );
                armour(
                    &mut m,
                    V(0.613, 0.221 * s, 0.22),
                    V(0.36, 0.142, 0.064),
                    ENAMEL,
                );
            }
            windscreen(&mut m, V(0.183, 0.0, 0.418), 0.26, 0.08, SLATE);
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
            m.ball(V(0.19, 0.0, 0.198), V(0.205, 0.085, 0.070), ENAMEL);
            m.ball(V(0.19, 0.0, 0.218), V(0.180, 0.071, 0.081), GLASS);
            m.ball(V(0.255, -0.015, 0.265), V(0.070, 0.041, 0.027), SKY);
            m.rod(V(0.12, -0.067, 0.248), V(0.12, 0.067, 0.248), 0.046, SLATE);
            for s in SIDES {
                // A dark spar runs the whole leading edge. A single white
                // stripe sets the painted outboard panel off from the root.
                let section =
                    |t: f32| V(-0.12 - 0.27 * t, s * (0.092 + 0.54 * t), 0.15 + 0.039 * t);
                let width = |t: f32| (0.337 - 0.235 * t, 0.036 - 0.012 * t);
                for (a, b, tone) in [
                    (0.0, 0.28, GREY),
                    (0.28, 0.36, ENAMEL),
                    (0.36, 0.95, HOUSE),
                    (0.95, 1.0, SLATE),
                ] {
                    m.block((section(a), section(b)), (X, Z), width(a), width(b), tone);
                }
                m.rod(
                    V(0.195, 0.12 * s, 0.17),
                    V(-0.32, 0.63 * s, 0.187),
                    0.031,
                    SLATE,
                );
                m.block(
                    (V(-0.21, s * 0.615, 0.19), V(-0.55, s * 0.615, 0.202)),
                    (Y, Z),
                    (0.018, 0.018),
                    (0.025, 0.034),
                    SLATE,
                );
                m.block(
                    (V(0.17, s * 0.06, 0.17), V(0.069, s * 0.23, 0.185)),
                    (X, Z),
                    (0.10, 0.016),
                    (0.041, 0.012),
                    ENAMEL,
                );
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
            ring(&mut m, V(-0.42, 0.0, 0.19), (Y, Z), 0.300, 0.052, HOUSE);
            ring(&mut m, V(-0.475, 0.0, 0.19), (Y, Z), 0.285, 0.026, CYAN);
            // The lift ring set in its back.
            m.rod(V(-0.22, 0.0, 0.20), V(-0.22, 0.0, 0.222), 0.095, CYAN);
            ring(&mut m, V(-0.22, 0.0, 0.222), (X, Y), 0.110, 0.026, CHROME);
            m.slab(V(-0.44, -0.035, 0.20), V(0.42, 0.07, 0.03), SLATE);
        }
        "MEKITE" => {
            // The gunship: four shrouded rotors about a glazed nose.
            m.ball(V(0.00, 0.0, 0.155), V(0.33, 0.146, 0.138), ENAMEL);
            m.ball(V(0.215, 0.0, 0.178), V(0.167, 0.132, 0.116), GLASS);
            m.ball(V(0.268, -0.026, 0.227), V(0.091, 0.082, 0.064), SKY);
            armour(&mut m, V(-0.104, 0.0, 0.243), V(0.24, 0.17, 0.08), SLATE);
            grille(&mut m, V(-0.104, 0.0, 0.32), 0.165, 0.112);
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
                    m.rod(c - Z.times(0.039), c + Z.times(0.004), 0.149, PIT);
                    ring(&mut m, c, (X, Y), 0.165, 0.040, HOUSE);
                    for i in 0..3 {
                        let d = V(0.145, 0.0, 0.0).yaw(i as f32 * 1.0472 + x);
                        m.rod(c - d, c + d, 0.017, CHROME);
                    }
                    m.ball(c, V(0.055, 0.055, 0.055), ENAMEL);
                    m.rod(c + Y.times(0.12 * s), c + Y.times(0.207 * s), 0.033, ENAMEL);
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

/// Tyre, steel rim and axle cap on a wheel pointing out to side `s`.
fn hub(m: &mut Model, c: V, s: f32, r: f32) {
    let p = |t: f32| c + Y.times(t * s * r);
    m.rod(p(-0.2), p(0.25), r, RUBBER);
    m.cone(p(0.24), p(0.47), r * 0.84, r * 0.77, FORGED);
    m.rod(p(0.45), p(0.49), r * 0.6, BARREL);
    m.rod(p(0.47), p(0.69), r * 0.35, CHROME);
}

/// Painted appliqué plates, with a bright bolt at each upper corner.
fn skirts(m: &mut Model, c: V, s: f32, length: f32, height: f32, count: i32) {
    let w = length / count as f32;
    for i in 0..count {
        let p = c + X.times(i as f32 * w);
        m.taper(
            p - Y.times(0.023),
            V(w - 0.027, 0.046, height),
            [0.018, 0.018, 0.0, 0.0],
            HOUSE,
        );
        for x in [0.048, w - 0.076] {
            let bolt = p + V(x, s * 0.024, height - 0.039);
            m.rod(bolt, bolt + Y.times(0.016 * s), 0.019, FORGED);
        }
    }
}

/// A pair of tracks centred at `±w`, from the rear `x` over length `l`, each `k`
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
            // Serrated shoulders continue around the end sprockets.
            for i in -2..=2 {
                let angle = i as f32 * 0.59;
                let d = V(
                    if c.0 < x + l / 2.0 {
                        -angle.cos()
                    } else {
                        angle.cos()
                    },
                    0.0,
                    angle.sin(),
                );
                let at = c + d.times(r);
                m.block(
                    (at - across, at + across),
                    (d, d.cross(Y)),
                    (0.015, 0.022),
                    (0.015, 0.022),
                    BARREL,
                );
            }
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
        block(
            m,
            V((a.0 + b.0) / 2.0, y + out.1, r * 0.35),
            V(l - h, 0.018, h * 0.62),
            PIT,
        );
        let wheels = ((l - h) / (h * 0.79)).round().max(2.0) as i32;
        for i in 0..=wheels {
            let u = a.0 + (b.0 - a.0) * i as f32 / wheels as f32;
            let c = V(u, y, r * 0.92) + out;
            hub(m, c, s, h * 0.37);
        }
    }
}

/// Short glints of reflected sky. The waterline stays low enough for the
/// moving wake to spread out from it instead of from the middle of a hull.
const TROUGH: Mat = soft(0.148, 0.316, 0.447);
const CREST: Mat = soft(0.372, 0.560, 0.689);
const SPRAY: Mat = soft(0.505, 0.686, 0.791);

/// Small eddies where the water closes round the transom.
fn stern_wash(m: &mut Model, x: f32, y: f32) {
    let p = |u, v| V(x + u, y + y.signum() * v, 0.009);
    m.cone(p(0.33, 0.018), p(0.116, 0.042), 0.027, 0.012, TROUGH);
    m.cone(p(0.136, 0.015), p(-0.027, 0.032), 0.034, 0.016, CREST);
    m.cone(p(-0.033, 0.006), p(-0.078, -0.105), 0.031, 0.014, TROUGH);
    m.cone(p(-0.077, -0.117), p(-0.053, -0.194), 0.014, 0.029, CREST);
}

/// Fragments of a bow wave at the waterline. The dark trough breaks
/// through the crest in two places, fading into the sea behind it.
fn bow_wave(m: &mut Model, bow: V, shoulder: V, side: V) {
    let at = |t: f32| {
        let a = bow + (shoulder - bow).times(t);
        let b = shoulder + (side - shoulder).times(t);
        a + (b - a).times(t)
            + V(
                0.03 * (1.0 - t),
                (0.014 + 0.15 * t * (1.0 - t)) * side.1.signum(),
                0.006,
            )
    };
    for (a, b, r, tone) in [
        (0.0, 0.23, 0.042, CREST),
        (0.08, 0.18, 0.043, SPRAY),
        (0.21, 0.36, 0.037, TROUGH),
        (0.39, 0.54, 0.037, CREST),
        (0.53, 0.67, 0.028, TROUGH),
        (0.76, 0.98, 0.030, TROUGH),
        (0.80, 0.89, 0.026, CREST),
    ] {
        m.cone(at(a), at(b), r, r * 0.54, tone);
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
    m.rod(V(x, y, z + h - 0.045), V(x, y, z + h), r * 1.30, FORGED);
    m.rod(
        V(x, y, z + h * 0.40),
        V(x, y, z + h * 0.40 + 0.03),
        r * 1.18,
        OXIDE,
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
                skirts(&mut m, V(-0.59, 0.489 * s, 0.168), s, 1.17, 0.163, 4);
                block(
                    &mut m,
                    V(0.42, 0.37 * s, 0.301),
                    V(0.21, 0.205, 0.032),
                    HAZARD,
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
            m.slab(V(0.30, -0.30, 0.43), V(0.215, 0.28, 0.08), GLASS);
            windscreen(&mut m, V(0.526, -0.16, 0.468), 0.267, 0.103, STEEL);
            armour(
                &mut m,
                V(0.368, -0.16, 0.574),
                V(0.301, 0.303, 0.056),
                PLATE,
            );
            lamp(&mut m, V(0.445, -0.21, 0.654));
            grille(&mut m, V(0.38, 0.16, 0.335), 0.22, 0.20);
            // The boom: two lattice girders from the turntable over the bow.
            let mut c = Model::new();
            c.rod(V(-0.10, 0.0, 0.62), V(-0.10, 0.0, 0.72), 0.20, BARREL);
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
            c.rod(V(-0.16, 0.0, 0.84), V(-0.08, 0.0, 1.14), 0.022, BARREL);
            c.rod(V(-0.08, 0.0, 1.14), V(0.86, 0.0, 1.08), 0.017, BARREL);
            c.rod(V(-0.08, 0.0, 1.14), V(-0.36, 0.0, 0.88), 0.017, BARREL);
            for s in SIDES {
                c.rod(
                    V(0.84, 0.038 * s, 1.04),
                    V(0.84, 0.038 * s, 0.64),
                    0.021,
                    GUNMETAL,
                );
            }
            c.slab(V(0.76, -0.07, 0.54), V(0.16, 0.14, 0.13), HOUSE);
            c.slab(V(0.747, -0.075, 0.54), V(0.186, 0.15, 0.046), HAZARD);
            c.rod(p(0.97, -1.3, 0.4), p(0.97, 1.3, 0.4), 0.054, BARREL);
            // Forged hook hanging below the steel pulley block.
            limb(
                &mut c,
                &[
                    V(0.84, 0.0, 0.54),
                    V(0.84, 0.0, 0.439),
                    V(0.94, 0.0, 0.422),
                    V(0.97, 0.0, 0.476),
                ],
                0.023,
                0.016,
                FORGED,
            );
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
            m.wedge(V(-0.48, -0.28, 0.52), V(0.54, 0.56, 0.101), 0.09, 0.10, ORE);
            nuggets(&mut m, V(-0.21, 0.0, 0.606), V(0.51, 0.50, 0.120), 120);
            for s in SIDES {
                block(
                    &mut m,
                    V(-0.21, 0.326 * s, 0.535),
                    V(0.70, 0.081, 0.049),
                    HOUSE,
                );
                block(
                    &mut m,
                    V(-0.55, 0.205 * s, 0.359),
                    V(0.063, 0.187, 0.17),
                    HOUSE,
                );
                lamp(&mut m, V(0.391, s * 0.225, 0.285));
            }
            m.taper(
                V(0.16, -0.24, 0.27),
                V(0.22, 0.28, 0.27),
                [0.0, 0.04, 0.02, 0.02],
                PLATE,
            );
            m.slab(V(0.20, -0.25, 0.39), V(0.165, 0.30, 0.08), GLASS);
            windscreen(&mut m, V(0.367, -0.1, 0.426), 0.267, 0.10, IRON);
            armour(&mut m, V(0.25, -0.1, 0.533), V(0.238, 0.30, 0.056), HOUSE);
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
            m.rod(V(0.60, -0.34, 0.15), V(0.60, 0.34, 0.15), 0.115, BARREL);
            for i in 0..3 {
                let y = -0.23 + 0.23 * i as f32;
                for k in 0..5 {
                    let a = k as f32 * 1.2566 + 0.6 * i as f32;
                    let d = V(a.cos(), 0.0, a.sin());
                    let c = V(0.60, y, 0.15);
                    m.cone(c + d.times(0.08), c + d.times(0.205), 0.084, 0.023, FORGED);
                }
            }
            for y in [-0.14, 0.10] {
                m.rod(V(0.60, y, 0.15), V(0.60, y + 0.04, 0.15), 0.128, BOOM);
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
                hub(&mut m, V(-0.20, 0.274 * s, 0.17), s, 0.139);
                m.taper(
                    V(-0.40, 0.22 * s - 0.085, 0.34),
                    V(0.40, 0.17, 0.072),
                    [0.057, 0.057, 0.01, 0.01],
                    HOUSE,
                );
                block(
                    &mut m,
                    V(-0.251, 0.22 * s, 0.402),
                    V(0.061, 0.177, 0.022),
                    IVORY,
                );
                m.rod(
                    V(0.235, s * 0.06, 0.305),
                    V(0.44, s * 0.074, 0.13),
                    0.031,
                    BOOM,
                );
                m.rod(
                    V(0.18, 0.055 * s, 0.33),
                    V(0.44, 0.065 * s, 0.13),
                    0.022,
                    FORGED,
                );
            }
            m.rod(V(0.44, -0.05, 0.13), V(0.44, 0.05, 0.13), 0.135, RUBBER);
            for s in SIDES {
                hub(&mut m, V(0.44, s * 0.048, 0.13), s, 0.081);
            }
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
            windscreen(&mut m, V(0.175, 0.0, 0.422), 0.198, 0.097, IRON);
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
            m.rod(V(-0.42, 0.15, 0.30), V(-0.42, 0.15, 0.56), 0.036, BARREL);
            m.rod(V(-0.42, 0.15, 0.53), V(-0.42, 0.15, 0.57), 0.046, IRON);
            // The rider's helmet behind the shield.
            m.ball(
                V(-0.06, 0.0, 0.37),
                V(0.07, 0.08, 0.10),
                soft(0.20, 0.17, 0.13),
            );
            m.ball(V(-0.05, 0.0, 0.48), V(0.070, 0.070, 0.065), BARREL);
            let mut t = Model::new();
            t.rod(V(-0.27, 0.0, 0.28), V(-0.27, 0.0, 0.56), 0.045, BARREL);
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
                    PLATE,
                );
                skirts(&mut m, V(-0.56, 0.574 * s, 0.136), s, 1.12, 0.198, 3);
                for x in [-0.398, -0.025] {
                    armour(
                        &mut m,
                        V(x, 0.441 * s, 0.324),
                        V(0.336, 0.218, 0.046),
                        HOUSE,
                    );
                }
                block(
                    &mut m,
                    V(0.471, 0.43 * s, 0.32),
                    V(0.072, 0.258, 0.05),
                    HAZARD,
                );
                stack(&mut m, -0.58, 0.16 * s, 0.30, 0.24, 0.050);
                lamp(&mut m, V(0.52, 0.28 * s, 0.31));
            }
            m.taper(
                V(0.44, -0.33, 0.12),
                V(0.16, 0.66, 0.15),
                [0.02, 0.12, 0.0, 0.0],
                PLATE,
            );
            m.slab(V(-0.60, -0.27, 0.30), V(0.30, 0.54, 0.075), BRICK);
            grille(&mut m, V(-0.45, 0.0, 0.377), 0.18, 0.34);
            firebox(&mut m, V(-0.645, 0.0, 0.17), 0.36, 0.10, 0.0);
            firebox(&mut m, V(0.592, 0.0, 0.135), 0.32, 0.085, 0.0);
            block(&mut m, V(0.36, 0.42, 0.325), V(0.22, 0.14, 0.07), BARREL);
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
            t.slab(V(-0.46, -0.22, 0.38), V(0.12, 0.44, 0.12), BARREL);
            for s in SIDES {
                firebox(&mut t, V(-0.16, 0.302 * s, 0.385), 0.24, 0.060, s);
                // Armoured cheeks and the two bearings for the gun cradle.
                t.taper(
                    V(-0.042, 0.235 * s - 0.085, 0.382),
                    V(0.278, 0.17, 0.165),
                    [0.035, 0.09, 0.024, 0.024],
                    FORGED,
                );
                hub(&mut t, V(0.107, 0.295 * s, 0.449), s, 0.069);
            }
            t.slab(V(-0.455, -0.20, 0.49), V(0.10, 0.40, 0.035), CANVAS);
            // The interceptor rack fires once from each side of the roof.
            for s in SIDES {
                let rail = |x| V(x, 0.13 * s, 0.64);
                t.rod(V(-0.14, 0.13 * s, 0.56), rail(-0.14), 0.075, IRON);
                t.rod(rail(-0.21), rail(0.10), 0.055, BARREL);
                t.rod(rail(0.06), rail(0.12), 0.061, FORGED);
                t.rod(rail(0.12), rail(0.123), 0.044, PIT);
            }
            whip(&mut t, V(-0.30, 0.22, 0.52), 0.36);
            let mut b = Model::new();
            block(&mut b, V(0.24, 0.0, 0.39), V(0.14, 0.44, 0.14), PLATE);
            for s in SIDES {
                let bearing = V(0.24, 0.125 * s, 0.46);
                let bore = V(1.0, 0.0, 0.16).unit();
                let at = |d| bearing + bore.times(d);
                gun(&mut b, bearing, bore, 0.78, 0.055);
                b.rod(at(0.16), at(0.285), 0.082, FORGED);
                b.rod(at(0.48), at(0.525), 0.060, IVORY);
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
                hub(&mut m, V(0.36, 0.285 * s, 0.12), s, 0.088);
                m.taper(
                    V(0.22, 0.23 * s - 0.07, 0.24),
                    V(0.28, 0.14, 0.04),
                    [0.05, 0.05, 0.0, 0.0],
                    HOUSE,
                );
                skirts(&mut m, V(-0.53, 0.32 * s, 0.124), s, 0.68, 0.196, 2);
                armour(
                    &mut m,
                    V(-0.207, 0.25 * s, 0.213),
                    V(0.65, 0.18, 0.106),
                    HOUSE,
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
            m.slab(V(0.535, -0.11, 0.14), V(0.02, 0.22, 0.14), BARREL);
            grille(&mut m, V(0.409, 0.0, 0.339), 0.130, 0.178);
            windscreen(&mut m, V(0.263, 0.0, 0.386), 0.334, 0.079, FORGED);
            armour(&mut m, V(0.173, 0.0, 0.41), V(0.212, 0.422, 0.068), HOUSE);
            firebox(&mut m, V(0.560, 0.0, 0.155), 0.18, 0.10, 0.0);
            // Its boiler behind the cab.
            firebox(&mut m, V(-0.545, 0.0, 0.16), 0.26, 0.09, 0.0);
            m.rod(V(0.02, 0.14, 0.24), V(0.02, 0.14, 0.60), 0.045, BARREL);
            m.rod(V(0.02, 0.14, 0.56), V(0.02, 0.14, 0.61), 0.057, IRON);
            let mut t = Model::new();
            t.rod(V(-0.22, 0.0, 0.23), V(-0.22, 0.0, 0.30), 0.17, BARREL);
            block(&mut t, V(-0.24, 0.0, 0.30), V(0.20, 0.2, 0.26), IRON);
            t.rod(
                V(-0.328, -0.22, 0.558),
                V(-0.328, 0.22, 0.558),
                0.042,
                FORGED,
            );
            for s in SIDES {
                // Rangefinder over the two hinged shields.
                t.rod(
                    V(-0.33, 0.19 * s, 0.56),
                    V(-0.24, 0.19 * s, 0.56),
                    0.053,
                    BARREL,
                );
                t.ball(V(-0.24, 0.19 * s, 0.56), V(0.02, 0.039, 0.039), SKY);
                t.taper(
                    V(-0.33, 0.30 * s - 0.067, 0.30),
                    V(0.336, 0.134, 0.235),
                    [0.036, 0.112, 0.012, 0.012],
                    HOUSE,
                );
                hub(&mut t, V(-0.197, 0.355 * s, 0.399), s, 0.072);
                for (y, z) in [(0.12, 0.44), (0.25, 0.52)] {
                    let foot = V(-0.30, y * s, z - 0.08);
                    let d = V(0.70, 0.16 * s, 0.71).unit();
                    t.rod(foot, foot + d.times(0.30), 0.062, BARREL);
                    t.rod(foot, foot + d.times(0.70), 0.037, FORGED);
                    t.rod(foot + d.times(0.26), foot + d.times(0.339), 0.06, CHROME);
                    t.cone(
                        foot + d.times(0.64),
                        foot + d.times(0.76),
                        0.042,
                        0.066,
                        BARREL,
                    );
                    t.rod(foot + d.times(0.7), foot + d.times(0.76), 0.067, FORGED);
                    t.rod(foot + d.times(0.759), foot + d.times(0.764), 0.046, PIT);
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
                skirts(&mut m, V(-0.50, 0.399 * s, 0.144), s, 0.924, 0.13, 3);
                // The cheeks that carry the trunnions.
                m.taper(
                    V(-0.26, 0.24 * s - 0.035, 0.28),
                    V(0.44, 0.07, 0.30),
                    [0.12, 0.12, 0.0, 0.0],
                    BRICK,
                );
                firebox(&mut m, V(-0.06, 0.285 * s, 0.33), 0.20, 0.075, s);
                hub(&mut m, V(-0.04, 0.26 * s, 0.51), s, 0.086);
                let ram = |t: f32| V(0.29 - 0.22 * t, 0.19 * s, 0.26 + 0.39 * t);
                m.rod(ram(0.0), ram(0.67), 0.053, BARREL);
                m.rod(ram(0.53), ram(0.67), 0.061, BOOM);
                m.rod(ram(0.66), ram(1.0), 0.03, CHROME);
            }
            let d = V(0.60, 0.0, 0.80);
            let p = |k: f32| V(-0.20, 0.0, 0.34) + d.times(k);
            m.ball(p(0.0), V(0.20, 0.19, 0.19), BARREL);
            m.cone(p(0.0), p(0.50), 0.195, 0.165, PLATE);
            for k in [0.14, 0.32] {
                m.rod(p(k), p(k + 0.06), 0.205, BARREL);
            }
            m.rod(p(0.46), p(0.62), 0.215, HOUSE);
            m.rod(p(0.601), p(0.641), 0.221, FORGED);
            m.rod(p(0.637), p(0.65), 0.161, PIT);
            // Two spades dig it in, and a pair of bombs stand ready.
            for s in SIDES {
                m.block(
                    (V(-0.52, 0.20 * s, 0.22), V(-0.80, 0.24 * s, 0.03)),
                    (Y, V(0.55, 0.0, 0.83)),
                    (0.045, 0.045),
                    (0.110, 0.030),
                    BARREL,
                );
                let bomb = |z| V(-0.467, 0.125 * s, z);
                m.rod(bomb(0.26), bomb(0.47), 0.083, OXIDE);
                m.rod(bomb(0.349), bomb(0.388), 0.09, BOOM);
                m.cone(bomb(0.47), bomb(0.57), 0.083, 0.023, IVORY);
            }
            m.ball(V(0.42, 0.17, 0.35), V(0.10, 0.10, 0.10), BARREL);
            m.taper(
                V(0.32, -0.25, 0.29),
                V(0.18, 0.20, 0.15),
                [0.0, 0.05, 0.02, 0.02],
                PLATE,
            );
            m.slab(V(0.36, -0.26, 0.36), V(0.135, 0.22, 0.04), GLASS);
            windscreen(&mut m, V(0.48, -0.15, 0.372), 0.172, 0.076, FORGED);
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
                    PLATE,
                );
                // Drums along the side keep it afloat.
                m.rod(
                    V(-0.54, 0.41 * s, 0.24),
                    V(0.34, 0.41 * s, 0.24),
                    0.075,
                    HOUSE,
                );
                for x in [-0.40, -0.12, 0.16] {
                    m.rod(
                        V(x, 0.41 * s, 0.24),
                        V(x + 0.04, 0.41 * s, 0.24),
                        0.084,
                        FORGED,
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
                    let port = |y| V(x, y * s, 0.425);
                    m.rod(port(0.30), port(0.37), 0.061, BARREL);
                    m.rod(port(0.365), port(0.385), 0.051, FORGED);
                    m.rod(port(0.38), port(0.392), 0.035, EMBER);
                }
            }
            m.slab(V(-0.60, -0.16, 0.22), V(0.03, 0.32, 0.24), PIT);
            m.block(
                (V(-0.86, 0.0, 0.05), V(-0.585, 0.0, 0.195)),
                (Y, Z),
                (0.193, 0.024),
                (0.193, 0.024),
                HAZARD,
            );
            // The hold.
            m.slab(V(-0.52, -0.27, 0.480), V(0.48, 0.54, 0.040), BARREL);
            m.slab(V(-0.49, -0.24, 0.485), V(0.42, 0.48, 0.040), PIT);
            // A tarpaulin in the owner's paint is stretched over it on hoops.
            for x in [-0.53, -0.37, -0.21, -0.05] {
                m.rod(V(x, 0.0, 0.40), V(x + 0.045, 0.0, 0.40), 0.262, BARREL);
            }
            m.rod(V(-0.52, 0.0, 0.40), V(-0.02, 0.0, 0.40), 0.245, HOUSE);
            hatch(&mut m, V(0.06, 0.12, 0.488), 0.075, IRON);
            m.wedge(
                V(0.19, -0.244, 0.29),
                V(0.241, 0.488, 0.236),
                0.04,
                0.03,
                PLATE,
            );
            windscreen(&mut m, V(0.42, 0.0, 0.466), 0.42, 0.112, FORGED);
            armour(&mut m, V(0.303, 0.0, 0.516), V(0.235, 0.515, 0.047), HOUSE);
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
            hatch(&mut m, V(0.578, 0.0, 0.38), 0.090, FORGED);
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
            m.rod(V(-0.167, 0.2, 1.003), V(-0.139, 0.2, 0.989), 0.071, PIT);
            for z in [0.62, 0.80] {
                m.rod(V(-0.44, 0.20, z), V(-0.44, 0.20, z + 0.04), 0.068, BARREL);
            }
            m.rod(V(0.06, -0.13, 0.48), V(0.06, -0.13, 0.65), 0.085, HOUSE);
            gun(&mut m, V(0.08, -0.13, 0.625), X, 0.36, 0.020);
        }
        "KITUG" => {
            // The patrol boat: a harbour tug with a howitzer.
            hull(&mut m, -0.62, 0.66, 0.24, 0.21, IRON);
            hull(&mut m, -0.63, 0.67, 0.258, 0.147, HOUSE);
            hull(&mut m, -0.64, 0.68, 0.267, 0.054, OXIDE);
            for s in SIDES {
                bow_wave(
                    &mut m,
                    V(0.69, 0.03 * s, 0.008),
                    V(0.55, 0.30 * s, 0.011),
                    V(0.08, 0.330 * s, 0.007),
                );
                stern_wash(&mut m, -0.645, 0.278 * s);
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
                for x in [-0.44, -0.14, 0.16] {
                    m.rod(
                        V(x, 0.256 * s, 0.242),
                        V(x, 0.285 * s, 0.195),
                        0.019,
                        CANVAS,
                    );
                    ring(&mut m, V(x, 0.285 * s, 0.135), (X, Z), 0.066, 0.028, RUBBER);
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
            for s in SIDES {
                firebox(&mut m, V(-0.272, 0.159 * s, 0.226), 0.16, 0.071, s);
            }
            block(&mut m, V(-0.012, 0.0, 0.39), V(0.23, 0.30, 0.105), GLASS);
            windscreen(&mut m, V(0.117, 0.0, 0.448), 0.309, 0.092, IVORY);
            armour(&mut m, V(-0.01, 0.0, 0.496), V(0.294, 0.39, 0.064), IVORY);
            lamp(&mut m, V(0.128, 0.0, 0.572));
            whip(&mut m, V(-0.104, 0.128, 0.54), 0.225);
            m.rod(V(-0.27, 0.0, 0.30), V(-0.29, 0.0, 0.84), 0.105, IRON);
            m.rod(V(-0.283, 0.0, 0.62), V(-0.287, 0.0, 0.74), 0.113, HOUSE);
            m.rod(V(-0.29, 0.0, 0.785), V(-0.29, 0.0, 0.842), 0.121, FORGED);
            m.rod(V(-0.29, 0.0, 0.835), V(-0.29, 0.0, 0.851), 0.087, PIT);
            m.ball(V(-0.29, 0.0, 0.852), V(0.045, 0.045, 0.012), EMBER);
            m.rod(V(0.30, 0.0, 0.20), V(0.30, 0.0, 0.29), 0.12, BARREL);
            let mut t = Model::new();
            t.taper(
                V(0.171, -0.154, 0.28),
                V(0.294, 0.308, 0.169),
                [0.03, 0.06, 0.03, 0.03],
                HOUSE,
            );
            gun(
                &mut t,
                V(0.374, 0.0, 0.377),
                V(0.97, 0.0, 0.24),
                0.486,
                0.051,
            );
            hatch(&mut t, V(0.27, 0.042, 0.442), 0.068, FORGED);
            // Towing winch aft of the stack.
            m.rod(
                V(-0.513, -0.101, 0.282),
                V(-0.513, 0.101, 0.282),
                0.068,
                CANVAS,
            );
            for s in SIDES {
                m.rod(
                    V(-0.513, 0.091 * s, 0.282),
                    V(-0.513, 0.131 * s, 0.282),
                    0.092,
                    BARREL,
                );
            }
            return armed(m, t, None);
        }
        "KIDREAD" => {
            // The battleship: a brick of iron, a tower of bridges, three
            // great turrets.
            hull(&mut m, -1.08, 1.12, 0.29, 0.21, IRON);
            hull(&mut m, -1.085, 1.125, 0.298, 0.155, HOUSE);
            hull(&mut m, -1.09, 1.13, 0.302, 0.06, OXIDE);
            for s in SIDES {
                bow_wave(
                    &mut m,
                    V(1.14, 0.02 * s, 0.012),
                    V(0.906, 0.35 * s, 0.014),
                    V(0.28, 0.385 * s, 0.008),
                );
                stern_wash(&mut m, -1.087, 0.322 * s);
                limb(
                    &mut m,
                    &[
                        V(-1.06, 0.295 * s, 0.205),
                        V(0.30, 0.300 * s, 0.205),
                        V(0.78, 0.19 * s, 0.23),
                        V(1.11, 0.0, 0.29),
                    ],
                    0.046,
                    0.042,
                    HOUSE,
                );
                // Casemate guns along the waist.
                for x in [-0.42, -0.18, 0.06] {
                    m.ball(V(x, 0.25 * s, 0.25), V(0.065, 0.055, 0.055), STEEL);
                    m.rod(
                        V(x, 0.27 * s, 0.26),
                        V(x + 0.10, 0.40 * s, 0.28),
                        0.020,
                        FORGED,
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
            m.slab(V(0.035, -0.141, 0.55), V(0.185, 0.282, 0.082), GLASS);
            windscreen(&mut m, V(0.213, 0.0, 0.59), 0.282, 0.080, FORGED);
            armour(&mut m, V(0.129, 0.0, 0.632), V(0.246, 0.336, 0.047), IVORY);
            m.rod(V(0.10, 0.0, 0.66), V(0.10, 0.0, 0.96), 0.024, BARREL);
            m.slab(V(0.08, -0.13, 0.80), V(0.03, 0.26, 0.025), BARREL);
            m.rod(V(0.10, 0.0, 0.93), V(0.10, 0.0, 0.97), 0.045, FORGED);
            lamp(&mut m, V(0.14, 0.0, 0.97));
            for s in SIDES {
                m.rod(V(0.034, 0.15 * s, 0.649), V(0.10, 0.0, 0.89), 0.013, FORGED);
            }
            for x in [-0.36, -0.16] {
                m.rod(V(x, 0.0, 0.32), V(x - 0.03, 0.0, 0.70), 0.088, IRON);
                m.rod(
                    V(x - 0.018, 0.0, 0.55),
                    V(x - 0.024, 0.0, 0.63),
                    0.096,
                    HOUSE,
                );
                m.rod(
                    V(x - 0.03, 0.0, 0.652),
                    V(x - 0.03, 0.0, 0.70),
                    0.097,
                    FORGED,
                );
                m.rod(V(x - 0.03, 0.0, 0.695), V(x - 0.03, 0.0, 0.708), 0.070, PIT);
            }
            let mut bow = Model::new();
            for (x, d, z) in [(0.42, 1.0, 0.31), (0.74, 1.0, 0.22), (-0.76, -1.0, 0.22)] {
                m.rod(V(x, 0.0, 0.20), V(x, 0.0, z), 0.15, BARREL);
                // The two rounds leave the outer guns of the forward battery.
                let mount = if x == 0.74 { &mut bow } else { &mut m };
                let front = if d > 0.0 { [0.03, 0.09] } else { [0.09, 0.03] };
                mount.taper(
                    V(x - 0.17, -0.16, z),
                    V(0.34, 0.32, 0.12),
                    [front[0], front[1], 0.04, 0.04],
                    if x == 0.42 { STEEL } else { HOUSE },
                );
                hatch(mount, V(x - 0.046 * d, 0.0, z + 0.118), 0.066, FORGED);
                for y in [-0.096, 0.0, 0.096] {
                    gun(
                        mount,
                        V(x + 0.083 * d, y, z + 0.066),
                        V(0.99 * d, 0.0, 0.14),
                        0.382,
                        0.026,
                    );
                }
            }
            return armed(m, bow, None);
        }
        "KIBOMB" => {
            // Twin propellers, a double tail and a furnace behind the pilot.
            m.rod(V(-0.15, 0.0, 0.166), V(0.35, 0.0, 0.166), 0.135, IRON);
            m.cone(
                V(-0.14, 0.0, 0.166),
                V(-0.68, 0.0, 0.224),
                0.134,
                0.049,
                PLATE,
            );
            m.ball(V(0.34, 0.0, 0.166), V(0.179, 0.147, 0.14), FORGED);
            ring(&mut m, V(0.355, 0.0, 0.166), (Y, Z), 0.142, 0.019, OXIDE);
            // The glowing grille in the nose.
            m.rod(V(0.457, 0.0, 0.158), V(0.519, 0.0, 0.158), 0.104, BARREL);
            m.rod(V(0.509, 0.0, 0.158), V(0.53, 0.0, 0.158), 0.081, EMBER);
            for y in [-0.047, 0.0, 0.047] {
                block(&mut m, V(0.53, y, 0.074), V(0.017, 0.024, 0.167), BARREL);
            }
            // Stepped glasshouse with a line of roof armour.
            m.ball(V(0.194, 0.0, 0.276), V(0.163, 0.119, 0.101), GLASS);
            windscreen(&mut m, V(0.32, 0.0, 0.312), 0.192, 0.096, FORGED);
            armour(&mut m, V(0.165, 0.0, 0.342), V(0.252, 0.209, 0.047), FORGED);
            m.rod(V(-0.19, 0.0, 0.166), V(0.029, 0.0, 0.166), 0.141, BRICK);
            m.rod(V(-0.32, 0.0, 0.184), V(-0.136, 0.0, 0.168), 0.142, HOUSE);
            m.rod(V(-0.22, 0.0, 0.24), V(-0.30, 0.0, 0.44), 0.052, BARREL);
            m.rod(V(-0.285, 0.0, 0.40), V(-0.305, 0.0, 0.45), 0.064, FORGED);
            m.rod(V(-0.303, 0.0, 0.445), V(-0.31, 0.0, 0.465), 0.043, EMBER);
            for s in SIDES {
                firebox(&mut m, V(-0.054, 0.139 * s, 0.103), 0.148, 0.085, s);
                let centre =
                    |t: f32| V(-0.012 - 0.091 * t, s * (0.1 + 0.682 * t), 0.201 + 0.046 * t);
                let half = |t: f32| (0.213 - 0.095 * t, 0.047 - 0.022 * t);
                for (a, b, tone) in [
                    (0.0, 0.415, PLATE),
                    (0.415, 0.475, BARREL),
                    (0.475, 0.555, IVORY),
                    (0.555, 0.93, HOUSE),
                    (0.93, 1.0, RUBBER),
                ] {
                    m.block((centre(a), centre(b)), (X, Z), half(a), half(b), tone);
                }
                let flap = |t| centre(t) - X.times(half(t).0);
                m.rod(flap(0.36), flap(1.0), 0.024, BARREL);
                // A bright cowling, recessed intake, spindle and three
                // paddle blades catch the light edge-on.
                let engine = |x| V(x, 0.365 * s, 0.172);
                m.cone(engine(-0.24), engine(0.158), 0.070, 0.13, IRON);
                m.rod(engine(0.08), engine(0.157), 0.134, HOUSE);
                m.rod(engine(0.15), engine(0.211), 0.131, FORGED);
                m.rod(engine(0.207), engine(0.22), 0.101, PIT);
                jet(&mut m, engine(-0.16), engine(-0.29), 0.070, EMBER);
                for i in 0..3 {
                    let a = 0.46 + i as f32 * std::f32::consts::TAU / 3.0;
                    let dir = V(0.0, s * a.cos(), a.sin());
                    let p = |t| engine(0.27) + dir.times(t);
                    m.block(
                        (p(0.0), p(0.2)),
                        (X, X.cross(dir)),
                        (0.013, 0.017),
                        (0.02, 0.03),
                        BARREL,
                    );
                    m.rod(p(0.178), p(0.209), 0.024, BOOM);
                }
                m.cone(engine(0.208), engine(0.348), 0.062, 0.021, IVORY);
                m.block(
                    (V(-0.55, 0.01 * s, 0.214), V(-0.615, 0.344 * s, 0.24)),
                    (X, Z),
                    (0.121, 0.026),
                    (0.063, 0.018),
                    FORGED,
                );
                m.taper(
                    V(-0.707, 0.305 * s - 0.022, 0.151),
                    V(0.226, 0.044, 0.252),
                    [0.013, 0.116, 0.0, 0.0],
                    HOUSE,
                );
                block(
                    &mut m,
                    V(-0.638, 0.305 * s, 0.378),
                    V(0.124, 0.049, 0.036),
                    IVORY,
                );
                // Bombs on the racks.
                m.cone(
                    V(-0.14, 0.055 * s, 0.03),
                    V(0.12, 0.055 * s, 0.03),
                    0.030,
                    0.055,
                    OXIDE,
                );
                m.ball(V(0.12, 0.055 * s, 0.03), V(0.06, 0.055, 0.055), BARREL);
            }
            m.rod(V(-0.62, 0.0, 0.22), V(-0.72, 0.0, 0.25), 0.030, BARREL);
        }
        "KIGYRO" => {
            // The gunship: a boiler with a rotor and a chin gun.
            m.rod(V(-0.28, 0.0, 0.16), V(0.20, 0.0, 0.16), 0.165, IRON);
            m.ball(V(-0.28, 0.0, 0.16), V(0.07, 0.155, 0.155), IRON);
            // Firebrick about the boiler, between its hoops.
            m.rod(V(-0.24, 0.0, 0.16), V(0.12, 0.0, 0.16), 0.180, BRICK);
            for x in [-0.25, 0.08] {
                m.rod(V(x, 0.0, 0.16), V(x + 0.06, 0.0, 0.16), 0.200, OXIDE);
            }
            // The glazed canopy is divided into two windscreens and
            // quarter lights by a heavy frame.
            m.ball(V(0.274, 0.0, 0.169), V(0.217, 0.163, 0.174), HOUSE);
            m.ball(V(0.308, 0.0, 0.204), V(0.185, 0.165, 0.139), GLASS);
            m.ball(V(0.356, 0.0, 0.268), V(0.109, 0.143, 0.072), SKY);
            armour(&mut m, V(0.214, 0.0, 0.302), V(0.197, 0.278, 0.06), HOUSE);
            limb(
                &mut m,
                &[
                    V(0.249, 0.0, 0.344),
                    V(0.4, 0.0, 0.321),
                    V(0.473, 0.0, 0.245),
                    V(0.489, 0.0, 0.128),
                ],
                0.023,
                0.019,
                FORGED,
            );
            for s in SIDES {
                limb(
                    &mut m,
                    &[
                        V(0.29, 0.16 * s, 0.1),
                        V(0.271, 0.165 * s, 0.236),
                        V(0.225, 0.103 * s, 0.34),
                    ],
                    0.023,
                    0.019,
                    FORGED,
                );
                m.rod(
                    V(0.151, 0.141 * s, 0.116),
                    V(0.439, 0.11 * s, 0.115),
                    0.031,
                    HOUSE,
                );
            }
            lamp(&mut m, V(0.478, 0.0, 0.091));
            m.cone(
                V(-0.22, 0.0, 0.20),
                V(-0.725, 0.0, 0.26),
                0.09,
                0.042,
                FORGED,
            );
            m.taper(
                V(-0.82, -0.032, 0.179),
                V(0.269, 0.064, 0.299),
                [0.0, 0.151, 0.012, 0.012],
                HOUSE,
            );
            block(&mut m, V(-0.764, 0.0, 0.444), V(0.13, 0.062, 0.041), IVORY);
            m.rod(
                V(-0.72, -0.061, 0.345),
                V(-0.72, 0.069, 0.345),
                0.044,
                BARREL,
            );
            for i in 0..3 {
                let a = i as f32 * std::f32::consts::TAU / 3.0;
                let tip = V(-0.72, -0.064, 0.345) + V(a.cos(), 0.0, a.sin()).times(0.171);
                m.rod(V(-0.72, -0.064, 0.345), tip, 0.022, GUNMETAL);
                m.ball(tip, V(0.022, 0.022, 0.022), BOOM);
            }
            for s in SIDES {
                // Stacks, raked back, and a grate in each flank.
                m.rod(
                    V(-0.18, 0.08 * s, 0.26),
                    V(-0.32, 0.12 * s, 0.48),
                    0.082,
                    BARREL,
                );
                m.rod(
                    V(-0.315, 0.119 * s, 0.472),
                    V(-0.326, 0.122 * s, 0.489),
                    0.052,
                    EMBER,
                );
                firebox(&mut m, V(-0.09, 0.160 * s, 0.13), 0.12, 0.09, s);
                // Stub wings with plated rocket pods suspended below.
                armour(
                    &mut m,
                    V(-0.043, 0.282 * s, 0.116),
                    V(0.34, 0.339, 0.084),
                    HOUSE,
                );
                let pod = |x| V(x, 0.329 * s, 0.068);
                m.rod(pod(-0.184), pod(0.195), 0.096, FORGED);
                m.rod(pod(-0.093), pod(0.123), 0.102, HOUSE);
                m.rod(pod(0.184), pod(0.205), 0.082, PIT);
                for i in 0..4 {
                    let d = V(
                        0.0,
                        if i < 2 { 0.032 } else { -0.032 },
                        if i % 2 == 0 { 0.032 } else { -0.032 },
                    );
                    m.cone(pod(0.202) + d, pod(0.254) + d, 0.026, 0.01, OXIDE);
                }
            }
            gun(
                &mut m,
                V(0.26, 0.0, 0.01),
                V(1.0, 0.0, -0.08).unit(),
                0.32,
                0.028,
            );
            let mast = |z| V(-0.024, 0.0, z);
            m.rod(mast(0.28), mast(0.549), 0.054, BARREL);
            m.cone(mast(0.314), mast(0.424), 0.112, 0.064, FORGED);
            for i in 0..4 {
                let d = X.yaw(i as f32 * std::f32::consts::FRAC_PI_2 + 0.5);
                let tip = |t| mast(0.543 + 0.024 * t) + d.times(t);
                let blade = (d.cross(Z), Z);
                m.rod(tip(0.0), tip(0.18), 0.033, CHROME);
                m.block(
                    (tip(0.132), tip(0.658)),
                    blade,
                    (0.058, 0.017),
                    (0.039, 0.016),
                    GUNMETAL,
                );
                m.block(
                    (tip(0.604), tip(0.646)),
                    blade,
                    (0.044, 0.019),
                    (0.042, 0.019),
                    IVORY,
                );
                m.block(
                    (tip(0.649), tip(0.716)),
                    blade,
                    (0.04, 0.018),
                    (0.035, 0.016),
                    BOOM,
                );
            }
            m.rod(mast(0.506), mast(0.58), 0.094, GUNMETAL);
            m.cone(mast(0.571), mast(0.634), 0.091, 0.049, FORGED);
            m.ball(mast(0.635), V(0.042, 0.042, 0.018), HOUSE);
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
                block(&mut m, V(0.20, 0.0, z + 0.02), V(0.10, 0.24, 0.13), BARREL);
                gun(&mut m, V(0.20, 0.0, z + 0.09), X, 0.50, 0.056);
                hatch(&mut m, V(-0.06, 0.05, z + 0.21), 0.065, PLATE);
            } else {
                m.rod(V(0.0, 0.0, z - 0.05), V(0.0, 0.0, z + 0.06), 0.12, BARREL);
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
                        m.rod(f, f + d.times(0.20), 0.045, BARREL);
                        m.rod(f, f + d.times(0.50), 0.023, FORGED.dim(0.75));
                        m.cone(f + d.times(0.45), f + d.times(0.54), 0.028, 0.044, BARREL);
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
    legs_in(at, hip, foot, h, r, [PATINA, BARREL, COPPER])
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
                // Armoured thigh and a cast knuckle. Leave the bright pin
                // and the steel piston exposed as the leg swings past.
                m.ball(a, V(r * 1.2, r * 1.2, r * 1.2), JOINT);
                m.cone(a, knee, r * 1.12, r * 1.34, thigh);
                let pin = |t| knee + X.times(r * t);
                m.rod(pin(-1.34), pin(1.34), r * 1.36, JOINT);
                m.rod(pin(-0.74), pin(0.74), r * 1.45, BRASS);
                for d in SIDES {
                    m.rod(pin(1.26 * d), pin(1.48 * d), r * 1.1, BARREL);
                    m.rod(pin(1.44 * d), pin(1.68 * d), r * 0.76, IVORY);
                }
                let shin_at = |t| knee + (toe - knee).times(t);
                m.cone(shin_at(0.12), toe, r * 1.06, r * 0.96, shin);
                m.cone(shin_at(0.23), shin_at(0.57), r * 1.49, r * 1.26, greave);
                m.rod(shin_at(0.54), shin_at(0.63), r * 1.36, GUNMETAL);
                m.rod(shin_at(0.63), shin_at(0.83), r, BONE);
                let mid = (knee + toe).times(0.5);
                m.rod(
                    (a + knee).times(0.5) - V(0.0, 0.0, r),
                    mid,
                    r * 0.42,
                    BARREL,
                );
                m.cone(
                    toe - V(0.0, 0.0, 0.03),
                    toe + V(0.0, 0.0, 0.03),
                    r * 1.66,
                    r * 1.12,
                    JOINT,
                );
                m.cone(
                    toe,
                    toe + V(r * 0.36, r * s * 0.37, r * 1.02),
                    r * 1.35,
                    r * 0.7,
                    greave,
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
        ..Craft::default()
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
    m.cone(at(-1.2), at(0.5), r * 1.15, r * 1.35, BARREL);
    m.rod(at(0.2), at(0.58), r * 1.45, BRASS);
    m.rod(at(0.5), at(0.62), r * 1.12, PIT);
    let side = V(0.0, r * 0.82, 0.0);
    m.rod(at(0.62) - side, at(0.62) + side, r * 0.44, SAP);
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
    m.cone(at(-1.0), at(0.4), r * 1.05, r * 1.30, BARREL);
    m.rod(at(0.2), at(0.50), r * 1.40, BRASS);
    m.rod(at(0.49), at(0.62), r * 1.14, JOINT);
    m.ball(at(0.55), V(r * 0.71, r, r), SAP);
    m.ball(
        at(1.13) + Z.times(r * 0.29),
        V(r * 0.16, r * 0.46, r * 0.29),
        LAMP,
    );
}

/// A tank driver's slit: one bar of light across the brow under an iron lid.
fn visor(m: &mut Model, c: V, half: f32, r: f32) {
    let side = V(0.0, half, 0.0);
    m.rod(c - side.times(1.25), c + side.times(1.25), r * 1.5, BARREL);
    let q = c + V(r * 1.15, 0.0, 0.0);
    m.rod(q - side, q + side, r * 0.77, SAP);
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
            m.ball(V(0.0, 0.0, 0.60), V(0.252, 0.252, 0.352), COPPER);
            ring(&mut m, V(0.0, 0.0, 0.744), (X, Y), 0.23, 0.033, SAP);
            for i in 0..6 {
                let d = X.yaw((i as f32 + 0.5) * std::f32::consts::FRAC_PI_3);
                let petal = |r, h| d.times(r) + Z.times(h);
                limb(
                    &mut m,
                    &[
                        petal(0.32, 0.56),
                        petal(0.32, 0.74),
                        petal(0.20, 0.94),
                        petal(0.05, 1.06),
                    ],
                    0.105,
                    0.045,
                    if i % 2 == 0 { HOUSE } else { PATINA },
                );
                // Each petal folds out on its own black iron hinge.
                let axle = d.cross(Z);
                let pin = |x| petal(0.373, 0.573) + axle.times(x);
                m.rod(pin(-0.137), pin(0.137), 0.068, GUNMETAL);
                m.rod(pin(-0.075), pin(0.075), 0.078, PALE);
                m.rod(petal(0.205, 0.936), petal(0.171, 0.966), 0.074, BARREL);
                m.rod(petal(0.152, 0.984), petal(0.073, 1.05), 0.068, PALE);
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
                eye(&mut m, V(0.565, 0.13 * s, 0.42), V(0.94, 0.0, -0.34), 0.068);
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
            // The harvester: three copper retorts on stilts, sucking ore
            // through a jointed trunk.
            cans(&mut m, V(0.20, -0.25, 0.22));
            m.taper(
                V(-0.54, -0.24, 0.12),
                V(0.98, 0.48, 0.13),
                [0.06, 0.10, 0.05, 0.05],
                PATINA,
            );
            for x in [-0.36, -0.08, 0.20] {
                m.ball(V(x, 0.0, 0.33), V(0.145, 0.22, 0.17), COPPER);
                m.rod(V(x, 0.0, 0.45), V(x, 0.0, 0.52), 0.080, BRASS);
                m.rod(V(x, 0.0, 0.51), V(x, 0.0, 0.535), 0.060, ORE);
                ring(&mut m, V(x, 0.0, 0.33), (Y, Z), 0.195, 0.024, BRASS);
            }
            // Its hopper is open and heaped with ore.
            m.taper(
                V(-0.46, -0.20, 0.44),
                V(0.70, 0.40, 0.12),
                [-0.03, -0.03, -0.03, -0.03],
                PATINA,
            );
            for (i, x) in [-0.34, -0.20, -0.06, 0.08, 0.17].into_iter().enumerate() {
                let y = [0.05, -0.06, 0.03, -0.04, 0.05][i];
                let z = 0.120 - 0.012 * (i as f32 - 2.0).abs();
                m.boulder(V(x, y, 0.56), V(0.125, 0.150, z), 31 + i as i32, ORE);
            }
            nuggets(&mut m, V(-0.125, 0.0, 0.62), V(0.58, 0.30, 0.12), 64);
            // Cast rails round the hopper and flasks beneath the rim.
            for s in SIDES {
                m.rod(
                    V(-0.48, 0.224 * s, 0.517),
                    V(0.267, 0.224 * s, 0.517),
                    0.074,
                    HOUSE,
                );
                tank(
                    &mut m,
                    V(-0.282, 0.23 * s, 0.294),
                    V(0.086, 0.23 * s, 0.294),
                    0.059,
                );
                for x in [-0.444, 0.194] {
                    let cuff = |k: f32| V(x + k, 0.221 * s, 0.517);
                    m.rod(cuff(-0.011), cuff(0.054), 0.084, BARREL);
                    m.rod(cuff(0.0), cuff(0.034), 0.086, PALE);
                }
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
            port(&mut m, V(0.50, 0.0, 0.30), X, 0.094);
            limb(
                &mut m,
                &[
                    V(0.30, 0.0, 0.42),
                    V(0.52, 0.0, 0.52),
                    V(0.72, 0.0, 0.40),
                    V(0.76, 0.0, 0.08),
                ],
                0.062,
                0.077,
                BRASS,
            );
            m.rod(V(0.52, -0.079, 0.52), V(0.52, 0.079, 0.52), 0.082, JOINT);
            m.rod(V(0.72, -0.086, 0.402), V(0.72, 0.086, 0.402), 0.090, COPPER);
            m.rod(V(0.72, -0.102, 0.402), V(0.72, 0.102, 0.402), 0.051, BONE);
            for z in [0.153, 0.246] {
                let c = V(0.767 - 0.123 * z, 0.0, z);
                m.rod(c, c + Z.times(0.046), 0.092, JOINT);
            }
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
                    0.059,
                    [PATINA, LIMB, COPPER],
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
                m.ball(V(-0.19, 0.108 * s, 0.21), V(0.456, 0.186, 0.177), HOUSE);
                m.ball(V(-0.51, 0.085 * s, 0.175), V(0.19, 0.167, 0.147), PATINA);
                limb(
                    &mut m,
                    &[
                        V(-0.608, 0.138 * s, 0.211),
                        V(-0.412, 0.253 * s, 0.253),
                        V(-0.101, 0.269 * s, 0.269),
                        V(0.159, 0.185 * s, 0.257),
                    ],
                    0.029,
                    0.027,
                    BRASS,
                );
            }
            limb(
                &mut m,
                &[
                    V(-0.601, 0.0, 0.252),
                    V(-0.333, 0.0, 0.362),
                    V(-0.125, 0.0, 0.37),
                    V(0.045, 0.0, 0.329),
                ],
                0.032,
                0.027,
                BRASS,
            );
            m.rod(V(0.10, 0.0, 0.155), V(0.155, 0.0, 0.155), 0.165, GUNMETAL);
            // A flask of sap glows in its tail.
            tank(&mut m, V(-0.70, 0.0, 0.17), V(-0.54, 0.0, 0.17), 0.075);
            m.ball(V(0.21, 0.0, 0.17), V(0.145, 0.150, 0.105), PATINA);
            visor(&mut m, V(0.338, 0.0, 0.231), 0.139, 0.049);
            for s in SIDES {
                // The jaws.
                limb(
                    &mut m,
                    &[
                        V(0.28, 0.12 * s, 0.13),
                        V(0.42, 0.13 * s, 0.12),
                        V(0.50, 0.05 * s, 0.11),
                    ],
                    0.041,
                    0.021,
                    BONE,
                );
                m.rod(
                    V(-0.52, 0.09 * s, 0.13),
                    V(-0.64, 0.09 * s, 0.15),
                    0.036,
                    COPPER,
                );
            }
            let mut t = Model::new();
            // The gun sits on its shoulders in a ball mount.
            t.ball(V(0.065, 0.0, 0.37), V(0.159, 0.142, 0.117), PATINA);
            t.rod(V(0.065, 0.0, 0.31), V(0.065, 0.0, 0.351), 0.146, GUNMETAL);
            hatch(&mut t, V(0.032, 0.0, 0.469), 0.057, BRASS);
            gun(
                &mut t,
                V(0.117, 0.0, 0.403),
                V(0.88, 0.0, 0.365),
                0.388,
                0.046,
            );
            let mut small = walker(
                m,
                legs_in(
                    &[-0.40, -0.12, 0.16],
                    0.15,
                    0.64,
                    0.20,
                    0.046,
                    [PATINA, LIMB, PALE],
                ),
                Some(t),
            );
            // Hardly higher than a man.
            for part in &mut small.body {
                part.model = part.model.scale(0.86);
                part.pivot = part.pivot.times(0.86);
            }
            small.turret = small.turret.map(|t| t.scale(0.86));
            return small;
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
            for (x, k) in [(-0.29, 0.81), (0.15, 0.91)] {
                m.ball(V(x, 0.0, 0.334), V(0.119, 0.557 * k, 0.197 * k), HOUSE);
            }
            for s in SIDES {
                port(&mut m, V(0.43, 0.079 * s, 0.35), X, 0.058);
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
                m.ball(V(0.68, 0.49 * s, 0.26), V(0.22, 0.185, 0.175), HOUSE);
                m.ball(V(0.58, 0.50 * s, 0.25), V(0.14, 0.148, 0.148), MOSS);
                let hinge = V(0.49, 0.539 * s, 0.337);
                m.rod(hinge, hinge + Z.times(0.058), 0.105, JOINT);
                m.rod(hinge + Z.times(0.057), hinge + Z.times(0.075), 0.078, BRASS);
                m.ball(hinge + Z.times(0.071), V(0.048, 0.048, 0.025), PALE);
                // Two blades, staggered so the inner jaw is visible from
                // above. A chisel point catches the light on each one.
                for (y, k, dx, dy) in [(0.62, 0.086, 1.14, 0.51), (0.35, 0.073, 1.084, 0.413)] {
                    let elbow = V(0.962, (y + 0.01) * s, 0.24);
                    let tip = V(dx, dy * s, 0.216);
                    limb(&mut m, &[V(0.74, y * s, 0.25), elbow, tip], k, 0.018, BONE);
                    m.cone(elbow, tip, k * 0.68, 0.015, IVORY);
                    m.rod(V(0.784, y * s, 0.25), V(0.853, y * s, 0.247), k, JOINT);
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
                tank(
                    &mut m,
                    V(-0.251, 0.395 * s, 0.431),
                    V(0.064, 0.395 * s, 0.431),
                    0.064,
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
            t.rod(V(-0.13, 0.0, 0.54), V(-0.08, 0.0, 0.54), 0.199, GUNMETAL);
            hatch(&mut t, V(-0.115, 0.0, 0.694), 0.090, PATINA);
            visor(&mut t, V(0.058, 0.0, 0.66), 0.065, 0.024);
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
            t.rod(V(0.292, 0.0, 0.58), V(0.424, 0.0, 0.58), 0.10, SAP);
            t.rod(V(0.64, 0.0, 0.60), V(0.78, 0.0, 0.605), 0.105, GUNMETAL);
            t.rod(V(0.704, 0.0, 0.60), V(0.77, 0.0, 0.605), 0.116, PALE);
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
                    [MOSS, LIMB, PATINA],
                ),
                Some(t),
            );
        }
        "VCTHORN" => {
            // The air watch: a sheaf of harpoons on a four-legged stand.
            m.rod(V(0.0, 0.0, 0.22), V(0.0, 0.0, 0.34), 0.25, PALE);
            m.rod(V(0.0, 0.0, 0.24), V(0.0, 0.0, 0.345), 0.294, PATINA);
            ring(&mut m, V(0.0, 0.0, 0.231), (X, Y), 0.267, 0.029, BRASS);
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
            eye(&mut m, V(0.38, 0.0, 0.27), X, 0.076);
            let mut t = Model::new();
            t.rod(V(0.0, 0.0, 0.33), V(0.0, 0.0, 0.38), 0.17, BRASS);
            // Ribbed blast plates to both sides, a flask of gas behind.
            for s in SIDES {
                t.ball(V(-0.032, 0.221 * s, 0.457), V(0.297, 0.13, 0.155), HOUSE);
                t.rod(
                    V(-0.058, 0.306 * s, 0.445),
                    V(-0.058, 0.359 * s, 0.445),
                    0.095,
                    JOINT,
                );
                t.rod(
                    V(-0.058, 0.345 * s, 0.445),
                    V(-0.058, 0.373 * s, 0.445),
                    0.064,
                    BRASS,
                );
                t.ball(V(-0.058, 0.369 * s, 0.445), V(0.043, 0.021, 0.043), SAP);
                limb(
                    &mut t,
                    &[
                        V(-0.25, 0.267 * s, 0.549),
                        V(-0.043, 0.269 * s, 0.609),
                        V(0.181, 0.251 * s, 0.55),
                    ],
                    0.022,
                    0.029,
                    PALE,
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
                    let f = V(-0.02 + 0.091 * u, 0.143 * v, 0.44);
                    let d = (d + V(0.15 * u, 0.245 * v, 0.0)).unit();
                    let p = |t| f + d.times(t);
                    t.rod(f, p(0.266), 0.068, COPPER);
                    t.rod(p(0.245), p(0.31), 0.075, BRASS);
                    t.rod(p(0.31), p(0.423), 0.042, JOINT);
                    t.rod(p(0.369), p(0.425), 0.057, SAP);
                    t.cone(p(0.418), p(0.681 - 0.048 * v.abs()), 0.071, 0.009, IVORY);
                }
            }
            return walker(
                m,
                legs_in(
                    &[-0.181, 0.188],
                    0.205,
                    0.48,
                    0.259,
                    0.055,
                    [PATINA, LIMB, PATINA],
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
            m.rod(V(-0.10, -0.128, 0.52), V(-0.10, 0.128, 0.52), 0.375, HOUSE);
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
                m.rod(
                    V(-0.10, 0.492 * s, 0.52),
                    V(-0.10, 0.55 * s, 0.52),
                    0.103,
                    HOUSE,
                );
                m.ball(V(-0.10, 0.56 * s, 0.52), V(0.065, 0.044, 0.065), SAP);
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
                m.rod(q(0.06), q(0.321), 0.051, BRONZE);
                m.rod(q(0.246), q(0.316), 0.058, BRASS);
                m.rod(q(0.312), q(0.49), 0.036, PALE);
            }
            m.rod(p(0.42), p(0.64), 0.210, GUNMETAL);
            m.rod(p(0.43), p(0.59), 0.227, HOUSE);
            m.rod(p(0.59), p(0.641), 0.229, BRASS);
            m.rod(p(0.63), p(0.656), 0.190, PIT);
            m.rod(p(0.65), p(0.672), 0.097, SAP);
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
                m.rod(V(x, 0.0, 0.22), V(x + 0.17, 0.0, 0.22), 0.255 * k, PATINA);
                // A saddle of plate in the owner's paint on every hoop.
                armour(
                    &mut m,
                    V(x + 0.07, 0.0, 0.368 * k),
                    V(0.187, 0.413 * k, 0.145),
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
                    if i % 2 == 0 {
                        continue;
                    }
                    let y = 0.250 * k * s;
                    m.rod(
                        V(x + 0.08, y, 0.26),
                        V(x + 0.08, y + 0.018 * s, 0.26),
                        0.070,
                        BRASS,
                    );
                    m.rod(
                        V(x + 0.08, y, 0.26),
                        V(x + 0.08, y + 0.024 * s, 0.26),
                        0.050,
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
                // Exhaust cowls and the safety rails of the ramp.
                let pipe = |t: f32| V(-0.40 - 0.09 * t, 0.112 * s, 0.417 + 0.216 * t);
                m.rod(pipe(0.0), pipe(0.9), 0.043, COPPER);
                m.rod(pipe(0.79), pipe(1.0), 0.058, BRASS);
                m.rod(pipe(0.99), pipe(1.03), 0.037, PIT);
                m.rod(
                    V(-0.50, 0.183 * s, 0.141),
                    V(-0.80, 0.172 * s, 0.04),
                    0.025,
                    JOINT,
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
            hatch(&mut m, V(0.33, 0.0, 0.587), 0.065, BRASS);
            for s in SIDES {
                // This walker is amphibious. Four saddles sling a pontoon
                // outside the feet, leaving a gap for each paddle stroke.
                let ski = |x, y, z| V(x, s * y, z);
                let keel = [
                    ski(-0.664, 0.366, 0.083),
                    ski(-0.520, 0.411, 0.055),
                    ski(0.530, 0.411, 0.055),
                    ski(0.728, 0.363, 0.124),
                ];
                limb(&mut m, &keel, 0.062, 0.065, RUBBER);
                m.rod(
                    keel[1] + Z.times(0.025),
                    keel[2] + Z.times(0.025),
                    0.052,
                    MOSS,
                );
                for x in [-0.44, -0.12, 0.21, 0.52] {
                    let strap = |u| ski(x + u, 0.412, 0.072);
                    m.rod(ski(x, 0.21, 0.193), strap(0.0), 0.042, GUNMETAL);
                    m.rod(strap(-0.049), strap(0.049), 0.081, BRASS);
                    m.rod(strap(-0.023), strap(0.023), 0.085, BONE);
                    m.rod(ski(x, 0.477, 0.087), ski(x, 0.502, 0.087), 0.028, JOINT);
                }
                m.rod(keel[2], keel[3], 0.067, HOUSE);
                // Blue steel exposed at the tips where the rubber ends.
                for (a, b) in [(0, 1), (3, 2)] {
                    let tip = keel[a] - Z.times(0.038);
                    m.cone(tip, keel[b] - Z.times(0.047), 0.037, 0.025, SKY);
                }
                gun(
                    &mut m,
                    V(0.402, 0.062 * s, 0.536),
                    V(0.985, 0.0, 0.17),
                    0.373,
                    0.026,
                );
            }
            return walker(
                m,
                legs_in(
                    &[-0.38, -0.17, 0.05, 0.26, 0.48],
                    0.20,
                    0.352,
                    0.176,
                    0.046,
                    [PATINA, LIMB, MOSS],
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
                if i % 2 == 1 {
                    let collar = |t| p + (q - p).times(t);
                    m.rod(collar(-0.18), collar(0.21), r * 1.14, JOINT);
                    m.rod(collar(-0.09), collar(0.098), r * 1.16, BRASS);
                }
                if i > 0 {
                    // The comb of fins.
                    let up = V(0.0, 0.0, r * 0.8);
                    let fin = |t| {
                        p + up
                            + V(
                                0.036 - 0.098 * t,
                                0.0,
                                t * (0.092 + 0.116 * (i as f32 * 0.29).sin()),
                            )
                    };
                    m.block(
                        (fin(0.0), fin(1.0)),
                        (X, Y),
                        (0.081, 0.032),
                        (0.029, 0.016),
                        PATINA,
                    );
                    m.rod(fin(0.73), fin(1.0), 0.026, BONE);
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
            // End-on, the brow carries the colour hidden by the head.
            m.ball(c + V(0.025, 0.0, 0.09), V(0.218, 0.238, 0.142), HOUSE);
            m.ball(c + V(0.184, 0.0, 0.025), V(0.098, 0.149, 0.055), MOSS);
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
            windscreen(&mut m, c + V(0.037, 0.0, 0.227), 0.18, 0.077, BRASS);
            armour(
                &mut m,
                c + V(-0.077, 0.0, 0.282),
                V(0.239, 0.226, 0.061),
                HOUSE,
            );
            for s in SIDES {
                bow_wave(
                    &mut m,
                    c + V(0.26, 0.03 * s, -0.11),
                    c + V(0.10, 0.258 * s, -0.11),
                    c + V(-0.16, 0.33 * s, -0.12),
                );
                eye(&mut m, c + V(0.205, 0.132 * s, 0.09), X, 0.071);
                // Copper horns bow outward to the arc between their tips.
                limb(
                    &mut m,
                    &[
                        c + V(-0.05, 0.11 * s, 0.10),
                        c + V(-0.02, 0.33 * s, 0.26),
                        c + V(0.04, 0.30 * s, 0.46),
                        c + V(0.08, 0.13 * s, 0.57),
                    ],
                    0.073,
                    0.054,
                    COPPER,
                );
                let shoulder = c + V(-0.02, 0.33 * s, 0.26);
                m.ball(shoulder, V(0.086, 0.086, 0.086), BRASS);
                m.rod(
                    shoulder + V(0.009, -0.005 * s, 0.04),
                    shoulder + V(0.04, -0.02 * s, 0.129),
                    0.071,
                    PALE,
                );
                m.ball(c + V(0.08, 0.128 * s, 0.57), V(0.071, 0.071, 0.071), BRASS);
            }
            m.ball(c + V(0.08, 0.0, 0.57), V(0.105, 0.105, 0.105), SAP);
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
            m.rod(V(-0.26, 0.0, 0.561), V(-0.26, 0.0, 0.70), 0.173, HOUSE);
            m.rod(V(-0.26, 0.0, 0.699), V(-0.26, 0.0, 0.788), 0.15, GLASS);
            hatch(&mut m, V(-0.196, 0.0, 0.833), 0.082, PATINA);
            for s in SIDES {
                eye(&mut m, V(-0.052, 0.065 * s, 0.75), X, 0.043);
            }
            m.rod(V(-0.289, 0.03, 0.82), V(-0.289, 0.03, 1.08), 0.024, BRASS);
            eye(&mut m, V(-0.256, 0.03, 1.08), X, 0.041);
            // It shoulders the water aside.
            for s in SIDES {
                bow_wave(
                    &mut m,
                    V(0.60, 0.10 * s, 0.0),
                    V(0.34, 0.435 * s, 0.01),
                    V(-0.53, 0.375 * s, 0.0),
                );
                stern_wash(&mut m, -0.835, 0.212 * s);
            }
            // A band across the crown keeps the bow recognisable when
            // the conning tower hides the flank and tail markings.
            m.rod(V(0.174, 0.0, 0.18), V(0.338, 0.0, 0.18), 0.304, HOUSE);
            for x in [0.163, 0.347] {
                ring(&mut m, V(x, 0.0, 0.18), (Y, Z), 0.293, 0.026, BRASS);
            }
            // The great window.
            ring(
                &mut m,
                V(0.448, 0.0, 0.232),
                (Y, V(-0.34, 0.0, 0.94)),
                0.221,
                0.059,
                HOUSE,
            );
            ring(
                &mut m,
                V(0.50, 0.0, 0.24),
                (Y, V(-0.34, 0.0, 0.94)),
                0.155,
                0.040,
                BRASS,
            );
            m.ball(V(0.48, 0.0, 0.235), V(0.10, 0.145, 0.145), SAP);
            // Riveted ribs divide the observation dome.
            for d in [Y, V(-0.34, 0.0, 0.94)] {
                let arch: Vec<_> = (0..=8)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::PI / 8.0;
                        V(0.51, 0.0, 0.24)
                            + d.times(0.16 * a.cos())
                            + V(0.095, 0.0, 0.032).times(a.sin())
                    })
                    .collect();
                limb(&mut m, &arch, 0.017, 0.017, BRASS);
            }
            for s in SIDES {
                port(&mut m, V(0.29, 0.228 * s, 0.331), V(0.0, s, 0.0), 0.055);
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
                        m.ball(*p + Z.times(0.062), V(0.042, 0.042, 0.023), BRASS);
                    }
                    m.cone(
                        line[3],
                        line[3] + V(0.10, -0.05 * s, 0.03),
                        0.036,
                        0.006,
                        BONE,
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
            m.ball(V(0.322, 0.0, 0.178), V(0.168, 0.151, 0.117), MOSS);
            m.ball(V(0.208, 0.0, 0.246), V(0.163, 0.12, 0.097), PATINA);
            m.ball(V(0.267, 0.0, 0.261), V(0.116, 0.101, 0.082), GLASS);
            m.ball(V(0.284, 0.0, 0.312), V(0.047, 0.077, 0.028), SKY);
            for x in [-0.36, -0.22, -0.08, 0.073] {
                m.rod(
                    V(x, 0.0, 0.164),
                    V(x + 0.036, 0.0, 0.164),
                    0.128 + 0.105 * x,
                    BRASS,
                );
            }
            for s in SIDES {
                gun(&mut m, V(0.338, 0.1 * s, 0.112), X, 0.289, 0.031);
                port(
                    &mut m,
                    V(0.423, 0.093 * s, 0.208),
                    V(0.84, 0.542 * s, 0.0),
                    0.078,
                );
                // Each panel stretches between two ribs. Its leading and
                // trailing edges follow separate curves, like a moth's wing.
                let rib = |t: f32| {
                    let front = 0.309 - 0.31 * t * t;
                    let back = -0.39 - 0.09 * (t * std::f32::consts::PI).sin() + 0.174 * t * t;
                    let p = V(
                        (front + back) * 0.5,
                        s * (0.082 + 0.657 * t),
                        0.219 + 0.101 * t,
                    );
                    (p, (front - back) * 0.5)
                };
                let edge = |t, side| {
                    let (p, r) = rib(t);
                    p + X.times(r * side)
                };
                for (a, b, tone) in [
                    (0.0, 0.23, MOSS),
                    (0.23, 0.46, PATINA),
                    (0.46, 0.71, HOUSE),
                    (0.71, 0.879, HOUSE),
                    (0.879, 1.0, PALE),
                ] {
                    let ((p, l), (q, r)) = (rib(a), rib(b));
                    m.block((p, q), (X, Z), (l, 0.026), (r, 0.026), tone);
                    m.rod(edge(a, 1.0), edge(b, 1.0), 0.034, BRASS);
                    m.rod(edge(a, -1.0), edge(b, -1.0), 0.023, JOINT);
                }
                // Vents at the roots feed three pale veins.
                let joint = edge(0.187, 0.47) + Z.times(0.027);
                m.ball(joint, V(0.087, 0.083, 0.055), BRASS);
                m.ball(joint + Z.times(0.037), V(0.067, 0.066, 0.035), SAP);
                for (t, u) in [(0.306, -0.998), (0.676, -0.98), (0.989, 0.71)] {
                    let tip = edge(t, u) + Z.times(0.027);
                    m.cone(joint, tip, 0.025, 0.014, PALE);
                }
                let mark = rib(0.73).0 + Z.times(0.024);
                m.ball(mark, V(0.093, 0.073, 0.016), JOINT);
                m.ball(mark + Z.times(0.01), V(0.058, 0.048, 0.019), BRASS);
                m.ball(mark + Z.times(0.024), V(0.034, 0.032, 0.015), SAP);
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
                    V(-0.179, 0.286 * s, 0.163),
                    V(0.124, 0.286 * s, 0.163),
                    0.071,
                );
                let probe = V(0.536, 0.168 * s, 0.382);
                limb(
                    &mut m,
                    &[
                        V(0.364, 0.041 * s, 0.242),
                        V(0.454, 0.053 * s, 0.337),
                        probe,
                    ],
                    0.024,
                    0.015,
                    BRASS,
                );
                m.ball(probe, V(0.035, 0.034, 0.03), BOOM);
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
            m.ball(V(0.195, 0.0, 0.189), V(0.176, 0.145, 0.138), GLASS);
            m.ball(V(0.252, 0.0, 0.244), V(0.082, 0.124, 0.076), SKY);
            ring(&mut m, V(0.139, 0.0, 0.18), (Y, Z), 0.139, 0.027, BRASS);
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
                let hub = V(-0.04, 0.18 * s, 0.36);
                port(
                    &mut m,
                    V(0.30, 0.072 * s, 0.167),
                    V(0.87, 0.49 * s, 0.0),
                    0.064,
                );
                // Four teardrop vanes on a pair of articulated drive heads.
                for (x, y) in [(0.263, 0.671), (-0.435, 0.573)] {
                    let span = V(x, s * y, 0.417) - hub;
                    let side = Z.cross(span).unit();
                    let at = |t| hub + span.times(t);
                    let width = |t: f32| 0.033 + 0.062 * (t * std::f32::consts::PI).sin();
                    for (a, b, tone) in [
                        (0.0, 0.30, GUNMETAL),
                        (0.30, 0.59, HOUSE),
                        (0.59, 0.86, HOUSE),
                        (0.86, 1.0, PALE),
                    ] {
                        m.block(
                            (at(a), at(b)),
                            (side, Z),
                            (width(a), 0.022),
                            (width(b), 0.022),
                            tone,
                        );
                        m.rod(
                            at(a) + side.times(width(a)),
                            at(b) + side.times(width(b)),
                            0.017,
                            BRASS,
                        );
                    }
                    m.rod(
                        at(0.17) + Z.times(0.023),
                        at(0.876) + Z.times(0.023),
                        0.016,
                        BONE,
                    );
                    m.rod(
                        at(0.246) + Z.times(0.024),
                        at(0.384) + Z.times(0.024),
                        0.019,
                        SAP,
                    );
                }
                m.rod(hub - Z.times(0.041), hub + Z.times(0.054), 0.096, RUBBER);
                m.rod(hub + Z.times(0.049), hub + Z.times(0.079), 0.071, JOINT);
                m.ball(hub + Z.times(0.079), V(0.042, 0.042, 0.025), PALE);
                gun(&mut m, V(0.02, 0.123 * s, 0.05), X, 0.476, 0.03);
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
