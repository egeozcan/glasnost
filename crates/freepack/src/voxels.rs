//! Voxel model files (body, turret, barrel) from the pack's solid models.
//!
//! A craft is modelled in cells with x forward, y left and z up, its
//! origin on the ground under its middle.

use glasnost_fmt::bytes::F32Bits;
use glasnost_fmt::hva::Hva;
use glasnost_fmt::image::{Palette, Rgb8};
use glasnost_fmt::vxl::{Limb, Voxel, Vxl, VxlWriter, column_bytes};

use crate::palette;
use crate::solid::{Model, V};

/// Model units per cell.
// spec: S-0105 Constants (model units per lepton) with 256 leptons a cell
pub const UNITS: f32 = 42.4;

/// Voxels to a model unit: the grid is finer than the picture, so that small
/// parts and round outlines keep their shape. The bounds shrink it back.
// spec: S-0105 F4 (voxel size from the bounds and the grid size)
const FINE: f32 = 2.0;

/// The scale stored with every section: a model unit in the units of the
/// animation file's shifts.
const SCALE: f32 = 1.0 / 12.0;

/// A moving section of a body.
#[derive(Clone, Debug)]
pub struct Section {
    /// Its shape.
    pub model: Model,
    /// The point it swings about.
    pub pivot: V,
    /// The swing about the vertical axis, radians.
    pub swing: f32,
    /// The lift at the top of the step, cells.
    pub lift: f32,
    /// The phase of its step from 0 to 1.
    pub phase: f32,
}

impl Section {
    /// A section that does not move.
    pub fn fixed(model: Model) -> Self {
        Self {
            model,
            pivot: V(0.0, 0.0, 0.0),
            swing: 0.0,
            lift: 0.0,
            phase: 0.0,
        }
    }
}

/// A vehicle, ship or aircraft.
#[derive(Clone, Debug, Default)]
pub struct Craft {
    /// The body's sections.
    pub body: Vec<Section>,
    /// The turret, if it has one.
    pub turret: Option<Model>,
    /// The turret's barrel, if it is a part of its own.
    pub barrel: Option<Model>,
}

/// Animation frames of a walking body.
const STEPS: usize = 12;

fn limb(model: &Model, number: usize) -> Option<Limb> {
    let (lo, hi) = model.bounds()?;
    let cell = 1.0 / (UNITS * FINE);
    let rounds = model.balls();
    let lo = [lo.0, lo.1, lo.2].map(|v| (v * UNITS * FINE).floor() as i32 - 1);
    let hi = [hi.0, hi.1, hi.2].map(|v| (v * UNITS * FINE).ceil() as i32 + 1);
    let n: [i32; 3] = [0, 1, 2].map(|a| (hi[a] - lo[a]).clamp(1, 250));
    let point = |x: i32, y: i32, z: i32| {
        V(
            ((lo[0] + x) as f32 + 0.5) * cell,
            ((lo[1] + y) as f32 + 0.5) * cell,
            ((lo[2] + z) as f32 + 0.5) * cell,
        )
    };
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    let mut full = vec![false; (n[0] * n[1] * n[2]) as usize];
    for z in 0..n[2] {
        for y in 0..n[1] {
            for x in 0..n[0] {
                full[at(x, y, z)] = model.sample(point(x, y, z)).is_some();
            }
        }
    }
    let solid = |x: i32, y: i32, z: i32| {
        (0..n[0]).contains(&x)
            && (0..n[1]).contains(&y)
            && (0..n[2]).contains(&z)
            && full[at(x, y, z)]
    };
    // spec: S-0105 claim 18 (the normal tables)
    let normals = glasnost_render::voxel::normal_table(4);
    let mut voxels = Vec::new();
    for y in 0..n[1] {
        for x in 0..n[0] {
            for z in 0..n[2] {
                if !solid(x, y, z) {
                    continue;
                }
                let open = [
                    (1, 0, 0),
                    (-1, 0, 0),
                    (0, 1, 0),
                    (0, -1, 0),
                    (0, 0, 1),
                    (0, 0, -1),
                ]
                .iter()
                .any(|d| !solid(x + d.0, y + d.1, z + d.2));
                if !open {
                    continue;
                }
                let p = point(x, y, z);
                let Some((m, nn)) = model.sample(p) else {
                    continue;
                };
                // Average the surface's own normal with the open directions,
                // which keeps thin parts lit.
                let mut o = V(0.0, 0.0, 0.0);
                for (dx, dy, dz) in ball(3) {
                    if !solid(x + 2 * dx, y + 2 * dy, z + 2 * dz) {
                        o = o + V(dx as f32, dy as f32, dz as f32);
                    }
                }
                let nn = (nn.unit().times(1.2) + o.unit().times(0.45)).unit();
                let normal = normals
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, t[0] * nn.0 + t[1] * nn.1 + t[2] * nn.2))
                    .fold((0, f32::MIN), |b, v| if v.1 > b.1 { v } else { b })
                    .0;
                let (tone, _) = m.detail(p, nn);
                let open = model.open(&rounds, p, nn);
                let tone = tone
                    * (0.62 + 0.42 * open)
                    * relief(&solid, x, y, z)
                    * (0.78 + 0.22 * under(z, n[2]));
                let color = if m.house {
                    palette::house(0.80 * tone)
                } else if m.glow {
                    palette::lamp(m.rgb)
                } else {
                    palette::nearest(m.rgb.map(|c| c * tone))
                };
                voxels.push(Voxel {
                    x: x as u8,
                    y: y as u8,
                    z: z as u8,
                    color,
                    normal: normal as u8,
                });
            }
        }
    }
    thicken(&mut voxels, n, &full);
    let size = n.map(|v| v as u8);
    let f = |v: f32| F32Bits::new(v);
    Some(Limb {
        name: name(&format!("part{number}")).to_vec(),
        number: number as u32,
        header_raw: [1, 0],
        scale: f(SCALE),
        transform: IDENTITY.map(|r| r.map(f)),
        min: lo.map(|v| f(v as f32 / FINE)),
        max: [0, 1, 2].map(|a| f((lo[a] + n[a]) as f32 / FINE)),
        size,
        normals_mode: 4,
        columns: column_bytes(&voxels, size),
        voxels,
    })
}

/// Light at the foot of a hull: 0 at its lowest layers and 1 above.
fn under(z: i32, height: i32) -> f32 {
    ((z as f32 + 0.5) / (height as f32 * 0.34)).min(1.0)
}

/// Edges catch the light and creases lose it: a factor from how much of the
/// space around a voxel is filled, against one half on a flat face.
fn relief(solid: &impl Fn(i32, i32, i32) -> bool, x: i32, y: i32, z: i32) -> f32 {
    let (mut near, mut all) = (0, 0);
    for (dx, dy, dz) in ball(3) {
        all += 1;
        near += i32::from(solid(x + 2 * dx, y + 2 * dy, z + 2 * dz));
    }
    let k = near as f32 / all as f32;
    // Gentle curves stay even; only true edges and creases show.
    if k > 0.68 {
        1.0 - 1.7 * (k - 0.68)
    } else if k < 0.46 {
        1.0 + 0.60 * (0.46 - k)
    } else {
        1.0
    }
}

/// Grows the surface inward by a few layers of its own colour, so that no
/// far surface shows between its voxels.
fn thicken(voxels: &mut Vec<Voxel>, n: [i32; 3], full: &[bool]) {
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    let mut done = vec![false; full.len()];
    for v in voxels.iter() {
        done[at(v.x.into(), v.y.into(), v.z.into())] = true;
    }
    let mut from = 0;
    for _ in 0..4 {
        let to = voxels.len();
        for i in from..to {
            let v = voxels[i];
            for (dx, dy, dz) in cube() {
                let (x, y, z) = (
                    i32::from(v.x) + dx,
                    i32::from(v.y) + dy,
                    i32::from(v.z) + dz,
                );
                let inside =
                    (0..n[0]).contains(&x) && (0..n[1]).contains(&y) && (0..n[2]).contains(&z);
                if inside && full[at(x, y, z)] && !done[at(x, y, z)] {
                    done[at(x, y, z)] = true;
                    voxels.push(Voxel {
                        x: x as u8,
                        y: y as u8,
                        z: z as u8,
                        ..v
                    });
                }
            }
        }
        from = to;
    }
    voxels.sort_unstable_by_key(|v| (v.y, v.x, v.z));
}

const IDENTITY: [[f32; 4]; 3] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

/// The steps to the voxels within `r`.
fn ball(r: i32) -> impl Iterator<Item = (i32, i32, i32)> {
    let line = move || -r..=r;
    line()
        .flat_map(move |z| line().flat_map(move |y| line().map(move |x| (x, y, z))))
        .filter(move |d| d.0 * d.0 + d.1 * d.1 + d.2 * d.2 <= r * r + 1)
}

fn cube() -> impl Iterator<Item = (i32, i32, i32)> {
    (0..27).map(|i| (i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1))
}

fn name(s: &str) -> [u8; 16] {
    let mut out = [0; 16];
    for (o, b) in out.iter_mut().zip(s.bytes().take(15)) {
        *o = b;
    }
    out
}

/// The model file and its animation file.
pub fn files(sections: &[Section]) -> (Vec<u8>, Vec<u8>) {
    let limbs: Vec<(Limb, &Section)> = sections
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((limb(&s.model, i)?, s)))
        .collect();
    let moving = limbs.iter().any(|(_, s)| s.swing != 0.0 || s.lift != 0.0);
    let frames = if moving { STEPS } else { 1 };
    let mut matrices = Vec::new();
    for f in 0..frames {
        for (_, s) in &limbs {
            let a = (f as f32 / STEPS as f32 + s.phase) * std::f32::consts::TAU;
            let (sin, cos) = (s.swing * a.sin()).sin_cos();
            let p = s.pivot.times(UNITS);
            let up = s.lift * UNITS * a.cos().max(0.0);
            let shift = [
                p.0 - (cos * p.0 - sin * p.1),
                p.1 - (sin * p.0 + cos * p.1),
                up,
            ]
            .map(|v| v / SCALE);
            matrices.push(
                [
                    [cos, -sin, 0.0, shift[0]],
                    [sin, cos, 0.0, shift[1]],
                    [0.0, 0.0, 1.0, shift[2]],
                ]
                .map(|r| r.map(F32Bits::new)),
            );
        }
    }
    let hva = Hva {
        name: name("freepack"),
        limb_names: (0..limbs.len())
            .map(|i| name(&format!("part{i}")))
            .collect(),
        matrices,
    };
    let mut colors = [Rgb8::new(0, 0, 0); 256];
    for (c, m) in colors.iter_mut().zip(palette::master()) {
        let v = m.map(|x| (x * 63.0) as u8);
        *c = Rgb8::new(v[0], v[1], v[2]);
    }
    let vxl = Vxl {
        palette_count: 1,
        header_raw: [0x10, 0x1F],
        palette: Palette { colors },
        limbs: limbs.into_iter().map(|(l, _)| l).collect(),
    };
    (VxlWriter { model: &vxl }.write(), hva.write())
}

impl Craft {
    /// The craft `k` times as large.
    pub fn scale(mut self, k: f32) -> Self {
        for s in &mut self.body {
            s.model = s.model.scale(k);
            s.pivot = s.pivot.times(k);
        }
        self.turret = self.turret.map(|m| m.scale(k));
        self.barrel = self.barrel.map(|m| m.scale(k));
        self
    }

    /// Its files: suffix (`""`, `"TUR"`, `"BARL"`), model and animation.
    pub fn files(&self) -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
        let mut out = Vec::new();
        let (v, h) = files(&self.body);
        out.push(("", v, h));
        for (suffix, m) in [("TUR", &self.turret), ("BARL", &self.barrel)] {
            if let Some(m) = m {
                let (v, h) = files(&[Section::fixed(m.clone())]);
                out.push((suffix, v, h));
            }
        }
        out
    }

    /// The whole craft as one model in sprite space (y to the south), for
    /// its icon.
    pub fn whole(&self) -> Model {
        let mut m = Model::new();
        for s in &self.body {
            m.add(&s.model);
        }
        for t in [&self.turret, &self.barrel].into_iter().flatten() {
            m.add(t);
        }
        m.mirror_y()
    }
}
