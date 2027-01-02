//! The buildings: three building styles, one per side, and the shapes of
//! every role in each, plus the unaligned buildings of the maps.
//!
//! Models stand on a foundation whose top corner is the origin (S-0108
//! claim 8), x along its width and y along its height, in cells.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::buildup::Build;
use crate::solid::{HOUSE as PAINT, Mat, Model, Pattern, V, eye, glow, mat, soft};
use crate::stencil::{self, Mark, Place};

mod choir;
mod kiln;
mod meridian;

/// A side's building style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// The Meridian Compact: naval grey drums, radomes and lenses.
    Meridian,
    /// The Kiln Combine: riveted iron, brick, chimneys and furnaces.
    Kiln,
    /// The Verdant Choir: green copper boilers, brass pipes and acid.
    Choir,
}

/// What a building is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Construction yard.
    Yard,
    /// Power plant.
    Power,
    /// Ore refinery.
    Refinery,
    /// Infantry factory.
    Barracks,
    /// Vehicle factory.
    Factory,
    /// Radar.
    Radar,
    /// Technology centre.
    Lab,
    /// Aircraft pad.
    Pad,
    /// Shipyard.
    Dock,
    /// Repair depot.
    Depot,
    /// Base defence against ground units (the turret is a voxel model).
    Gun,
    /// Base defence against aircraft (the turret is a voxel model).
    Flak,
    /// Heavy base defence.
    Heavy,
    /// The building of the striking superweapon.
    Strike,
    /// The building of the supporting superweapon.
    Support,
    /// Economy building.
    Mint,
}

/// A side's materials.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Main walls.
    pub wall: Mat,
    /// Roofs.
    pub roof: Mat,
    /// Machinery and trim.
    pub trim: Mat,
    /// Paving.
    pub floor: Mat,
    /// Lights.
    pub light: Mat,
    /// Dark openings.
    pub dark: Mat,
}

impl Style {
    /// Its materials.
    pub fn look(self) -> Look {
        match self {
            Style::Meridian => Look {
                wall: mat(0.52, 0.55, 0.57).with(Pattern::Hull(0.27)),
                roof: mat(0.35, 0.41, 0.47).metal(0.8).with(Pattern::Hull(0.24)),
                trim: mat(0.34, 0.37, 0.41),
                floor: soft(0.37, 0.42, 0.47).with(Pattern::Panels(0.33)),
                light: glow(0.35, 1.0, 0.95),
                dark: soft(0.05, 0.06, 0.08),
            },
            Style::Kiln => Look {
                wall: soft(0.50, 0.30, 0.21).with(Pattern::Bricks(0.085)),
                roof: mat(0.36, 0.35, 0.34).with(Pattern::Ribs(0.12)),
                trim: mat(0.27, 0.27, 0.29),
                floor: soft(0.38, 0.35, 0.31).with(Pattern::Panels(0.34)),
                light: glow(1.0, 0.38, 0.08),
                dark: soft(0.05, 0.04, 0.04),
            },
            Style::Choir => Look {
                wall: mat(0.18, 0.31, 0.28).with(Pattern::Hull(0.24)),
                roof: mat(0.46, 0.25, 0.14).metal(0.8),
                trim: mat(0.24, 0.27, 0.26).with(Pattern::Ribs(0.09)),
                floor: soft(0.19, 0.22, 0.20).with(Pattern::Panels(0.26)),
                light: glow(0.45, 1.0, 0.30),
                dark: soft(0.03, 0.05, 0.04),
            },
        }
    }
}

/// A cluster of ore crystals.
pub fn crystals(m: &mut Model, at: V, s: f32, tone: Mat, seed: i32) {
    for i in 0..5 {
        let n = |k: i32| crate::solid::noise(i, k, seed);
        let foot = at + V((n(1) - 0.5) * s, (n(2) - 0.5) * s, 0.0);
        let lean = V(
            (n(3) - 0.5) * 0.5 * s,
            (n(4) - 0.5) * 0.5 * s,
            s * (0.45 + 0.6 * n(5)),
        );
        m.cone(foot, foot + lean, s * 0.17, s * 0.02, tone);
    }
}

/// A ring of radius `r` and thickness `k` about `c`, in the plane of the
/// unit vectors `u` and `v`.
pub fn ring(m: &mut Model, c: V, (u, v): (V, V), r: f32, k: f32, tone: Mat) {
    let n = 20;
    let p = |i: i32| {
        let a = i as f32 * std::f32::consts::TAU / n as f32;
        c + u.times(r * a.cos()) + v.times(r * a.sin())
    };
    for i in 0..n {
        m.rod(p(i), p(i + 1), k, tone);
        m.ball(p(i), V(k, k, k), tone);
    }
}

pub(super) const X: V = V(1.0, 0.0, 0.0);
pub(super) const Y: V = V(0.0, 1.0, 0.0);
pub(super) const Z: V = V(0.0, 0.0, 1.0);

/// A tapering limb through `points`.
pub fn limb(m: &mut Model, points: &[V], r0: f32, r1: f32, tone: Mat) {
    let n = points.len().max(2) - 1;
    let r = |i: usize| r0 + (r1 - r0) * i as f32 / n as f32;
    for i in 0..n {
        m.cone(points[i], points[i + 1], r(i), r(i + 1), tone);
        let k = r(i + 1);
        m.ball(points[i + 1], V(k, k, k), tone);
    }
}

/// A pile of loose stuff.
pub(super) fn heap(m: &mut Model, at: V, r: f32, h: f32, tone: Mat) {
    m.cone(
        at,
        at + V(0.0, 0.0, h),
        r,
        r * 0.15,
        tone.with(Pattern::Mottle(0.05)),
    );
    m.cone(
        at + V(r * 0.6, r * 0.25, 0.0),
        at + V(r * 0.6, r * 0.25, h * 0.6),
        r * 0.6,
        r * 0.08,
        tone.with(Pattern::Mottle(0.06)),
    );
}

/// Raw ore.
pub const ORE: Mat = soft(0.70, 0.52, 0.20);
pub(super) const GLASS: Mat = mat(0.08, 0.16, 0.23).metal(1.0);
/// Yellow and black warning paint.
pub const HAZARD: Mat = mat(0.68, 0.50, 0.13).with(Pattern::Hazard(0.14));
/// Paint in the owner's colour, in riveted plates.
pub const HOUSE: Mat = PAINT.with(Pattern::Hull(0.21));
pub(super) const COAL: Mat = soft(0.13, 0.12, 0.13);

/// The Meridian Compact: round plans, grey drums under radomes, hoops and
/// lenses; nothing is crooked and nothing smokes.
/// What stands about at a service pad: drums, crates and gas bottles in a
/// loose row from `at` along `d`, each `s` large.
pub(super) fn stores(
    m: &mut Model,
    at: V,
    d: V,
    n: i32,
    s: f32,
    [drum, chest]: [Mat; 2],
    seed: i32,
) {
    let dark = soft(0.10, 0.10, 0.11);
    for i in 0..n {
        let q = |k: i32| crate::solid::noise(i, k, seed);
        let p = at + d.times(i as f32 * s * 1.25) + V(0.3 * s * q(1), 0.3 * s * q(2), 0.0);
        match (q(3) * 3.0) as i32 {
            0 => {
                m.rod(p, p + V(0.0, 0.0, 1.25 * s), 0.46 * s, drum);
                for z in [0.35, 0.85] {
                    m.rod(
                        p + V(0.0, 0.0, z * s),
                        p + V(0.0, 0.0, (z + 0.10) * s),
                        0.51 * s,
                        dark,
                    );
                }
            }
            1 => {
                m.slab(
                    p - V(0.45 * s, 0.45 * s, 0.0),
                    V(0.9 * s, 0.9 * s, 0.8 * s),
                    chest,
                );
                m.slab(
                    p + V(-0.48 * s, -0.10 * s, 0.0),
                    V(0.96 * s, 0.2 * s, 0.83 * s),
                    dark,
                );
                if q(4) > 0.4 {
                    m.slab(
                        p + V(-0.35 * s, -0.30 * s, 0.8 * s),
                        V(0.6 * s, 0.6 * s, 0.55 * s),
                        HOUSE,
                    );
                }
            }
            _ => {
                for j in [-0.25, 0.25] {
                    let b = p + V(j * s, -j * s, 0.0);
                    m.rod(b, b + V(0.0, 0.0, 1.5 * s), 0.24 * s, drum);
                    m.ball(b + V(0.0, 0.0, 1.5 * s), V(0.24, 0.24, 0.22).times(s), drum);
                    m.rod(
                        b + V(0.0, 0.0, 1.6 * s),
                        b + V(0.0, 0.0, 1.85 * s),
                        0.08 * s,
                        dark,
                    );
                }
            }
        }
    }
}

impl Role {
    /// Its foundation's width and height in cells.
    pub fn size(self) -> (i32, i32) {
        match self {
            Role::Yard | Role::Refinery | Role::Factory | Role::Dock | Role::Depot => (3, 3),
            Role::Gun | Role::Flak | Role::Heavy => (1, 1),
            _ => (2, 2),
        }
    }

    /// Its model in `style`; `t` from 0 to 1 is the phase of its moving
    /// parts.
    pub fn model(self, style: Style, t: f32) -> Model {
        let mut m = self.bare(style, t);
        paint_stencil(&mut m, style, self);
        m
    }

    /// The model without its number.
    fn bare(self, style: Style, t: f32) -> Model {
        let mut m = Model::new();
        let turn = t * std::f32::consts::TAU;
        let mut b = Build::complete(&mut m);
        build_role(&mut b, style, self, turn);
        m
    }
}

/// Builds a role's geometry into `b`, either complete or staged for buildup.
pub(crate) fn build_role(b: &mut Build<'_>, style: Style, role: Role, turn: f32) {
    match style {
        Style::Meridian => meridian::build(b, role, turn),
        Style::Kiln => kiln::build(b, role, turn),
        Style::Choir => choir::build(b, role, turn),
    }
}

/// Stamps the cached faction emblem onto `m` for `(style, role)`.
pub(crate) fn paint_stencil(m: &mut Model, style: Style, role: Role) {
    let mark = match style {
        Style::Meridian => Mark::globe(),
        Style::Kiln => Mark::hammer(),
        Style::Choir => Mark::eye(),
    };
    // The place is chosen once, so that a mark stays where it is while
    // parts move and walls fall.
    type Places = BTreeMap<(usize, usize), Option<Place>>;
    static PLACES: Mutex<Places> = Mutex::new(BTreeMap::new());
    let key = (style as usize, role as usize);
    let known = PLACES.lock().ok().and_then(|p| p.get(&key).copied());
    let at = known.unwrap_or_else(|| {
        let still = role.bare(style, 0.0);
        let at = stencil::place(&still, &[], &mark, (-1.0, eye()), &[0.075, 0.060, 0.050]);
        if let Ok(mut p) = PLACES.lock() {
            p.insert(key, at);
        }
        at
    });
    if let Some(at) = at {
        stencil::paint(m, &mark, at);
    }
}

/// The unaligned buildings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Civil {
    /// An ore pump that pays its owner.
    Pump,
    /// An infirmary that heals its owner's infantry.
    Infirmary,
    /// A workshop that mends its owner's vehicles.
    Workshop,
    /// A small house.
    Cottage,
    /// A block of flats.
    Flats,
    /// An office tower.
    Tower,
    /// A stepped block with roof gardens.
    Terrace,
    /// A round office tower.
    Rotunda,
    /// A farm.
    Farm,
    /// A water tower.
    Cistern,
    /// A temple ruin.
    Ruin,
    /// A lamp post.
    Lamp,
    /// A row of shops under awnings.
    Shop,
    /// A hotel on a corner.
    Hotel,
    /// A picture house.
    Cinema,
    /// A brick warehouse.
    Store,
    /// One of the others in another colour and turned the other way: which
    /// of [`TWINS`].
    Twin(u8),
}

/// The buildings of a town that come in a second kind, with the tint of it.
const TWINS: [(Civil, [f32; 3]); 6] = [
    (Civil::Flats, [1.12, 1.16, 1.20]),
    (Civil::Tower, [1.12, 1.06, 0.98]),
    (Civil::Shop, [0.92, 1.00, 1.10]),
    (Civil::Hotel, [1.04, 0.94, 0.86]),
    (Civil::Store, [1.12, 1.02, 0.92]),
    (Civil::Terrace, [1.06, 1.02, 0.96]),
];

/// Roof furniture on a flat roof at `at`: ventilators, ducts, a tank, a
/// skylight, aerials and a low parapet.
fn clutter(m: &mut Model, at: V, (w, h): (f32, f32), seed: i32) {
    let q = |k: i32| crate::solid::noise(k, 5, seed);
    let steel = mat(0.46, 0.48, 0.50);
    let dark = soft(0.10, 0.10, 0.11);
    let edge = mat(0.52, 0.49, 0.44);
    for (a, s) in [
        (V(0.0, 0.0, 0.0), V(w, 0.03, 0.07)),
        (V(0.0, h - 0.03, 0.0), V(w, 0.03, 0.05)),
        (V(0.0, 0.0, 0.0), V(0.03, h, 0.07)),
        (V(w - 0.03, 0.0, 0.0), V(0.03, h, 0.05)),
    ] {
        m.slab(at + a, s, edge);
    }
    let (long, short) = (w.max(h), w.min(h));
    let n = (long / 0.22) as i32;
    for i in 0..n {
        let u = (i as f32 + 0.5) / n as f32 * (long - 0.10) + 0.05;
        let v = short * (0.30 + 0.40 * q(i));
        let p = at + if w > h { V(u, v, 0.0) } else { V(v, u, 0.0) };
        match (q(i + 20) * 4.0) as i32 {
            0 => {
                // A box with a fan in its lid.
                m.slab(p + V(-0.07, -0.06, 0.0), V(0.14, 0.12, 0.11), steel);
                m.rod(p + V(0.0, 0.0, 0.10), p + V(0.0, 0.0, 0.118), 0.045, dark);
            }
            1 => {
                m.rod(p, p + V(0.0, 0.0, 0.13), 0.028, steel);
                m.ball(p + V(0.0, 0.0, 0.14), V(0.050, 0.050, 0.035), steel);
            }
            2 => {
                m.taper(
                    p + V(-0.08, -0.07, 0.0),
                    V(0.16, 0.14, 0.07),
                    [0.05; 4],
                    glow(1.0, 0.72, 0.18),
                );
            }
            _ => {
                m.rod(p, p + V(0.0, 0.0, 0.34), 0.012, dark);
                for z in [0.20, 0.26, 0.32] {
                    m.rod(p + V(-0.06, 0.0, z), p + V(0.06, 0.0, z), 0.009, dark);
                }
            }
        }
    }
}

impl Civil {
    /// All of them.
    pub const ALL: [Civil; 22] = [
        Civil::Pump,
        Civil::Infirmary,
        Civil::Workshop,
        Civil::Cottage,
        Civil::Flats,
        Civil::Tower,
        Civil::Terrace,
        Civil::Rotunda,
        Civil::Farm,
        Civil::Cistern,
        Civil::Ruin,
        Civil::Lamp,
        Civil::Shop,
        Civil::Hotel,
        Civil::Cinema,
        Civil::Store,
        Civil::Twin(0),
        Civil::Twin(1),
        Civil::Twin(2),
        Civil::Twin(3),
        Civil::Twin(4),
        Civil::Twin(5),
    ];
    /// Its foundation.
    pub fn size(self) -> (i32, i32) {
        match self {
            Civil::Lamp | Civil::Cistern | Civil::Cottage => (1, 1),
            _ => (2, 2),
        }
    }

    /// Whether infantry can garrison this building (`CanBeOccupied=yes`).
    pub fn occupiable(self) -> bool {
        !matches!(
            self,
            Civil::Pump | Civil::Infirmary | Civil::Workshop | Civil::Cistern | Civil::Lamp
        )
    }

    /// Where the occupants fire from, in pixels from the top corner of
    /// the foundation. The barn and warehouse have doors instead of windows.
    // spec: S-0313 claim 6, F3 (garrison muzzle points)
    pub(crate) fn firing_points(self) -> Vec<(i32, i32)> {
        match self {
            Civil::Cottage => vec![(-14, 1), (9, 5), (-7, 4), (16, 1)],
            Civil::Flats => vec![
                (7, -13),
                (-28, 1),
                (20, 4),
                (-11, -23),
                (-35, 7),
                (40, -5),
                (-9, 16),
                (14, 15),
            ],
            Civil::Tower => vec![
                (-12, -21),
                (12, -21),
                (-22, -9),
                (22, -9),
                (-6, -7),
                (6, -7),
                (-17, -31),
                (17, -31),
                (-28, 12),
                (28, 12),
            ],
            Civil::Terrace => vec![
                (-16, -4),
                (9, -18),
                (27, 8),
                (-25, 4),
                (-7, -23),
                (20, 11),
                (8, 6),
                (-19, 28),
            ],
            Civil::Rotunda => vec![
                (-11, -5),
                (11, -5),
                (-21, -10),
                (21, -10),
                (-5, -13),
                (5, -28),
                (-18, -21),
                (18, -21),
                (-15, 2),
                (12, 4),
            ],
            Civil::Farm => vec![(-16, 10), (-9, 23), (-7, 16), (-18, 17), (-14, 22)],
            Civil::Ruin => vec![(-24, 6), (12, 14), (23, 16), (-12, 9), (-35, 21), (0, -8)],
            Civil::Shop => vec![(-17, -14), (14, -8), (-34, 11), (33, -8), (-4, -7), (21, 7)],
            Civil::Hotel => vec![
                (-27, -7),
                (27, -7),
                (-11, -9),
                (11, -9),
                (-34, 8),
                (34, 8),
                (-6, -17),
                (6, -17),
            ],
            // The ticket windows under the marquee.
            Civil::Cinema => vec![(4, 37), (20, 29), (12, 33), (8, 35), (24, 27), (16, 31)],
            Civil::Store => vec![
                (18, 20),
                (32, 12),
                (2, 28),
                (14, 24),
                (36, 16),
                (20, 28),
                (-1, 32),
                (31, 24),
            ],
            Civil::Twin(k) => TWINS[usize::from(k)]
                .0
                .firing_points()
                .into_iter()
                .map(|(x, y)| (-x, y))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Its model; `t` is the phase of its moving parts.
    pub fn model(self, t: f32) -> Model {
        if let Civil::Twin(k) = self {
            // Its x and y change places, so that the street front stays in
            // sight.
            let (of, tint) = TWINS[usize::from(k)];
            return of
                .model(t)
                .mirror_y()
                .yaw(std::f32::consts::FRAC_PI_2)
                .tinted(tint)
                .doused(0.45, 60 + i32::from(k));
        }
        let mut m = Model::new();
        // What stands about on the roofs of a town.
        for (at, size, k) in match self {
            Civil::Infirmary => vec![(V(0.40, 1.28, 0.49), (0.60, 0.42), 3)],
            Civil::Flats => vec![
                (V(0.24, 0.24, 1.60), (0.90, 0.64), 1),
                (V(0.26, 1.00, 1.09), (0.58, 0.62), 2),
            ],
            Civil::Shop => vec![
                (V(0.26, 0.78, 1.39), (0.60, 0.44), 4),
                (V(0.90, 0.20, 1.09), (0.42, 0.44), 5),
            ],
            Civil::Tower => vec![
                (V(0.28, 1.52, 0.74), (0.90, 0.16), 6),
                (V(1.52, 0.30, 0.74), (0.16, 0.90), 7),
            ],
            Civil::Terrace => vec![(V(0.30, 0.22, 1.47), (0.50, 0.40), 8)],
            _ => Vec::new(),
        } {
            clutter(&mut m, at, size, k);
        }
        if self == Civil::Flats {
            // Balconies with washing out, a fire stair and a painted sign.
            let iron = mat(0.20, 0.21, 0.23);
            for i in 0..3 {
                let z = 0.34 + 0.42 * i as f32;
                for x in [1.02, 1.36] {
                    m.slab(V(x, 0.95, z), V(0.24, 0.13, 0.03), iron);
                    m.slab(V(x, 1.06, z), V(0.24, 0.02, 0.10), iron);
                }
                let cloth = [
                    soft(0.70, 0.24, 0.18),
                    soft(0.80, 0.78, 0.70),
                    soft(0.24, 0.40, 0.56),
                ][i];
                m.slab(V(1.08, 1.085, z - 0.01), V(0.11, 0.012, 0.10), cloth);
            }
            for i in 0..6 {
                let z = 0.18 + 0.23 * i as f32;
                let (a, b) = if i % 2 == 0 {
                    (0.30, 0.80)
                } else {
                    (0.80, 0.30)
                };
                m.rod(V(1.74, a, z), V(1.74, b, z + 0.23), 0.018, iron);
                m.slab(V(1.70, 0.24, z + 0.22), V(0.11, 0.62, 0.02), iron);
            }
            m.slab(
                V(0.905, 1.02, 0.62),
                V(0.02, 0.50, 0.30),
                soft(0.82, 0.70, 0.36),
            );
            m.slab(
                V(0.92, 1.10, 0.72),
                V(0.02, 0.34, 0.10),
                soft(0.60, 0.16, 0.12),
            );
        }
        let turn = t * std::f32::consts::TAU;
        let paving = mat(0.55, 0.53, 0.49).with(Pattern::Panels(0.25));
        let steel = mat(0.45, 0.47, 0.50);
        match self {
            // Made of its other above.
            Civil::Twin(_) => {}
            Civil::Pump => {
                m.slab(V(0.1, 0.1, 0.0), V(1.8, 1.8, 0.05), paving);
                let rust = mat(0.50, 0.33, 0.24).with(Pattern::Mottle(0.08));
                // A braced frame carries the beam.
                let peak = V(0.90, 1.0, 0.98);
                let feet = [(0.62, 0.74), (1.18, 0.74), (1.18, 1.26), (0.62, 1.26)];
                for (i, &(x, y)) in feet.iter().enumerate() {
                    let (a, b) = (V(x, y, 0.05), feet[(i + 1) % 4]);
                    m.rod(a, peak, 0.028, steel);
                    let part = |f: V, k: f32| f + (peak - f).times(k);
                    let b = V(b.0, b.1, 0.05);
                    m.rod(part(a, 0.40), part(b, 0.40), 0.018, steel);
                    m.rod(part(a, 0.0), part(b, 0.40), 0.014, steel);
                    m.rod(part(a, 0.72), part(b, 0.72), 0.016, steel);
                }
                let beam = V(0.72, 0.0, 0.24 * turn.sin());
                let c = peak + V(0.0, 0.0, 0.04);
                m.cone(c, c + beam, 0.085, 0.050, rust);
                m.cone(c, c - beam, 0.085, 0.060, rust);
                m.rod(c - V(0.0, 0.12, 0.0), c + V(0.0, 0.12, 0.0), 0.06, steel);
                // The curved head over the well, and its rod.
                for i in 0..5 {
                    let a = (i as f32 - 2.0) * 0.42;
                    m.ball(
                        c + beam + V(0.10 * a.cos() - 0.02, 0.0, 0.20 * a.sin()),
                        V(0.055, 0.045, 0.060),
                        rust,
                    );
                }
                m.rod(
                    c + beam + V(0.09, 0.0, -0.1),
                    V(1.71, 1.0, 0.05),
                    0.014,
                    steel,
                );
                m.rod(V(1.71, 1.0, 0.05), V(1.71, 1.0, 0.22), 0.07, steel);
                // The crank with its counterweight, and the engine hut.
                let w = V(0.26, 1.0, 0.30);
                let arm = V(0.17 * turn.cos(), 0.0, 0.17 * turn.sin());
                m.rod(w - V(0.0, 0.05, 0.0), w + V(0.0, 0.05, 0.0), 0.17, steel);
                m.ball(w - arm, V(0.10, 0.09, 0.10), rust);
                m.rod(w + arm + V(0.0, 0.08, 0.0), c - beam, 0.020, steel);
                m.slab(V(0.14, 0.62, 0.05), V(0.30, 0.24, 0.26), rust);
                m.slab(V(0.11, 0.59, 0.31), V(0.36, 0.30, 0.04), steel);
                m.rod(
                    V(1.4, 0.4, 0.0),
                    V(1.4, 0.4, 0.5),
                    0.26,
                    mat(0.72, 0.70, 0.62),
                );
                m.rod(V(1.4, 0.4, 0.3), V(1.4, 0.4, 0.38), 0.27, HOUSE);
                m.rod(
                    V(0.4, 1.6, 0.0),
                    V(0.4, 1.6, 0.36),
                    0.22,
                    mat(0.72, 0.70, 0.62),
                );
            }
            Civil::Infirmary => {
                let white = mat(0.88, 0.87, 0.83).with(Pattern::Windows(0.24));
                m.slab(V(0.08, 0.08, 0.0), V(1.84, 1.84, 0.04), paving);
                m.slab(V(0.2, 0.2, 0.04), V(1.5, 1.1, 0.8), white);
                m.slab(V(0.35, 1.25, 0.04), V(0.7, 0.5, 0.45), white);
                m.slab(V(0.16, 0.16, 0.84), V(1.58, 1.18, 0.05), HOUSE);
                let green = mat(0.15, 0.62, 0.30);
                // A cross that is read from the air: green on a white disc.
                m.rod(
                    V(0.95, 0.75, 0.885),
                    V(0.95, 0.75, 0.90),
                    0.50,
                    mat(0.96, 0.96, 0.94),
                );
                m.slab(V(0.57, 0.64, 0.90), V(0.76, 0.22, 0.03), green);
                m.slab(V(0.84, 0.37, 0.90), V(0.22, 0.76, 0.03), green);
            }
            Civil::Workshop => {
                m.slab(V(0.08, 0.08, 0.0), V(1.84, 1.84, 0.04), paving);
                m.slab(
                    V(0.2, 0.2, 0.04),
                    V(1.5, 1.2, 0.6),
                    mat(0.70, 0.69, 0.64).with(Pattern::Ribs(0.14)),
                );
                m.wedge(
                    V(0.16, 0.16, 0.64),
                    V(1.58, 1.28, 0.32),
                    0.03,
                    0.55,
                    mat(0.40, 0.44, 0.46).with(Pattern::Ribs(0.1)),
                );
                m.slab(V(0.5, 1.4, 0.04), V(0.8, 0.03, 0.45), mat(0.12, 0.12, 0.13));
                m.slab(V(0.4, 1.4, 0.5), V(1.0, 0.06, 0.1), HOUSE);
                m.rod(
                    V(1.75, 1.65, 0.12),
                    V(1.75, 1.65, 0.24),
                    0.14,
                    mat(0.12, 0.12, 0.13),
                );
            }
            Civil::Cottage => {
                m.slab(
                    V(0.10, 0.14, 0.0),
                    V(0.78, 0.70, 0.64),
                    mat(0.82, 0.74, 0.58).with(Pattern::Windows(0.24)),
                );
                m.wedge(
                    V(0.03, 0.07, 0.64),
                    V(0.92, 0.84, 0.42),
                    0.03,
                    0.39,
                    mat(0.62, 0.24, 0.15).with(Pattern::Ribs(0.07)),
                );
                m.slab(
                    V(0.68, 0.30, 0.66),
                    V(0.13, 0.13, 0.52),
                    mat(0.5, 0.36, 0.3).with(Pattern::Bricks(0.05)),
                );
            }
            Civil::Flats => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                m.slab(
                    V(0.2, 0.2, 0.04),
                    V(1.5, 0.75, 1.5),
                    mat(0.70, 0.58, 0.46).with(Pattern::Windows(0.22)),
                );
                m.slab(
                    V(0.2, 0.9, 0.04),
                    V(0.7, 0.8, 1.05),
                    mat(0.62, 0.50, 0.40).with(Pattern::Windows(0.22)),
                );
                m.slab(
                    V(0.17, 0.17, 1.54),
                    V(1.56, 0.81, 0.06),
                    mat(0.42, 0.38, 0.36),
                );
                m.slab(V(1.2, 0.35, 1.6), V(0.25, 0.25, 0.2), steel);
                m.ball(
                    V(1.4, 1.4, 0.2),
                    V(0.2, 0.2, 0.25),
                    mat(0.16, 0.36, 0.14).with(Pattern::Mottle(0.06)),
                );
            }
            Civil::Shop => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                // Three narrow houses of different heights, each with its own
                // front, awning and roof.
                let fronts = [
                    (mat(0.78, 0.66, 0.44), mat(0.62, 0.18, 0.14), 1.00),
                    (mat(0.56, 0.62, 0.62), mat(0.16, 0.38, 0.30), 1.30),
                    (mat(0.70, 0.42, 0.32), mat(0.76, 0.58, 0.20), 0.86),
                ];
                for (i, (wall, cloth, h)) in fronts.into_iter().enumerate() {
                    let y = 0.14 + 0.58 * i as f32;
                    m.slab(
                        V(0.20, y, 0.04),
                        V(1.22, 0.57, h),
                        wall.with(Pattern::Windows(0.21)),
                    );
                    m.slab(
                        V(0.18, y - 0.01, h),
                        V(1.27, 0.59, 0.09),
                        mat(0.40, 0.37, 0.34),
                    );
                    // Shop window, awning and sign.
                    m.slab(
                        V(1.41, y + 0.06, 0.08),
                        V(0.03, 0.45, 0.24),
                        glow(1.0, 0.72, 0.18),
                    );
                    m.taper(
                        V(1.40, y + 0.03, 0.34),
                        V(0.30, 0.51, 0.09),
                        [0.0, 0.24, 0.0, 0.0],
                        cloth.with(Pattern::Ribs(0.12)),
                    );
                    m.rod(
                        V(0.45, y + 0.15, h + 0.08),
                        V(0.45, y + 0.15, h + 0.26),
                        0.05,
                        mat(0.50, 0.30, 0.22),
                    );
                    m.slab(V(0.80, y + 0.25, h + 0.08), V(0.24, 0.18, 0.10), steel);
                }
            }
            Civil::Hotel => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.80, 0.74, 0.66).with(Pattern::Windows(0.20));
                let ledge = mat(0.90, 0.87, 0.80);
                let slate = mat(0.24, 0.32, 0.40).with(Pattern::Ribs(0.10));
                // Two wings meet at a round corner under a dome.
                for (at, size) in [
                    (V(0.22, 0.22, 0.04), V(0.72, 1.40, 1.30)),
                    (V(0.22, 0.22, 0.04), V(1.40, 0.72, 1.30)),
                ] {
                    m.slab(at, size, wall);
                    for z in [0.40, 0.86, 1.30] {
                        m.slab(
                            V(at.0 - 0.03, at.1 - 0.03, z),
                            V(size.0 + 0.06, size.1 + 0.06, 0.045),
                            ledge,
                        );
                    }
                    m.taper(
                        V(at.0, at.1, 1.34),
                        V(size.0, size.1, 0.30),
                        [0.18; 4],
                        slate,
                    );
                }
                m.rod(V(0.96, 0.96, 0.04), V(0.96, 0.96, 1.52), 0.30, wall);
                m.ball(V(0.96, 0.96, 1.52), V(0.30, 0.30, 0.26), slate);
                m.rod(V(0.96, 0.96, 1.76), V(0.96, 0.96, 1.98), 0.02, steel);
                // A lit porch in the court.
                m.slab(
                    V(1.10, 1.10, 0.30),
                    V(0.42, 0.42, 0.05),
                    mat(0.62, 0.18, 0.14),
                );
                m.slab(
                    V(1.12, 1.12, 0.27),
                    V(0.38, 0.38, 0.03),
                    glow(1.0, 0.72, 0.18),
                );
                for (x, y) in [(1.48, 1.14), (1.14, 1.48), (1.48, 1.48)] {
                    m.rod(V(x, y, 0.04), V(x, y, 0.30), 0.02, steel);
                }
                for (x, y) in [(1.70, 0.60), (0.60, 1.70)] {
                    m.ball(
                        V(x, y, 0.16),
                        V(0.13, 0.13, 0.15),
                        mat(0.20, 0.40, 0.16).with(Pattern::Leaves(0.08)),
                    );
                }
            }
            Civil::Cinema => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.60, 0.56, 0.50).with(Pattern::Bricks(0.07));
                // A long barrel-roofed hall behind a stepped front.
                m.slab(V(0.15, 0.30, 0.04), V(1.20, 1.40, 0.78), wall);
                m.cone(
                    V(0.16, 1.00, 0.70),
                    V(1.30, 1.00, 0.70),
                    0.66,
                    0.66,
                    mat(0.42, 0.45, 0.47).with(Pattern::Ribs(0.14)),
                );
                let cream = mat(0.88, 0.82, 0.68);
                for (y, w, h) in [(0.25, 1.50, 1.05), (0.50, 1.00, 1.42), (0.80, 0.40, 1.80)] {
                    m.slab(V(1.28, y, 0.04), V(0.16, w, h), cream);
                }
                // The name in lights down the middle, a canopy edged with bulbs.
                m.slab(
                    V(1.43, 0.91, 0.60),
                    V(0.03, 0.18, 1.16),
                    mat(0.30, 0.12, 0.10),
                );
                for i in 0..6 {
                    // Letters of old tubes; one of them is out.
                    let tube = if i == 4 {
                        mat(0.34, 0.16, 0.14)
                    } else {
                        glow(0.86, 0.24, 0.12)
                    };
                    m.slab(
                        V(1.45, 0.94, 0.66 + 0.18 * i as f32),
                        V(0.03, 0.12, 0.11),
                        tube,
                    );
                }
                m.slab(
                    V(1.42, 0.35, 0.40),
                    V(0.34, 1.30, 0.09),
                    mat(0.24, 0.22, 0.26),
                );
                for i in 0..9 {
                    let y = 0.38 + 0.155 * i as f32;
                    let on = ((i as f32 / 3.0 + t * 2.0).fract()) < 0.6;
                    m.ball(
                        V(1.77, y, 0.445),
                        V(0.035, 0.035, 0.035),
                        if on {
                            glow(1.0, 0.97, 0.55)
                        } else {
                            mat(0.55, 0.45, 0.25)
                        },
                    );
                }
                m.slab(
                    V(1.43, 0.62, 0.06),
                    V(0.03, 0.76, 0.30),
                    glow(1.0, 0.72, 0.18),
                );
            }
            Civil::Store => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let wall = mat(0.66, 0.64, 0.52).with(Pattern::Bricks(0.075));
                m.slab(V(0.18, 0.18, 0.04), V(1.36, 1.56, 0.86), wall);
                // Three gabled roofs in a row.
                for i in 0..3 {
                    let y = 0.18 + 0.52 * i as f32;
                    m.taper(
                        V(0.15, y, 0.90),
                        V(1.42, 0.52, 0.30),
                        [0.0, 0.0, 0.25, 0.25],
                        mat(0.40, 0.42, 0.44).with(Pattern::Ribs(0.10)),
                    );
                }
                for y in [0.32, 0.84, 1.36] {
                    m.slab(
                        V(1.53, y, 0.10),
                        V(0.03, 0.26, 0.42),
                        mat(0.24, 0.38, 0.42).with(Pattern::Ribs(0.07)),
                    );
                    m.ball(
                        V(1.58, y + 0.13, 0.62),
                        V(0.035, 0.035, 0.035),
                        glow(1.0, 0.72, 0.18),
                    );
                }
                // Crates and barrels wait by the ramp.
                for (x, y, r) in [(1.72, 0.30, 0.10), (1.70, 0.54, 0.08), (1.74, 1.62, 0.09)] {
                    m.slab(
                        V(x - r, y - r, 0.04),
                        V(2.0 * r, 2.0 * r, 1.8 * r),
                        mat(0.62, 0.46, 0.28).with(Pattern::Ribs(0.07)),
                    );
                }
                for y in [1.02, 1.18] {
                    m.rod(
                        V(1.74, y, 0.04),
                        V(1.74, y, 0.24),
                        0.07,
                        mat(0.20, 0.36, 0.46),
                    );
                }
            }
            Civil::Tower => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let glass = mat(0.34, 0.45, 0.55).with(Pattern::Windows(0.17));
                m.slab(
                    V(0.25, 0.25, 0.04),
                    V(1.45, 1.45, 0.7),
                    mat(0.6, 0.6, 0.58).with(Pattern::Windows(0.2)),
                );
                m.slab(V(0.4, 0.4, 0.74), V(1.1, 1.1, 1.8), glass);
                m.taper(
                    V(0.4, 0.4, 2.54),
                    V(1.1, 1.1, 0.3),
                    [0.3; 4],
                    mat(0.5, 0.55, 0.58),
                );
                m.rod(V(0.95, 0.95, 2.8), V(0.95, 0.95, 3.3), 0.025, steel);
                m.ball(
                    V(0.95, 0.95, 3.3),
                    V(0.05, 0.05, 0.05),
                    glow(1.0, 0.1, 0.08),
                );
            }
            Civil::Terrace => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let lawn = mat(0.24, 0.44, 0.18).with(Pattern::Mottle(0.07));
                for (i, (y, h)) in [(0.18, 1.35), (0.70, 0.92), (1.22, 0.50)]
                    .into_iter()
                    .enumerate()
                {
                    let tone = [
                        mat(0.80, 0.76, 0.68),
                        mat(0.74, 0.70, 0.62),
                        mat(0.68, 0.64, 0.57),
                    ][i];
                    m.slab(
                        V(0.2, y, 0.04),
                        V(1.6, 0.53, h),
                        tone.with(Pattern::Windows(0.20)),
                    );
                    m.slab(V(0.17, y - 0.03, h + 0.04), V(1.66, 0.58, 0.05), steel);
                    m.slab(V(0.25, y + 0.05, h + 0.09), V(1.50, 0.38, 0.03), lawn);
                    for k in 0..4 {
                        let x = 0.40 + 0.38 * k as f32 + 0.07 * i as f32;
                        let r = 0.09 + 0.03 * crate::solid::noise(k, i as i32, 4);
                        m.ball(V(x, y + 0.24, h + 0.17), V(r, r, r), lawn);
                    }
                }
                m.slab(V(1.35, 0.3, 1.45), V(0.28, 0.25, 0.22), steel);
            }
            Civil::Rotunda => {
                m.slab(V(0.05, 0.05, 0.0), V(1.9, 1.9, 0.04), paving);
                let c = |z: f32| V(1.0, 1.0, z);
                m.rod(c(0.04), c(0.30), 0.82, mat(0.62, 0.52, 0.42));
                m.rod(c(0.30), c(0.36), 0.86, mat(0.76, 0.72, 0.64));
                for i in 0..7 {
                    let z = 0.36 + i as f32 * 0.28;
                    m.rod(
                        c(z),
                        c(z + 0.23),
                        0.60,
                        mat(0.24, 0.40, 0.46).with(Pattern::Windows(0.18)),
                    );
                    m.rod(c(z + 0.21), c(z + 0.28), 0.66, mat(0.72, 0.68, 0.60));
                }
                m.rod(c(2.32), c(2.46), 0.40, mat(0.24, 0.40, 0.46));
                m.ball(c(2.46), V(0.40, 0.40, 0.22), mat(0.62, 0.40, 0.22));
                m.rod(c(2.6), c(3.0), 0.025, steel);
            }
            Civil::Farm => {
                m.slab(
                    V(0.10, 0.12, 0.0),
                    V(1.30, 1.00, 0.72),
                    mat(0.55, 0.20, 0.14).with(Pattern::Ribs(0.1)),
                );
                m.wedge(
                    V(0.04, 0.06, 0.72),
                    V(1.42, 1.12, 0.56),
                    0.03,
                    0.52,
                    mat(0.45, 0.42, 0.40).with(Pattern::Ribs(0.09)),
                );
                m.slab(
                    V(0.50, 1.12, 0.0),
                    V(0.50, 0.03, 0.52),
                    mat(0.88, 0.84, 0.74),
                );
                m.rod(
                    V(1.70, 0.5, 0.0),
                    V(1.70, 0.5, 1.45),
                    0.27,
                    mat(0.68, 0.70, 0.70),
                );
                m.ball(
                    V(1.70, 0.5, 1.45),
                    V(0.27, 0.27, 0.20),
                    mat(0.60, 0.26, 0.18),
                );
                m.ball(
                    V(0.45, 1.6, 0.0),
                    V(0.3, 0.22, 0.24),
                    mat(0.84, 0.68, 0.30).with(Pattern::Mottle(0.05)),
                );
                m.ball(
                    V(1.2, 1.55, 0.0),
                    V(0.26, 0.24, 0.2),
                    mat(0.84, 0.68, 0.30).with(Pattern::Mottle(0.05)),
                );
            }
            Civil::Cistern => {
                for (x, y) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    m.rod(
                        V(x, y, 0.0),
                        V(0.5 + (x - 0.5) * 0.7, 0.5 + (y - 0.5) * 0.7, 0.9),
                        0.03,
                        steel,
                    );
                }
                m.rod(
                    V(0.5, 0.5, 0.9),
                    V(0.5, 0.5, 1.3),
                    0.34,
                    mat(0.58, 0.42, 0.28).with(Pattern::Ribs(0.09)),
                );
                m.cone(
                    V(0.5, 0.5, 1.3),
                    V(0.5, 0.5, 1.52),
                    0.37,
                    0.04,
                    mat(0.42, 0.40, 0.38),
                );
            }
            Civil::Ruin => {
                let stone = mat(0.72, 0.68, 0.58).with(Pattern::Mottle(0.09));
                m.slab(V(0.1, 0.1, 0.0), V(1.8, 1.8, 0.1), stone);
                m.slab(V(0.25, 0.25, 0.1), V(1.5, 1.5, 0.08), stone);
                for i in 0..4 {
                    for (j, x) in [(0, 0.4), (1, 1.6)] {
                        let y = 0.4 + i as f32 * 0.4;
                        let h = if (i + j) % 3 == 1 { 0.35 } else { 1.0 };
                        m.rod(V(x, y, 0.18), V(x, y, 0.18 + h), 0.09, stone);
                    }
                }
                m.slab(V(0.28, 0.28, 1.18), V(0.24, 0.6, 0.12), stone);
                m.ball(V(1.0, 1.0, 0.2), V(0.22, 0.15, 0.1), stone);
            }
            Civil::Lamp => {
                // A swan neck holds a hooded lamp over the road.
                let dark = steel.dim(0.55);
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.98), 0.028, dark);
                m.rod(V(0.5, 0.5, 0.0), V(0.5, 0.5, 0.16), 0.055, dark);
                m.rod(V(0.5, 0.5, 0.96), V(0.64, 0.5, 1.06), 0.022, dark);
                m.rod(V(0.63, 0.5, 1.06), V(0.80, 0.5, 1.04), 0.022, dark);
                m.slab(V(0.68, 0.44, 1.00), V(0.22, 0.12, 0.05), steel);
                m.slab(
                    V(0.70, 0.455, 0.975),
                    V(0.18, 0.09, 0.028),
                    glow(1.0, 0.90, 0.55),
                );
            }
        }
        m
    }

    /// The fortified model shown while garrisoned (S-0108 claim 2, body frames
    /// 2 and 3): civilian lights blacked out, windows planked with timber
    /// boards and firing slits, sandbag barricades at entrances and terraces,
    /// and banners/flags in the garrisoning player's house colour.
    pub fn garrisoned_model(self) -> Model {
        if let Civil::Twin(k) = self {
            let (of, tint) = TWINS[usize::from(k)];
            return of
                .garrisoned_model()
                .mirror_y()
                .yaw(std::f32::consts::FRAC_PI_2)
                .tinted(tint);
        }
        let mut m = self.model(0.0).doused(1.1, 91);
        if !self.occupiable() {
            return m;
        }
        m.board_windows();
        match self {
            Civil::Cottage => {
                // Boarded doors/windows, front sandbags, trim eave pennants and roof flag.
                boarded_opening(&mut m, V(0.885, 0.26, 0.12), true, 0.44, 0.32, 101);
                boarded_opening(&mut m, V(0.28, 0.845, 0.06), false, 0.40, 0.38, 102);
                sandbags(&mut m, V(0.93, 0.16, 0.0), V(0.93, 0.88, 0.0), 2, 103);
                sandbags(&mut m, V(0.14, 0.91, 0.0), V(0.90, 0.91, 0.0), 2, 104);
                drape(&mut m, V(0.895, 0.24, 0.48), false, 0.46, 0.14);
                drape(&mut m, V(0.22, 0.855, 0.48), true, 0.48, 0.14);
                flag(&mut m, V(0.42, 0.48, 0.95), 0.38, 0.72, true, 105);
            }
            Civil::Flats => {
                boarded_opening(&mut m, V(1.705, 0.32, 0.08), true, 0.50, 0.36, 201);
                boarded_opening(&mut m, V(0.30, 1.705, 0.08), false, 0.46, 0.36, 202);
                sandbags(&mut m, V(0.98, 1.76, 0.04), V(1.78, 1.76, 0.04), 2, 203);
                sandbags(&mut m, V(1.78, 0.98, 0.04), V(1.78, 1.74, 0.04), 2, 204);
                sandbags(&mut m, V(0.28, 1.64, 1.09), V(0.84, 1.64, 1.09), 2, 205);
                // Replace the civilian wall sign with a vertical faction banner,
                // add a slim balcony pennant and parapet trim so boarded windows stay clear.
                drape(&mut m, V(0.925, 1.04, 0.52), false, 0.42, 0.42);
                drape(&mut m, V(1.22, 1.10, 0.82), true, 0.32, 0.42);
                m.slab(V(1.705, 0.17, 1.54), V(0.035, 0.81, 0.06), TRIM_HOUSE);
                m.slab(V(0.17, 0.955, 1.54), V(1.56, 0.035, 0.06), TRIM_HOUSE);
                flag(&mut m, V(0.68, 0.55, 1.60), 0.50, 0.95, true, 206);
            }
            Civil::Tower => {
                boarded_opening(&mut m, V(1.705, 0.64, 0.08), true, 0.64, 0.38, 301);
                boarded_opening(&mut m, V(0.64, 1.705, 0.08), false, 0.64, 0.38, 302);
                sandbags(&mut m, V(1.80, 0.34, 0.04), V(1.80, 1.76, 0.04), 2, 303);
                sandbags(&mut m, V(0.34, 1.80, 0.04), V(1.76, 1.80, 0.04), 2, 304);
                sandbags(&mut m, V(1.63, 0.36, 0.74), V(1.63, 1.63, 0.74), 2, 305);
                sandbags(&mut m, V(0.36, 1.63, 0.74), V(1.61, 1.63, 0.74), 2, 306);
                // Slim tall vertical banners flanking the boarded-up glass facade.
                drape(&mut m, V(1.515, 0.82, 1.32), false, 0.28, 0.96);
                drape(&mut m, V(0.82, 1.515, 1.32), true, 0.28, 0.96);
                m.slab(V(1.69, 0.24, 0.68), V(0.035, 1.47, 0.065), TRIM_HOUSE);
                m.slab(V(0.24, 1.69, 0.68), V(1.47, 0.035, 0.065), TRIM_HOUSE);
                flag(&mut m, V(0.95, 0.95, 2.80), 0.54, 1.0, true, 307);
            }
            Civil::Terrace => {
                boarded_opening(&mut m, V(0.66, 1.755, 0.08), false, 0.66, 0.34, 401);
                boarded_opening(&mut m, V(1.805, 0.26, 0.08), true, 0.42, 0.36, 402);
                sandbags(&mut m, V(0.24, 1.83, 0.04), V(1.76, 1.83, 0.04), 2, 403);
                sandbags(&mut m, V(0.28, 1.69, 0.59), V(1.72, 1.69, 0.59), 2, 404);
                sandbags(&mut m, V(0.28, 1.17, 1.01), V(1.72, 1.17, 1.01), 2, 405);
                sandbags(&mut m, V(0.28, 0.65, 1.44), V(1.72, 0.65, 1.44), 2, 406);
                // Compact draped terrace banners and parapet accents leaving windows open to view.
                drape(&mut m, V(1.24, 1.785, 0.26), true, 0.44, 0.28);
                drape(&mut m, V(0.38, 1.265, 0.68), true, 0.46, 0.28);
                drape(&mut m, V(1.815, 0.30, 0.88), false, 0.30, 0.46);
                m.slab(V(0.17, 0.725, 1.39), V(1.66, 0.035, 0.055), TRIM_HOUSE);
                flag(&mut m, V(0.75, 0.42, 1.47), 0.48, 0.90, true, 407);
            }
            Civil::Rotunda => {
                // Curved sandbag breastworks at ground level and podium ledge.
                let arc_bags = |m: &mut Model, r: f32, z: f32, layers: i32, seed: i32| {
                    let steps = 10;
                    for i in 0..steps {
                        let a0 = -0.35 + (i as f32 / steps as f32) * 2.25;
                        let a1 = -0.35 + ((i + 1) as f32 / steps as f32) * 2.25;
                        let p0 = V(1.0 + r * a0.cos(), 1.0 + r * a0.sin(), z);
                        let p1 = V(1.0 + r * a1.cos(), 1.0 + r * a1.sin(), z);
                        sandbags(m, p0, p1, layers, seed + i * 11);
                    }
                };
                arc_bags(&mut m, 0.88, 0.04, 2, 501);
                arc_bags(&mut m, 0.74, 0.36, 2, 550);
                // Timber planks wedged across the front ground entry.
                let timber = wood(502);
                for k in 0..3 {
                    let z = 0.09 + 0.08 * k as f32;
                    m.rod(
                        V(1.48, 1.74, z),
                        V(1.74, 1.48, z + 0.02 * (k % 2) as f32),
                        0.032,
                        timber,
                    );
                }
                // Crisp house-colour cornice ring and top drum collar, leaving the
                // boarded curved windows unobstructed.
                m.rod(V(1.0, 1.0, 0.29), V(1.0, 1.0, 0.365), 0.875, TRIM_HOUSE);
                m.rod(V(1.0, 1.0, 2.24), V(1.0, 1.0, 2.34), 0.675, TRIM_HOUSE);
                drape(&mut m, V(1.62, 0.88, 1.38), false, 0.26, 0.68);
                drape(&mut m, V(0.88, 1.62, 1.38), true, 0.26, 0.68);
                flag(&mut m, V(1.0, 1.0, 2.64), 0.52, 0.95, true, 503);
            }
            Civil::Farm => {
                // Board up the wide barn door and cut planked ports on the +X wall.
                boarded_opening(&mut m, V(0.46, 1.145, 0.04), false, 0.58, 0.50, 601);
                boarded_opening(&mut m, V(1.405, 0.30, 0.18), true, 0.58, 0.36, 602);
                sandbags(&mut m, V(0.16, 1.32, 0.0), V(1.38, 1.32, 0.0), 2, 603);
                sandbags(&mut m, V(1.47, 0.82, 0.0), V(1.47, 1.30, 0.0), 2, 604);
                // Prominent house-colour band around the tall silo and compact barn banner.
                m.rod(V(1.70, 0.50, 0.96), V(1.70, 0.50, 1.24), 0.285, TRIM_HOUSE);
                drape(&mut m, V(0.48, 1.135, 0.54), true, 0.54, 0.18);
                drape(&mut m, V(1.415, 0.34, 0.52), false, 0.48, 0.20);
                // Plant the flagpole cleanly on the barn ridge.
                flag(&mut m, V(0.75, 0.62, 1.18), 0.46, 0.88, true, 605);
            }
            Civil::Ruin => {
                // Nail improvised timber walls and stack sandbags between columns.
                boarded_opening(&mut m, V(1.56, 0.44, 0.18), true, 1.12, 0.62, 701);
                boarded_opening(&mut m, V(0.44, 1.56, 0.18), false, 1.12, 0.62, 702);
                sandbags(&mut m, V(0.32, 1.67, 0.18), V(1.67, 1.67, 0.18), 3, 703);
                sandbags(&mut m, V(1.67, 0.34, 0.18), V(1.67, 1.65, 0.18), 3, 704);
                drape(&mut m, V(0.525, 0.36, 0.64), false, 0.38, 0.54);
                drape(&mut m, V(1.61, 0.78, 0.46), false, 0.40, 0.32);
                drape(&mut m, V(0.78, 1.61, 0.46), true, 0.40, 0.32);
                flag(&mut m, V(0.98, 0.98, 0.18), 1.38, 0.95, true, 705);
            }
            Civil::Shop => {
                // Board over all three ground-floor shop windows.
                for i in 0..3 {
                    let y = 0.14 + 0.58 * i as f32;
                    boarded_opening(&mut m, V(1.425, y + 0.04, 0.06), true, 0.49, 0.28, 801 + i);
                }
                sandbags(&mut m, V(1.75, 0.16, 0.04), V(1.75, 1.84, 0.04), 2, 810);
                sandbags(&mut m, V(0.24, 1.86, 0.04), V(1.72, 1.86, 0.04), 2, 811);
                // Compact banners on the center tall shop and +Y end wall so boarded windows show.
                drape(&mut m, V(1.44, 0.84, 0.84), false, 0.34, 0.38);
                drape(&mut m, V(0.56, 1.865, 0.44), true, 0.48, 0.34);
                m.slab(V(1.43, 0.14, 0.98), V(0.03, 0.56, 0.06), TRIM_HOUSE);
                m.slab(V(1.43, 1.30, 0.84), V(0.03, 0.56, 0.06), TRIM_HOUSE);
                flag(&mut m, V(0.84, 0.98, 1.37), 0.48, 0.90, true, 812);
            }
            Civil::Hotel => {
                // Board up the courtyard porch openings and fortify the courtyard.
                boarded_opening(&mut m, V(1.47, 1.12, 0.04), true, 0.36, 0.26, 901);
                boarded_opening(&mut m, V(1.12, 1.47, 0.04), false, 0.36, 0.26, 902);
                sandbags(&mut m, V(1.08, 1.56, 0.04), V(1.58, 1.56, 0.04), 2, 903);
                sandbags(&mut m, V(1.56, 1.08, 0.04), V(1.56, 1.54, 0.04), 2, 904);
                // Narrow classic vertical banners flanking the wings + dome collar.
                drape(&mut m, V(1.645, 0.46, 0.56), false, 0.26, 0.68);
                drape(&mut m, V(0.46, 1.645, 0.56), true, 0.26, 0.68);
                m.rod(V(0.96, 0.96, 1.36), V(0.96, 0.96, 1.48), 0.315, TRIM_HOUSE);
                flag(&mut m, V(0.96, 0.96, 1.76), 0.48, 0.90, true, 905);
            }
            Civil::Cinema => {
                // Plank the ticket windows and add a brick-wall firing port.
                boarded_opening(&mut m, V(1.445, 0.58, 0.06), true, 0.84, 0.32, 1001);
                boarded_opening(&mut m, V(0.42, 1.705, 0.14), false, 0.66, 0.36, 1002);
                // Sidewalk barricade plus a sandbag nest atop the marquee canopy.
                sandbags(&mut m, V(1.78, 0.36, 0.04), V(1.78, 1.64, 0.04), 2, 1003);
                sandbags(&mut m, V(1.68, 0.42, 0.49), V(1.68, 1.58, 0.49), 2, 1004);
                // House-colour banner across the marquee fascia, neon tower and side wall.
                m.slab(V(1.755, 0.35, 0.39), V(0.035, 1.30, 0.11), BANNER);
                drape(&mut m, V(1.465, 0.88, 0.72), false, 0.24, 0.82);
                drape(&mut m, V(0.48, 1.715, 0.48), true, 0.48, 0.30);
                flag(&mut m, V(1.36, 1.00, 1.84), 0.46, 0.88, true, 1005);
            }
            Civil::Store => {
                // Board all three loading-bay doors and cut a +Y firing port.
                for (i, y) in [0.30, 0.82, 1.34].into_iter().enumerate() {
                    boarded_opening(&mut m, V(1.555, y, 0.08), true, 0.30, 0.44, 1101 + i as i32);
                }
                boarded_opening(&mut m, V(0.46, 1.745, 0.16), false, 0.78, 0.36, 1105);
                sandbags(&mut m, V(1.78, 0.22, 0.04), V(1.78, 1.66, 0.04), 2, 1106);
                sandbags(&mut m, V(0.24, 1.82, 0.04), V(1.68, 1.82, 0.04), 2, 1107);
                drape(&mut m, V(1.565, 0.46, 0.64), false, 0.96, 0.20);
                drape(&mut m, V(0.56, 1.755, 0.54), true, 0.56, 0.30);
                flag(&mut m, V(0.86, 0.96, 1.18), 0.48, 0.90, true, 1108);
            }
            _ => {}
        }
        m
    }
}

/// Matte faction cloth in the garrisoning player's house colour.
const BANNER: Mat = PAINT.metal(0.0).with(Pattern::Ribs(0.07));
/// Painted house-colour trim band for parapets, cornices and silos.
const TRIM_HOUSE: Mat = PAINT.metal(0.15);

fn wood(seed: i32) -> Mat {
    let k = 0.86 + 0.26 * crate::solid::noise(seed, 3, 71);
    soft(0.64 * k, 0.43 * k, 0.21 * k).with(Pattern::Ribs(0.05))
}

/// A steel pole with a waving house-colour pennant oriented broadside to the
/// isometric camera (`eye = (1, 1, _)`).
fn flag(m: &mut Model, foot: V, height: f32, scale: f32, right: bool, seed: i32) {
    let iron = mat(0.22, 0.24, 0.27).metal(0.6);
    let top = foot + V(0.0, 0.0, height);
    m.rod(foot, top, 0.020, iron);
    m.ball(top + V(0.0, 0.0, 0.014), V(0.028, 0.028, 0.028), iron);
    // Stream perpendicular to `(1, 1, 0)` so the flag's broad face meets the camera.
    let dir = if right {
        V(0.707, -0.707, 0.0)
    } else {
        V(-0.707, 0.707, 0.0)
    };
    let out = V(-dir.1, dir.0, 0.0);
    let flag_h = 0.175 * scale;
    let panels = 4;
    let step = 0.082 * scale;
    for i in 0..panels {
        let u0 = i as f32 * step;
        let u1 = (i + 1) as f32 * step;
        let ripple = 0.020 * ((i as f32 * 1.4 + seed as f32).sin());
        let droop = -0.014 * i as f32 * scale;
        let center = top
            + V(0.0, 0.0, -flag_h * 0.5 + droop - 0.015)
            + dir.times((u0 + u1) * 0.5)
            + out.times(ripple);
        // Gentle pennant taper toward the flying end.
        let h_here = flag_h * (1.0 - 0.14 * i as f32);
        m.block(
            (center - out.times(0.013), center + out.times(0.013)),
            (dir, V(0.0, 0.0, 1.0)),
            (step * 1.08, h_here),
            (step * 1.08, h_here),
            BANNER,
        );
    }
}

/// A hanging house-colour banner mounted on a dark iron bar proud of a wall.
/// When `along_x` is true it spans `+X` on a `+Y` wall; otherwise it spans `+Y`
/// on a `+X` wall.
fn drape(m: &mut Model, corner: V, along_x: bool, width: f32, height: f32) {
    let iron = mat(0.18, 0.19, 0.21);
    if along_x {
        m.slab(corner, V(width, 0.026, height), BANNER);
        m.slab(
            corner + V(-0.02, -0.005, height),
            V(width + 0.04, 0.036, 0.026),
            iron,
        );
    } else {
        m.slab(corner, V(0.026, width, height), BANNER);
        m.slab(
            corner + V(-0.005, -0.02, height),
            V(0.036, width + 0.04, 0.026),
            iron,
        );
    }
}

/// A brick-staggered wall of burlap sandbags from `from` to `to`.
fn sandbags(m: &mut Model, from: V, to: V, layers: i32, seed: i32) {
    let span = to - from;
    let len = (span.0 * span.0 + span.1 * span.1).sqrt();
    if len < 0.05 {
        return;
    }
    let along = V(span.0 / len, span.1 / len, 0.0);
    let bag_len = 0.135;
    let count = ((len / bag_len).round() as i32).max(1);
    for layer in 0..layers {
        let stagger = if layer % 2 == 1 { 0.5 } else { 0.0 };
        let z = from.2 + 0.034 + layer as f32 * 0.056;
        let n = if layer % 2 == 1 && count > 1 {
            count - 1
        } else {
            count
        };
        for i in 0..n {
            let t = (i as f32 + 0.5 + stagger) / count as f32;
            let q = crate::solid::noise(i + layer * 19, seed, 83);
            let tone = 0.88 + 0.22 * q;
            let bag = soft(0.67 * tone, 0.59 * tone, 0.43 * tone).with(Pattern::Mottle(0.05));
            let pos = V(from.0 + span.0 * t, from.1 + span.1 * t, z);
            // Orient bag slightly longer along the wall direction.
            let rx = 0.056 + 0.028 * along.0.abs();
            let ry = 0.056 + 0.028 * along.1.abs();
            m.ball(pos, V(rx, ry, 0.038), bag);
        }
    }
}

/// Nailed timber planks over a doorway, shopfront or colonnade bay, with a
/// blacked-out interior firing slit between the boards.
fn boarded_opening(m: &mut Model, at: V, normal_x: bool, width: f32, height: f32, seed: i32) {
    let dark = soft(0.05, 0.05, 0.06);
    // Darkened interior behind the boards.
    if normal_x {
        m.slab(at, V(0.022, width, height), dark);
    } else {
        m.slab(at, V(width, 0.022, height), dark);
    }
    // Horizontal nailed planks leaving a clear dark firing slit near the middle.
    let bands = [(0.05, 0.16), (0.25, 0.16), (0.64, 0.16), (0.83, 0.15)];
    for (idx, &(f0, fh)) in bands.iter().enumerate() {
        let plank = wood(seed + idx as i32 * 7);
        let z = at.2 + height * f0;
        let bh = (height * fh).max(0.035);
        let over = 0.04;
        if normal_x {
            m.slab(
                V(at.0 + 0.016, at.1 - over, z),
                V(0.026, width + 2.0 * over, bh),
                plank,
            );
        } else {
            m.slab(
                V(at.0 - over, at.1 + 0.016, z),
                V(width + 2.0 * over, 0.026, bh),
                plank,
            );
        }
    }
    // Diagonal cross-brace timber nailed over the horizontal boards.
    let brace = wood(seed + 41);
    let (p0, p1) = if normal_x {
        (
            V(at.0 + 0.034, at.1 + 0.03, at.2 + height * 0.12),
            V(at.0 + 0.034, at.1 + width - 0.03, at.2 + height * 0.88),
        )
    } else {
        (
            V(at.0 + 0.03, at.1 + 0.034, at.2 + height * 0.12),
            V(at.0 + width - 0.03, at.1 + 0.034, at.2 + height * 0.88),
        )
    };
    m.rod(p0, p1, 0.024, brace);
}

#[cfg(test)]
mod garrison_tests {
    use super::*;
    use crate::palette;
    use crate::solid::Lens;

    #[test]
    fn garrisoned_civil_buildings_have_house_colour_and_visual_changes() {
        let mut occupiable_count = 0;
        let house_range = palette::HOUSE..palette::HOUSE + 16;
        for c in Civil::ALL {
            if !c.occupiable() {
                continue;
            }
            occupiable_count += 1;
            let (w, h) = c.size();
            let n = w + h;
            let mut lens = Lens::centred(n * 30 + 260, n * 30 + 220);
            lens.oy = (lens.h / 2) as f32;
            lens.samples = 1;
            let empty = lens.body(&c.model(0.0));
            let occ = lens.body(&c.garrisoned_model());

            let empty_house = empty.px.iter().filter(|p| house_range.contains(p)).count();
            let occ_house = occ.px.iter().filter(|p| house_range.contains(p)).count();
            let changed = empty.px.iter().zip(&occ.px).filter(|(a, b)| a != b).count();

            assert_eq!(
                empty_house, 0,
                "{c:?} unoccupied frame should not carry house colour"
            );
            assert!(
                occ_house >= 45,
                "{c:?} garrisoned frame has too few house-colour pixels: {occ_house}"
            );
            assert!(
                changed >= 150,
                "{c:?} garrisoned frame differs by only {changed} pixels"
            );
        }
        assert_eq!(occupiable_count, 17);
    }
}
