//! Voxel model files (body, turret, barrel) from the pack's solid models.
//!
//! A craft is modelled in cells with x forward, y left and z up, its
//! origin on the ground under its middle.

use std::collections::BTreeMap;

use glasnost_fmt::bytes::F32Bits;
use glasnost_fmt::hva::Hva;
use glasnost_fmt::image::{Palette, Rgb8};
use glasnost_fmt::vxl::{Limb, Voxel, Vxl, VxlWriter, column_bytes};

use crate::palette;
use crate::solid::{Model, Pattern, V, smooth};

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

/// The part of a craft that casts its shadow.
#[derive(Clone, Copy, Debug, Default)]
pub enum Footprint {
    /// Full silhouette with a small penumbra.
    #[default]
    Body,
    /// The small patch below an amphibious carrier's skirt.
    Skirt,
    /// Only the hull at the waterline.
    Waterline,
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
    /// Forward displacement of the pivot in leptons, after scaling.
    pub turret_offset: i32,
    /// The shape of its shadow.
    pub footprint: Footprint,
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
    let owner = model.owners(point(0, 0, 0), cell, n);
    let full: Vec<bool> = owner.iter().map(|&o| o > 0).collect();
    // Neighbours share their share of open sky.
    let mut sky = vec![f32::NAN; full.len()];
    let solid = |x: i32, y: i32, z: i32| {
        (0..n[0]).contains(&x)
            && (0..n[1]).contains(&y)
            && (0..n[2]).contains(&z)
            && full[at(x, y, z)]
    };
    // spec: S-0105 claim 18 (the normal tables)
    let normals = glasnost_render::voxel::normal_table(4);
    // The skin first, with the light on each of its voxels.
    let near = [0, 1, 2, 3, 4].map(|r| ball(r).collect::<Vec<_>>());
    let mut skin = Vec::new();
    let mut light = vec![f32::NAN; full.len()];
    let mut facing = vec![V(0.0, 0.0, 0.0); full.len()];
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
                let (m, nn) = model.owned(owner[at(x, y, z)], p);
                // Average the surface's own normal with the open directions,
                // which keeps thin parts lit.
                let mut o = V(0.0, 0.0, 0.0);
                for (dx, dy, dz) in near[3].iter().copied() {
                    if !solid(x + 2 * dx, y + 2 * dy, z + 2 * dz) {
                        o = o + V(dx as f32, dy as f32, dz as f32);
                    }
                }
                let mut nn = (nn.unit().times(1.2) + o.unit().times(0.32)).unit();
                // The top row of a wall belongs to the deck as well: lit as
                // wall alone, small steps in a wing show as dark dots.
                if nn.2.abs() < 0.45 && !solid(x, y, z + 1) {
                    nn = (nn + V(0.0, 0.0, 1.1)).unit();
                }
                let normal = normals
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, t[0] * nn.0 + t[1] * nn.1 + t[2] * nn.2))
                    .fold((0, f32::MIN), |b, v| if v.1 > b.1 { v } else { b })
                    .0;
                let (tone, _) = m.detail(p, nn);
                // Fine marks on a round plate would break its shine into
                // specks at this size; only seams stay.
                let flat = nn.0.abs().max(nn.1.abs()).max(nn.2.abs()) > 0.94;
                let bands = matches!(m.pattern, Pattern::Hazard(_) | Pattern::Ribs(_));
                let tone = if bands || flat {
                    tone
                } else if tone > 0.60 {
                    1.0 + 0.30 * (tone - 1.0)
                } else {
                    0.5 + 0.5 * tone
                };
                let block = &mut sky[at(x / 2, y / 2, z / 2)];
                if block.is_nan() {
                    *block = model.open(&rounds, p, nn);
                }
                let open = *block;
                // The engine leaves decks in shade (S-0105 claim 17), so they
                // bring the light of the sky in their own colour, and faces
                // that look down fall dark.
                let lit = if nn.2 > 0.0 {
                    0.83 + 0.75 * nn.2.powf(1.4)
                } else {
                    0.73 + 0.58 * nn.2
                };
                light[at(x, y, z)] = lit * (0.28 + 0.80 * open) * (0.82 + 0.18 * under(z, n[2]));
                // Bare metal shows where edges are worn, and grime lies low.
                let worn = worn(&solid, x, y, z) * (0.35 + 0.65 * nn.2.max(0.0));
                facing[at(x, y, z)] = nn;
                let edge = relief(&solid, x, y, z);
                skin.push((x, y, z, p, m, nn, normal, tone, open, worn, edge));
            }
        }
    }
    // On a curve the steps of the grid would each catch another light. The
    // skin takes the mean direction of what lies about it, so that a curve is
    // shaded as one.
    let steps = facing.clone();
    for (x, y, z, _, _, nn, normal, ..) in &mut skin {
        let mut sum = V(0.0, 0.0, 0.0);
        for (dx, dy, dz) in near[3].iter().copied() {
            let (a, b, c) = (*x + dx, *y + dy, *z + dz);
            if solid(a, b, c) {
                let o = steps[at(a, b, c)];
                sum = sum + o.times((o.dot(*nn) - 0.45).max(0.0));
            }
        }
        if sum.len() > 1e-3 {
            *nn = sum.unit();
            facing[at(*x, *y, *z)] = *nn;
            *normal = normals
                .iter()
                .enumerate()
                .map(|(i, t)| (i, t[0] * nn.0 + t[1] * nn.1 + t[2] * nn.2))
                .fold((0, f32::MIN), |b, v| if v.1 > b.1 { v } else { b })
                .0;
        }
    }
    // The table's directions are coarse. Where two of them fit a curve about
    // as well they would alternate as grain: the more common one wins.
    let mut ways = vec![u16::MAX; full.len()];
    for _ in 0..2 {
        for v in &skin {
            ways[at(v.0, v.1, v.2)] = v.6 as u16;
        }
        for (x, y, z, _, _, nn, normal, ..) in &mut skin {
            let mut votes: Vec<(u32, u16)> = Vec::new();
            for (dx, dy, dz) in near[4].iter().copied() {
                let (a, b, c) = (*x + dx, *y + dy, *z + dz);
                if solid(a, b, c) && facing[at(a, b, c)].dot(*nn) > 0.86 {
                    let w = ways[at(a, b, c)];
                    match votes.iter_mut().find(|v| v.1 == w) {
                        _ if w == u16::MAX => {}
                        Some(v) => v.0 += 1,
                        None => votes.push((1, w)),
                    }
                }
            }
            if let Some((_, w)) = votes.into_iter().max() {
                *normal = usize::from(w);
            }
        }
    }
    // Marks smaller than a pixel would only flicker: each voxel takes the
    // tone of its neighbours of the same stuff that lie the same way.
    let mut mark = vec![(f32::NAN, 0.0f32, [0.0f32; 3]); full.len()];
    for &(x, y, z, _, m, _, _, tone, _, worn, edge) in &skin {
        mark[at(x, y, z)] = (tone * edge, worn, m.rgb);
    }
    let mut voxels = Vec::new();
    let mut rims = BTreeMap::new();
    let mut folds = BTreeMap::new();
    for (x, y, z, p, m, nn, normal, _, open, _, _) in skin {
        let deep = filled(&solid, x, y, z);
        if deep > 0.635 {
            folds.insert((x, y, z), deep);
        }
        let (mut tone, mut worn, mut all) = (0.0, 0.0, 0.0);
        for (dx, dy, dz) in near[2].iter().copied() {
            let (a, b, c) = (x + dx, y + dy, z + dz);
            if !solid(a, b, c) {
                continue;
            }
            let (t, w, rgb) = mark[at(a, b, c)];
            if !t.is_nan() && rgb == m.rgb {
                let k = (facing[at(a, b, c)].dot(nn) - 0.55).max(0.0);
                tone += k * t;
                worn += k * w;
                all += k;
            }
        }
        let (tone, worn) = if all > 0.0 {
            (tone / all, worn / all)
        } else {
            (mark[at(x, y, z)].0, mark[at(x, y, z)].1)
        };
        // Light runs smoothly over the skin, without grain.
        let (mut sum, mut count) = (0.0, 0.0);
        for (dx, dy, dz) in near[4].iter().copied() {
            let (x, y, z) = (x + dx, y + dy, z + dz);
            if solid(x, y, z) && !light[at(x, y, z)].is_nan() {
                let i = at(x, y, z);
                // Only what lies the same way round lends its light.
                let w = (facing[i].dot(nn) - 0.70).max(0.0);
                sum += w * light[i];
                count += w;
            }
        }
        let even = if count > 0.0 {
            sum / count
        } else {
            light[at(x, y, z)]
        };
        // A soft reflection of the sky on the slope of a hull, a narrower
        // strip of land below it. Only exposed metal carries a hard glint.
        let band = m.metal
            * (0.66 * (-((nn.2 - 0.66) / 0.21).powi(2)).exp()
                - 0.28 * (-((nn.2 - 0.18) / 0.22).powi(2)).exp());
        // Where it is brightest the light itself lies on it.
        let spot = m.metal * (-((nn.2 - 0.66) / 0.10).powi(2)).exp() * open;
        // And a sheen lies slantwise over its broad faces, dark beside it.
        let slant = (p.0 + 0.7 * p.1 + 0.9 * p.2 + 9.0).rem_euclid(0.62) / 0.62 - 0.5;
        let sheen =
            (-(slant / 0.10).powi(2)).exp() - 0.45 * (-((slant - 0.24) / 0.12).powi(2)).exp();
        let broad = nn.0.abs().max(nn.1.abs()).max(nn.2.abs()) > 0.94;
        let band = band
            + if broad {
                // Decks shine; upright plates have their light from above alone.
                0.19 * m.metal * sheen * nn.2.max(0.0)
            } else {
                0.0
            };
        // Upright metal runs from a dark foot to a bright shoulder.
        let high = (z as f32 + 0.5) / n[2] as f32;
        let run = 1.0 + 0.82 * m.metal.max(0.45) * (1.0 - nn.2.abs()) * (high - 0.46);
        // Broad plates darken from one end to the other and in slow swells,
        // as an airbrush leaves them.
        let swell = smooth(p.0 * 2.3 + 60.0, (p.1 + 1.3 * p.2) * 2.3 + 60.0, 29) - 0.5;
        let along = (x as f32 + 0.5) / n[0] as f32 - 0.5;
        let wash = 1.0 + 0.09 * swell + if broad { 0.22 * along } else { 0.0 };
        // Dirt clings to its foot.
        let dirt = 1.0 - 0.27 * ((0.22 - high) / 0.15).clamp(0.0, 1.0);
        let tone = tone * even * run * (1.0 + band) * wash * dirt;
        // The upper edge of a plate, where it drops by more than a pixel.
        let drop = |dx: i32, dy: i32| {
            solid(x - 2 * dx, y - 2 * dy, z)
                && (1..4).any(|w| {
                    (0..3).all(|k| !solid(x + w * dx, y + w * dy, z - k))
                        && (1..w).all(|i| solid(x + i * dx, y + i * dy, z))
                })
        };
        let rim = (m.metal > 0.12 || m.house)
            && !m.glow
            && (1..4).all(|k| !solid(x, y, z + k))
            && [(1, 0), (-1, 0), (0, 1), (0, -1)]
                .iter()
                .any(|d| drop(d.0, d.1));
        if rim && m.house {
            rims.insert((x, y, z), palette::house(1.0));
        }
        let color = if m.house {
            // Its shades run wider than those of bare plate.
            // Gloss lies along its shoulders and in a slanting streak over
            // its decks; its foot goes deep.
            let gloss = 0.27 * (-((nn.2 - 0.64) / 0.20).powi(2)).exp()
                + if broad {
                    0.13 * sheen * nn.2.max(0.0)
                } else {
                    0.0
                };
            // Keep recognition bands continuous across adjacent plates.
            palette::house((0.46 + 0.24 * worn + gloss) * tone.powf(1.08))
        } else if m.glow {
            // White-hot above, cooler toward the rim and below.
            // Lift fire under a hull flickers from white to nearly out.
            let low = 1.0 - ((z as f32 / n[2] as f32) / 0.22).min(1.0);
            let wave = smooth(p.0 * 9.0 + 60.0, p.1 * 9.0 + 60.0, 23) - 0.55;
            palette::burning(
                m.rgb,
                0.48 + 0.43 * nn.2 + 0.20 * (open - 0.7) + 0.72 * low * wave,
            )
        } else {
            // Lamps tint what is close to them.
            let spill = [(3, 0.42), (6, 0.18)].into_iter().find_map(|(r, w)| {
                [
                    (1, 0, 0),
                    (-1, 0, 0),
                    (0, 1, 0),
                    (0, -1, 0),
                    (0, 0, 1),
                    (0, 0, -1),
                ]
                .into_iter()
                .map(|d| (x + r * d.0, y + r * d.1, z + r * d.2))
                .filter(|q| solid(q.0, q.1, q.2))
                .map(|q| model.owned(owner[at(q.0, q.1, q.2)], p).0)
                .find(|l| l.glow)
                .map(|l| (l.rgb, w))
            });
            match spill {
                Some((l, w)) => {
                    palette::nearest([0, 1, 2].map(|i| m.rgb[i] * tone * (1.0 - w) + l[i] * w))
                }
                // Bright metal stays in its own hue, or it would speckle.
                None => {
                    // Bare edges of plate shine; the faces beside them do not.
                    // The upper rim of a plate catches the sun as a hard line.
                    // It is as wide as a pixel and a half, or it would break
                    // up into dots.

                    if rim {
                        let shine = (1.46 * tone).clamp(1.12, 1.84);
                        rims.insert(
                            (x, y, z),
                            // However dark the plate, its edge is bare steel.
                            palette::lit(
                                m.rgb
                                    .map(|c| c.max(0.44 * m.metal.max(0.7)) * 0.75 + c * 0.25),
                                shine,
                                0.48 * m.metal.max(0.6),
                            ),
                        );
                    }
                    // The sun lies on round metal as a short hard streak, on
                    // whichever side of it one looks.
                    let turn = nn.1.atan2(nn.0);
                    let round = near[3].iter().copied().any(|d| {
                        let q = (x + d.0, y + d.1, z + d.2);
                        solid(q.0, q.1, q.2) && {
                            let k = facing[at(q.0, q.1, q.2)].dot(nn);
                            (0.60..0.985).contains(&k)
                        }
                    });
                    if m.metal > 0.82
                        && round
                        && !broad
                        && open > 0.55
                        && (nn.2 - 0.68).abs() < 0.085
                        && (2.0 * turn).cos().abs() > 0.80
                    {
                        rims.insert(
                            (x, y, z),
                            palette::lit(m.rgb.map(|c| 0.5 * c + 0.30), 2.0, 0.75),
                        );
                    }
                    let glint = 1.0 + 0.74 * m.metal * worn * nn.2.max(0.0);
                    palette::lit(
                        m.rgb,
                        (tone * glint).min(1.60 + 0.48 * m.metal * worn),
                        (0.09 + 0.36 * m.metal) * worn + 0.19 * spot,
                    )
                }
            }
        };
        voxels.push(Voxel {
            x: x as u8,
            y: y as u8,
            z: z as u8,
            color,
            normal: normal as u8,
        });
    }
    // A wide median filter erases the hubs, grille slats and light piping.
    // The second pass fits inside a single pixel either side of the sample.
    calm(&mut voxels, n, 3, 11);
    calm(&mut voxels, n, 2, 4);
    // Where two parts meet, a dark line runs between them.
    for v in &mut voxels {
        let (x, y, z) = (i32::from(v.x), i32::from(v.y), i32::from(v.z));
        if let Some(&k) = folds.get(&(x, y, z)) {
            let run = near[4]
                .iter()
                .copied()
                .filter(|d| folds.contains_key(&(x + d.0, y + d.1, z + d.2)))
                .count();
            if run >= 14 {
                v.color = palette::darker(v.color, (2.0 + 26.0 * (k - 0.635)).min(6.0) as u8);
            }
        }
    }
    // Only edges long enough to be seen as lines shine.
    for v in &mut voxels {
        let (x, y, z) = (i32::from(v.x), i32::from(v.y), i32::from(v.z));
        if let Some(&c) = rims.get(&(x, y, z)) {
            let run = near[4]
                .iter()
                .copied()
                .filter(|d| rims.contains_key(&(x + d.0, y + d.1, z + d.2)))
                .count();
            if run >= 29 {
                v.color = c;
            }
        }
    }
    settle(&mut voxels);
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

/// A voxel is smaller than a pixel: what is to be seen must be wider than
/// one. Each takes the middle tone of those of its own hue about it, and one
/// whose hue is rare there the middle of all.
fn calm(voxels: &mut [Voxel], n: [i32; 3], r: i32, far: i32) {
    const NONE: u16 = u16::MAX;
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    let mut all = vec![NONE; (n[0] * n[1] * n[2]) as usize];
    for v in voxels.iter() {
        all[at(v.x.into(), v.y.into(), v.z.into())] = v.color.into();
    }
    let light: Vec<f32> = (0..=255).map(palette::light).collect();
    let steps: Vec<_> = ball(r)
        .filter(|d| d.0 * d.0 + d.1 * d.1 + d.2 * d.2 <= far)
        .collect();
    let mut near: Vec<u8> = Vec::new();
    for v in voxels.iter_mut() {
        if v.color >= palette::LAMPS {
            continue;
        }
        near.clear();
        near.extend(steps.iter().filter_map(|d| {
            let (x, y, z) = (
                i32::from(v.x) + d.0,
                i32::from(v.y) + d.1,
                i32::from(v.z) + d.2,
            );
            let inside = (0..n[0]).contains(&x) && (0..n[1]).contains(&y) && (0..n[2]).contains(&z);
            let c = if inside { all[at(x, y, z)] } else { NONE };
            u8::try_from(c).ok().filter(|&c| c < palette::LAMPS)
        }));
        let hue = v.color / 16;
        let kin = near.iter().filter(|&&c| c / 16 == hue).count();
        if 5 * kin >= near.len() {
            near.retain(|c| c / 16 == hue);
        }
        near.sort_by(|a, b| light[usize::from(*a)].total_cmp(&light[usize::from(*b)]));
        v.color = near[near.len() / 2];
    }
}

/// Gives a speck that no neighbour comes near in brightness the tone of the
/// neighbour nearest to it, so that plates stay clean. Lamps keep theirs.
fn settle(voxels: &mut [Voxel]) {
    let all: BTreeMap<(u8, u8, u8), u8> =
        voxels.iter().map(|v| ((v.x, v.y, v.z), v.color)).collect();
    for v in voxels.iter_mut() {
        if v.color >= palette::LAMPS {
            continue;
        }
        let own = palette::light(v.color);
        let mut kin = 0;
        let mut best: Option<(f32, u8)> = None;
        for d in 0..27i32 {
            let at = |a: u8, k: i32| u8::try_from(i32::from(a) + k - 1).ok();
            let (Some(x), Some(y), Some(z)) = (at(v.x, d % 3), at(v.y, d / 3 % 3), at(v.z, d / 9))
            else {
                continue;
            };
            let Some(&c) = all
                .get(&(x, y, z))
                .filter(|&&c| d != 13 && c < palette::LAMPS)
            else {
                continue;
            };
            let gap = (palette::light(c) - own).abs();
            kin += i32::from(gap < 0.07);
            if best.is_none_or(|b| gap < b.0) {
                best = Some((gap, c));
            }
        }
        if let Some((_, c)) = best.filter(|_| kin < 2) {
            v.color = c;
        }
    }
}

/// Light at the foot of a hull: 0 at its lowest layers and 1 above.
fn under(z: i32, height: i32) -> f32 {
    ((z as f32 + 0.5) / (height as f32 * 0.34)).min(1.0)
}

/// How much of the space close around a voxel is filled, from 0 to 1.
fn filled(solid: &impl Fn(i32, i32, i32) -> bool, x: i32, y: i32, z: i32) -> f32 {
    let (mut near, mut all) = (0, 0);
    for (dx, dy, dz) in ball(3) {
        all += 1;
        near += i32::from(solid(x + 2 * dx, y + 2 * dy, z + 2 * dz));
    }
    near as f32 / all as f32
}

/// Edges catch the light and creases lose it: a factor from how much of the
/// space around a voxel is filled, against one half on a flat face.
fn relief(solid: &impl Fn(i32, i32, i32) -> bool, x: i32, y: i32, z: i32) -> f32 {
    let k = filled(solid, x, y, z);
    // Gentle curves stay even; only true edges and creases show.
    if k > 0.64 {
        1.0 - 3.2 * (k - 0.64)
    } else if k < 0.46 {
        // Paint wears off the edges.
        1.0 + 2.3 * (0.46 - k)
    } else {
        1.0
    }
}

/// How sharply an edge juts out at a voxel, from 0 to 1.
fn worn(solid: &impl Fn(i32, i32, i32) -> bool, x: i32, y: i32, z: i32) -> f32 {
    let (mut near, mut all) = (0, 0);
    for (dx, dy, dz) in ball(2) {
        all += 1;
        near += i32::from(solid(x + 2 * dx, y + 2 * dy, z + 2 * dz));
    }
    ((0.40 - near as f32 / all as f32) * 8.0).clamp(0.0, 1.0)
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

/// A section over the same box as `l` with one voxel for each model unit. It
/// holds a single voxel, a copy of one that `l` shows in the same place.
fn plain(l: &Limb) -> Option<Limb> {
    let size = l.size.map(|v| (f32::from(v) / FINE).round().max(1.0) as u8);
    let v = l.voxels.get(l.voxels.len() / 2)?;
    let down = |v: u8, n: u8| ((f32::from(v) / FINE) as u8).min(n - 1);
    let voxels = vec![Voxel {
        x: down(v.x, size[0]),
        y: down(v.y, size[1]),
        z: down(v.z, size[2]),
        ..*v
    }];
    Some(Limb {
        name: name("size").to_vec(),
        size,
        columns: column_bytes(&voxels, size),
        voxels,
        ..l.clone()
    })
}

/// The section that casts the shadow, as the art settings name it.
// spec: S-0105 Import mapping (`ShadowIndex`)
pub const SHADOW_SECTION: usize = 1;

/// A flat sheet on the ground under all of `limbs`. Its columns are present
/// but hold no voxel: they mark the shadow and show nothing themselves.
// spec: S-0105 claim 30 (the shadow is the footprint of one section, by its present columns)
fn shade(limbs: &[&Limb], shape: Footprint) -> Option<Limb> {
    // At sea, keep the contact line tight to the hull, even where a
    // deck or gun overhangs it. A hovercraft rises clear of its shadow,
    // so take just the low, load-bearing part inside the skirt.
    let (margin, height) = match shape {
        Footprint::Body => (3, f32::INFINITY),
        Footprint::Skirt => (0, 4.0),
        Footprint::Waterline => (0, 1.0),
    };
    let first = limbs.first()?;
    // The columns that hold anything, in model units.
    let mut feet = std::collections::BTreeSet::new();
    let floor = match shape {
        Footprint::Waterline => 0.0,
        _ => limbs
            .iter()
            .map(|l| l.min[2].get())
            .fold(f32::MAX, f32::min),
    };
    for l in limbs {
        let lo = l.min.map(|v| v.get());
        for v in &l.voxels {
            if (lo[2] + f32::from(v.z) / FINE).abs() > height {
                continue;
            }
            let at = |lo: f32, v: u8| (lo + f32::from(v) / FINE).floor() as i32;
            feet.insert((at(lo[0], v.x), at(lo[1], v.y)));
        }
    }
    let x = feet.iter().map(|p| p.0);
    let y = feet.iter().map(|p| p.1);
    let lo = [x.clone().min()? - margin, y.clone().min()? - margin];
    let hi = [x.max()? + margin + 1, y.max()? + margin + 1];
    let size = [0, 1].map(|a| (hi[a] - lo[a]).min(250) as u8);
    let mut columns = Vec::new();
    for y in 0..size[1] {
        for x in 0..size[0] {
            let (cx, cy) = (lo[0] + i32::from(x), lo[1] + i32::from(y));
            let near = if matches!(shape, Footprint::Skirt) {
                // The cushion clears the surface. Keep a single patch of
                // shade beneath it, feathered out before the boarding ramp.
                let offset = |v, n| (2.0 * f32::from(v) + 1.0) / f32::from(n) - 1.0;
                let d = offset(x, size[0]).powi(2) + offset(y, size[1]).powi(2);
                d < 0.62 + 0.31 * crate::solid::noise(cx, cy, 60)
            } else {
                (-margin..=margin).any(|j| {
                    (-margin..=margin).any(|i| {
                        i * i + j * j <= margin * margin && feet.contains(&(cx + i, cy + j))
                    })
                })
            };
            columns.push(near.then(|| vec![1, 0, 0]));
        }
    }
    let size = [size[0], size[1], 1];
    let f = |v: i32| F32Bits::new(v as f32);
    Some(Limb {
        name: name("shade").to_vec(),
        min: [f(lo[0]), f(lo[1]), F32Bits::new(floor)],
        max: [
            f(lo[0] + i32::from(size[0])),
            f(lo[1] + i32::from(size[1])),
            F32Bits::new(floor + 1.0),
        ],
        size,
        columns,
        voxels: Vec::new(),
        ..(*first).clone()
    })
}

/// The model file and its animation file. A `body` gets the two sections that
/// set its rocking and its shadow.
pub fn files(sections: &[Section], body: bool) -> (Vec<u8>, Vec<u8>) {
    part_files(sections, body.then_some(Footprint::Body))
}

fn part_files(sections: &[Section], footprint: Option<Footprint>) -> (Vec<u8>, Vec<u8>) {
    let still = Section::fixed(Model::new());
    let mut limbs: Vec<(Limb, &Section)> = sections
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((limb(&s.model, i)?, s)))
        .collect();
    // A body rocks by the grid size of its first section, a voxel for a model
    // unit, so a section of that size leads the fine ones.
    // spec: S-0504 F5 (rocking size from the first section's grid)
    if let Some(shape) = footprint {
        let fine: Vec<&Limb> = limbs.iter().map(|(l, _)| l).collect();
        let sheet = shade(&fine, shape).map(|l| (l, &still));
        let first = limbs.first().and_then(|(l, s)| Some((plain(l)?, *s)));
        if let (Some(first), Some(sheet)) = (first, sheet) {
            limbs.splice(0..0, [first, sheet]);
        }
    }
    for (i, (l, _)) in limbs.iter_mut().enumerate() {
        l.number = i as u32;
    }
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
        let (v, h) = part_files(&self.body, Some(self.footprint));
        out.push(("", v, h));
        for (suffix, m) in [("TUR", &self.turret), ("BARL", &self.barrel)] {
            if let Some(m) = m {
                // Keep the assembled model in hull coordinates for the icon.
                // A separate voxel turns about its own origin instead.
                // spec: S-0313 claim 11 (TurretOffset), S-0105 F2
                let pivot = V(-self.turret_offset as f32 / 256.0, 0.0, 0.0);
                let (v, h) = files(&[Section::fixed(m.at(pivot))], false);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid::mat;

    /// A body rocks by its real size and casts a shadow wider than itself.
    // spec: S-0504 F5 (rocking size); S-0105 claim 30 (shadow footprint)
    #[test]
    fn bodies_lead_with_size_and_shadow() {
        let mut m = Model::new();
        m.slab(V(-0.5, -0.25, 0.0), V(1.0, 0.5, 0.3), mat(0.5, 0.5, 0.5));
        let craft = Craft {
            body: vec![Section::fixed(m.clone())],
            turret: Some(m),
            barrel: None,
            ..Craft::default()
        };
        let files = craft.files();
        let body = Vxl::parse(&files[0].1).unwrap();
        let [size, shade, hull] = &body.limbs[..] else {
            panic!("{} sections", body.limbs.len());
        };
        assert!((i32::from(size.size[0]) - UNITS as i32).abs() <= 3);
        assert_eq!((size.min, size.max), (hull.min, hull.max));
        assert_eq!(body.limbs[SHADOW_SECTION].name, shade.name);
        assert!(shade.voxels.is_empty());
        let marked = shade.columns.iter().flatten().count() as f32;
        assert!(marked > UNITS * UNITS * 0.5);
        assert_eq!(Vxl::parse(&files[1].1).unwrap().limbs.len(), 1);
    }
}
