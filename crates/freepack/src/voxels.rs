//! Voxel model files (body, turret, barrel) from the pack's solid models.
//!
//! A craft is modelled in cells with x forward, y left and z up, its
//! origin on the ground under its middle.

use glasnost_fmt::bytes::F32Bits;
use glasnost_fmt::hva::Hva;
use glasnost_fmt::image::{Palette, Rgb8};
use glasnost_fmt::vxl::{Limb, Voxel, Vxl, VxlWriter};

use crate::palette;
use crate::solid::{Model, Pattern, V, feeler_trig, smooth};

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
    let bounds = model.part_bounds();
    let (lo, hi) = Model::aggregate_bounds(&bounds)?;
    let cell = 1.0 / (UNITS * FINE);
    let trig = feeler_trig();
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
    let owner = model.owners_grid(&bounds, point(0, 0, 0), cell, n);
    let open_bounds = Model::open_bounds(bounds.into_iter().map(Model::ball_of));
    let full: Vec<bool> = (0..owner.len()).map(|i| owner.is_full(i)).collect();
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
    // Wear uses the inner ball of the same doubled steps as the open directions.
    let wear_samples: Vec<_> = near[3].iter().map(|&d| in_ball(d, 2)).collect();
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
                let (m, nn) = model.owned_part(owner.get(at(x, y, z)), p);
                // Average the surface's own normal with the open directions,
                // which keeps thin parts lit. The same samples determine
                // the filled fraction used for edge lighting and folds.
                let mut o = V(0.0, 0.0, 0.0);
                let (mut occupied, mut inner) = (0, 0);
                for (&(dx, dy, dz), &wear) in near[3].iter().zip(&wear_samples) {
                    if solid(x + 2 * dx, y + 2 * dy, z + 2 * dz) {
                        occupied += 1;
                        inner += i32::from(wear);
                    } else {
                        o = o + V(dx as f32, dy as f32, dz as f32);
                    }
                }
                let mut nn = (nn.unit().times(1.2) + o.unit().times(0.32)).unit();
                // The top row of a wall belongs to the deck as well: lit as
                // wall alone, small steps in a wing show as dark dots.
                if nn.2.abs() < 0.45 && !solid(x, y, z + 1) {
                    nn = (nn + V(0.0, 0.0, 1.1)).unit();
                }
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
                    *block = model.open_with(&open_bounds, &trig, p, nn);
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
                let worn = worn(inner, near[2].len()) * (0.35 + 0.65 * nn.2.max(0.0));
                facing[at(x, y, z)] = nn;
                let deep = occupied as f32 / near[3].len() as f32;
                skin.push((x, y, z, p, m, nn, 0, tone, open, worn, deep));
            }
        }
    }
    // On a curve the steps of the grid would each catch another light. The
    // skin takes the mean direction of what lies about it, so that a curve is
    // shaded as one. Keep facing unchanged until every voxel has sampled
    // its neighbours' original directions.
    for (x, y, z, _, _, nn, normal, ..) in &mut skin {
        let mut sum = V(0.0, 0.0, 0.0);
        for (dx, dy, dz) in near[3].iter().copied() {
            let (a, b, c) = (*x + dx, *y + dy, *z + dz);
            if solid(a, b, c) {
                let o = facing[at(a, b, c)];
                sum = sum + o.times((o.dot(*nn) - 0.45).max(0.0));
            }
        }
        if sum.len() > 1e-3 {
            *nn = sum.unit();
        }
        *normal = normals
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t[0] * nn.0 + t[1] * nn.1 + t[2] * nn.2))
            .fold((0, f32::MIN), |b, v| if v.1 > b.1 { v } else { b })
            .0;
    }
    // The table's directions are coarse. Where two of them fit a curve about
    // as well they would alternate as grain: the more common one wins.
    let mut ways = vec![u16::MAX; full.len()];
    let mut votes: Vec<(u32, u16)> = Vec::new();
    for pass in 0..2 {
        for v in &skin {
            let i = at(v.0, v.1, v.2);
            if pass == 0 {
                facing[i] = v.5;
            }
            ways[i] = v.6 as u16;
        }
        for (x, y, z, _, _, nn, normal, ..) in &mut skin {
            votes.clear();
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
            if let Some(&(_, w)) = votes.iter().max() {
                *normal = usize::from(w);
            }
        }
    }
    drop(votes);
    // Marks smaller than a pixel would only flicker: each voxel takes the
    // tone of its neighbours of the same stuff that lie the same way.
    let mut mark = vec![(f32::NAN, 0.0f32, [0.0f32; 3]); full.len()];
    for &(x, y, z, _, m, _, _, tone, _, worn, deep) in &skin {
        mark[at(x, y, z)] = (tone * relief(deep), worn, m.rgb);
    }
    let mut voxels = Vec::new();
    // Reuse completed dense grids (`ways` and `sky`) instead of allocating new ones.
    ways.fill(u16::MAX);
    let mut rims = ways;
    sky.fill(0.0);
    let mut folds = sky;
    for (x, y, z, p, m, nn, normal, _, open, _, deep) in skin {
        if deep > 0.635 {
            folds[at(x, y, z)] = deep;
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
            rims[at(x, y, z)] = u16::from(palette::house(1.0));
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
                .map(|q| model.owned_part(owner.get(at(q.0, q.1, q.2)), p).0)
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
                        rims[at(x, y, z)] = u16::from(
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
                        rims[at(x, y, z)] =
                            u16::from(palette::lit(m.rgb.map(|c| 0.5 * c + 0.30), 2.0, 0.75));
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
    drop(mark);
    drop(facing);
    drop(light);
    drop(owner);
    // A wide median filter erases the hubs, grille slats and light piping.
    // The second pass fits inside a single pixel either side of the sample.
    let mut scratch = vec![0u16; full.len()];
    let palette_light: [f32; 256] = std::array::from_fn(|i| palette::light(i as u8));
    calm(&mut voxels, n, 3, 11, &mut scratch, &palette_light);
    calm(&mut voxels, n, 2, 4, &mut scratch, &palette_light);
    // Where two parts meet, a dark line runs between them.
    let inside = |x: i32, y: i32, z: i32| {
        (0..n[0]).contains(&x) && (0..n[1]).contains(&y) && (0..n[2]).contains(&z)
    };
    for v in &mut voxels {
        let (x, y, z) = (i32::from(v.x), i32::from(v.y), i32::from(v.z));
        let k = folds[at(x, y, z)];
        if k > 0.0 {
            let run = near[4]
                .iter()
                .copied()
                .filter(|d| {
                    let (a, b, c) = (x + d.0, y + d.1, z + d.2);
                    inside(a, b, c) && folds[at(a, b, c)] > 0.0
                })
                .count();
            if run >= 14 {
                v.color = palette::darker(v.color, (2.0 + 26.0 * (k - 0.635)).min(6.0) as u8);
            }
        }
    }
    drop(folds);
    // Only edges long enough to be seen as lines shine.
    for v in &mut voxels {
        let (x, y, z) = (i32::from(v.x), i32::from(v.y), i32::from(v.z));
        if let Ok(c) = u8::try_from(rims[at(x, y, z)]) {
            let run = near[4]
                .iter()
                .copied()
                .filter(|d| {
                    let (a, b, c) = (x + d.0, y + d.1, z + d.2);
                    inside(a, b, c) && rims[at(a, b, c)] != u16::MAX
                })
                .count();
            if run >= 29 {
                v.color = c;
            }
        }
    }
    drop(rims);
    settle(&mut voxels, n, &mut scratch, &palette_light);
    drop(scratch);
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
        columns: Vec::new(),
        voxels,
    })
}

/// Populates a dense `n[0] * n[1] * n[2]` voxel colour scratch grid, marking
/// empty cells with `u16::MAX`.
fn fill_color_grid(voxels: &[Voxel], n: [i32; 3], all: &mut [u16]) {
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    debug_assert_eq!(all.len(), (n[0] * n[1] * n[2]) as usize);
    all.fill(u16::MAX);
    for v in voxels {
        all[at(i32::from(v.x), i32::from(v.y), i32::from(v.z))] = u16::from(v.color);
    }
}

/// A voxel is smaller than a pixel: what is to be seen must be wider than
/// one. Each takes the middle tone of those of its own hue about it, and one
/// whose hue is rare there the middle of all.
fn calm(voxels: &mut [Voxel], n: [i32; 3], r: i32, far: i32, all: &mut [u16], light: &[f32; 256]) {
    const NONE: u16 = u16::MAX;
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    fill_color_grid(voxels, n, all);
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
fn settle(voxels: &mut [Voxel], n: [i32; 3], all: &mut [u16], light: &[f32; 256]) {
    let at = |x: i32, y: i32, z: i32| ((z * n[1] + y) * n[0] + x) as usize;
    fill_color_grid(voxels, n, all);
    for v in voxels.iter_mut() {
        if v.color >= palette::LAMPS {
            continue;
        }
        let own = light[usize::from(v.color)];
        let mut kin = 0;
        let mut best: Option<(f32, u8)> = None;
        for d in 0..27i32 {
            if d == 13 {
                continue;
            }
            let x = i32::from(v.x) + d % 3 - 1;
            let y = i32::from(v.y) + d / 3 % 3 - 1;
            let z = i32::from(v.z) + d / 9 - 1;
            if !(0..n[0]).contains(&x) || !(0..n[1]).contains(&y) || !(0..n[2]).contains(&z) {
                continue;
            }
            let Ok(c) = u8::try_from(all[at(x, y, z)]) else {
                continue;
            };
            if c >= palette::LAMPS {
                continue;
            }
            let gap = (light[usize::from(c)] - own).abs();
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

/// Edges catch the light and creases lose it: a factor from how much of the
/// space around a voxel is filled, against one half on a flat face.
fn relief(k: f32) -> f32 {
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
fn worn(near: i32, all: usize) -> f32 {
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
        .filter(move |&d| in_ball(d, r))
}

fn in_ball((x, y, z): (i32, i32, i32), r: i32) -> bool {
    x * x + y * y + z * z <= r * r + 1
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
        number: l.number,
        header_raw: l.header_raw,
        scale: l.scale,
        transform: l.transform,
        min: l.min,
        max: l.max,
        size,
        normals_mode: l.normals_mode,
        columns: Vec::new(),
        voxels,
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
        number: first.number,
        header_raw: first.header_raw,
        scale: first.scale,
        transform: first.transform,
        min: [f(lo[0]), f(lo[1]), F32Bits::new(floor)],
        max: [
            f(lo[0] + i32::from(size[0])),
            f(lo[1] + i32::from(size[1])),
            F32Bits::new(floor + 1.0),
        ],
        size,
        normals_mode: first.normals_mode,
        columns,
        voxels: Vec::new(),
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
    (VxlWriter { model: &vxl }.write_packed(), hva.write())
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

    /// Packed span encoding decodes and renders bit-identically to single-voxel
    /// spans in bottom-up and top-down orientations, in both depth modes, and
    /// preserves hollow shadow footprints.
    // spec: S-0105 claims 21, 30
    #[test]
    fn packed_vxl_renders_identically_to_unpacked() {
        use crate::solid::{HOUSE, glow};
        use glasnost_fmt::vpl::Vpl;
        use glasnost_render::voxel::{self, VoxelModel, VoxelQuirks};

        let mut m = Model::new();
        m.slab(
            V(-0.4, -0.25, 0.0),
            V(0.8, 0.5, 0.35),
            mat(0.5, 0.5, 0.5).metal(0.9),
        );
        m.slab(V(-0.3, -0.18, 0.35), V(0.35, 0.36, 0.18), HOUSE);
        m.ball(
            V(0.18, 0.0, 0.35),
            V(0.2, 0.18, 0.16),
            mat(0.7, 0.4, 0.3).metal(0.9),
        );
        m.slab(
            V(0.35, -0.06, 0.15),
            V(0.08, 0.12, 0.08),
            glow(1.0, 0.8, 0.2),
        );
        let craft = Craft {
            body: vec![Section::fixed(m)],
            ..Craft::default()
        };
        let (_, packed_bytes, hva_bytes) = &craft.files()[0];
        let packed = Vxl::parse(packed_bytes).unwrap();
        let unpacked_bytes = VxlWriter { model: &packed }.write();
        assert!(packed_bytes.len() < unpacked_bytes.len());
        let unpacked = Vxl::parse(&unpacked_bytes).unwrap();
        assert_eq!(packed.limbs.len(), unpacked.limbs.len());
        for (p, u) in packed.limbs.iter().zip(&unpacked.limbs) {
            assert_eq!(p.voxels, u.voxels);
        }
        // Hollow shadow columns survive packed encoding intact (S-0105 claim 30).
        assert_eq!(
            packed.limbs[SHADOW_SECTION].columns,
            unpacked.limbs[SHADOW_SECTION].columns
        );
        assert!(
            packed.limbs[SHADOW_SECTION]
                .columns
                .iter()
                .flatten()
                .count()
                > 0
        );

        let hva = Hva::parse(hva_bytes).unwrap();
        let vpl = Vpl::parse(&palette::lighting_table()).unwrap();
        let quirks = VoxelQuirks::default();
        let m_packed = VoxelModel::new(&packed, Some(&hva), &quirks);
        let m_unpacked = VoxelModel::new(&unpacked, Some(&hva), &quirks);
        for facing in [0u32, 4, 8, 12, 16, 24] {
            let angle = (facing * 2048) as u16;
            let pose = voxel::vehicle_parts(angle, angle, 0, 16384, &quirks);
            // Upright pose projects +z toward the viewer (far & 4 == 0, bottom-up);
            // pitching 180° flips projected z so the farthest corner lies on the top
            // face (far & 4 != 0, top-down; S-0105 claim 21).
            let bottom_up = pose.body;
            let top_down = pose.body.rotate_y(std::f64::consts::PI, &quirks);
            assert!(
                bottom_up.0[2][2] > 0.0,
                "expected bottom-up transform (far & 4 == 0), got {}",
                bottom_up.0[2][2]
            );
            assert!(
                top_down.0[2][2] < 0.0,
                "expected top-down transform (far & 4 != 0), got {}",
                top_down.0[2][2]
            );

            for depth_buffered in [false, true] {
                let up_packed = voxel::draw_model(
                    &m_packed,
                    0,
                    &bottom_up,
                    Some(&vpl),
                    depth_buffered,
                    &quirks,
                )
                .unwrap();
                let up_unpacked = voxel::draw_model(
                    &m_unpacked,
                    0,
                    &bottom_up,
                    Some(&vpl),
                    depth_buffered,
                    &quirks,
                )
                .unwrap();
                assert_eq!(
                    up_packed, up_unpacked,
                    "bottom-up facing={facing} depth={depth_buffered}"
                );
                assert!(!up_packed.opaque().is_empty());

                let dn_packed =
                    voxel::draw_model(&m_packed, 0, &top_down, Some(&vpl), depth_buffered, &quirks)
                        .unwrap();
                let dn_unpacked = voxel::draw_model(
                    &m_unpacked,
                    0,
                    &top_down,
                    Some(&vpl),
                    depth_buffered,
                    &quirks,
                )
                .unwrap();
                assert_eq!(
                    dn_packed, dn_unpacked,
                    "top-down facing={facing} depth={depth_buffered}"
                );
                assert!(!dn_packed.opaque().is_empty());
                assert_ne!(
                    up_packed.pixels, dn_packed.pixels,
                    "top-down pose must differ from bottom-up (facing={facing} depth={depth_buffered})"
                );
            }

            // Shadow footprint parity (S-0105 claim 30).
            for aircraft_like in [false, true] {
                let sh_packed = voxel::draw_shadow(
                    &m_packed,
                    SHADOW_SECTION,
                    &pose.shadow,
                    0,
                    aircraft_like,
                    &quirks,
                )
                .unwrap();
                let sh_unpacked = voxel::draw_shadow(
                    &m_unpacked,
                    SHADOW_SECTION,
                    &pose.shadow,
                    0,
                    aircraft_like,
                    &quirks,
                )
                .unwrap();
                assert_eq!(
                    sh_packed, sh_unpacked,
                    "shadow facing={facing} aircraft={aircraft_like}"
                );
                assert!(!sh_packed.opaque().is_empty());
            }
        }
    }

    /// `VxlWriter::write_packed` preserves mode-0 rendering identically to
    /// `VxlWriter::write` in both bottom-up and top-down directions and both
    /// depth modes, whereas coalescing multi-voxel spans in mode 0 alters the
    /// rendered pixels under `quirks.voxel_mode0_misread`.
    // spec: S-0105 claims 21, 35
    #[test]
    fn packed_vxl_mode0_renders_identically_to_unpacked() {
        use glasnost_fmt::vpl::Vpl;
        use glasnost_fmt::vxl::column_bytes_packed;
        use glasnost_render::voxel::{self, VoxelModel, VoxelQuirks};

        let mut m = Model::new();
        m.slab(V(-0.35, -0.2, 0.0), V(0.7, 0.4, 0.3), mat(0.5, 0.5, 0.5));
        m.ball(V(0.15, 0.0, 0.3), V(0.18, 0.16, 0.14), mat(0.7, 0.4, 0.3));
        let craft = Craft {
            body: vec![Section::fixed(m)],
            ..Craft::default()
        };
        let (_, base_bytes, hva_bytes) = &craft.files()[0];
        let mut mode0 = Vxl::parse(base_bytes).unwrap();
        for limb in &mut mode0.limbs {
            limb.normals_mode = 0;
        }
        let unpacked_bytes = VxlWriter { model: &mode0 }.write();
        let packed_bytes = VxlWriter { model: &mode0 }.write_packed();
        assert_eq!(packed_bytes, unpacked_bytes);

        let unpacked = Vxl::parse(&unpacked_bytes).unwrap();
        let packed = Vxl::parse(&packed_bytes).unwrap();
        // Build a counterexample with multi-voxel spans forced into mode 0 so
        // the test proves coalescing would visibly diverge in both directions.
        let mut forced_packed = unpacked.clone();
        for limb in &mut forced_packed.limbs {
            if !limb.voxels.is_empty() {
                limb.columns = column_bytes_packed(&limb.voxels, limb.size);
            }
        }

        let hva = Hva::parse(hva_bytes).unwrap();
        let vpl = Vpl::parse(&palette::lighting_table()).unwrap();
        let quirks_misread = VoxelQuirks::default();
        let quirks_fixed = VoxelQuirks {
            voxel_mode0_misread: false,
            ..VoxelQuirks::default()
        };
        let m_unpacked = VoxelModel::new(&unpacked, Some(&hva), &quirks_misread);
        let m_packed = VoxelModel::new(&packed, Some(&hva), &quirks_misread);
        let m_forced = VoxelModel::new(&forced_packed, Some(&hva), &quirks_misread);

        for facing in [0u32, 8, 16] {
            let angle = (facing * 2048) as u16;
            let pose = voxel::vehicle_parts(angle, angle, 0, 16384, &quirks_misread);
            let bottom_up = pose.body;
            let top_down = pose.body.rotate_y(std::f64::consts::PI, &quirks_misread);
            assert!(bottom_up.0[2][2] > 0.0);
            assert!(top_down.0[2][2] < 0.0);

            for depth_buffered in [false, true] {
                for quirks in [quirks_misread, quirks_fixed] {
                    let up_p = voxel::draw_model(
                        &m_packed,
                        0,
                        &bottom_up,
                        Some(&vpl),
                        depth_buffered,
                        &quirks,
                    )
                    .unwrap();
                    let up_u = voxel::draw_model(
                        &m_unpacked,
                        0,
                        &bottom_up,
                        Some(&vpl),
                        depth_buffered,
                        &quirks,
                    )
                    .unwrap();
                    assert_eq!(up_p, up_u);
                    assert!(!up_p.opaque().is_empty());

                    let dn_p = voxel::draw_model(
                        &m_packed,
                        0,
                        &top_down,
                        Some(&vpl),
                        depth_buffered,
                        &quirks,
                    )
                    .unwrap();
                    let dn_u = voxel::draw_model(
                        &m_unpacked,
                        0,
                        &top_down,
                        Some(&vpl),
                        depth_buffered,
                        &quirks,
                    )
                    .unwrap();
                    assert_eq!(dn_p, dn_u);
                    assert!(!dn_p.opaque().is_empty());
                    assert_ne!(up_p.pixels, dn_p.pixels);

                    if quirks.voxel_mode0_misread {
                        let up_bad = voxel::draw_model(
                            &m_forced,
                            0,
                            &bottom_up,
                            Some(&vpl),
                            depth_buffered,
                            &quirks,
                        )
                        .unwrap();
                        let dn_bad = voxel::draw_model(
                            &m_forced,
                            0,
                            &top_down,
                            Some(&vpl),
                            depth_buffered,
                            &quirks,
                        )
                        .unwrap();
                        assert_ne!(
                            up_bad.pixels, up_u.pixels,
                            "mode-0 coalescing should diverge bottom-up (facing={facing} depth={depth_buffered})"
                        );
                        assert_ne!(
                            dn_bad.pixels, dn_u.pixels,
                            "mode-0 coalescing should diverge top-down (facing={facing} depth={depth_buffered})"
                        );
                    }
                }
            }
        }
    }

    fn fnv1a_64_voxels(voxels: &[Voxel]) -> u64 {
        const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut h = OFFSET_BASIS;
        for v in voxels {
            for b in [v.x, v.y, v.z, v.color, v.normal] {
                h ^= u64::from(b);
                h = h.wrapping_mul(PRIME);
            }
        }
        h
    }

    fn fnv1a_64_columns(columns: &[Option<Vec<u8>>]) -> u64 {
        const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut h = OFFSET_BASIS;
        for col in columns {
            h ^= u64::from(col.is_some());
            h = h.wrapping_mul(PRIME);
            if let Some(bytes) = col {
                for &b in bytes {
                    h ^= u64::from(b);
                    h = h.wrapping_mul(PRIME);
                }
            }
        }
        h
    }

    /// Independent voxelizer parity test verified against the unmodified
    /// `738bf3feb` voxelizer on a synthetic multi-material craft exercising
    /// boundary cells (including a 250-cell clamped limb), overlapping
    /// materials, metallic and house rims, house paint, glowing lamps and lamp
    /// spill, curved normal smoothing and voting (`ball` + `rod`), intersecting
    /// slab folds/creases, `calm`, `settle`, `thicken`, and `Footprint::Body`.
    // spec: S-0105 claims 18, 30; S-0504 F5
    #[test]
    fn voxelizer_multi_material_parity_matches_base() {
        use crate::solid::{HOUSE, glow};

        let mut body = Model::new();
        // Base metallic hull slab with panel seams (broad deck + long sharp rims).
        body.slab(
            V(-0.38, -0.24, 0.0),
            V(0.76, 0.48, 0.22),
            mat(0.48, 0.50, 0.54).metal(0.9).with(Pattern::Panels(0.16)),
        );
        // Intersecting upper metallic superstructure creating concave folds and rims.
        body.slab(
            V(-0.24, -0.15, 0.14),
            V(0.36, 0.30, 0.20),
            mat(0.54, 0.56, 0.60).metal(0.9).with(Pattern::Hull(0.18)),
        );
        // Overlapping house-painted armor deck with house rims.
        body.slab(
            V(-0.26, -0.18, 0.22),
            V(0.24, 0.36, 0.14),
            HOUSE.with(Pattern::Panels(0.14)),
        );
        // High-contrast hazard strip exercising `calm` and `settle`.
        body.slab(
            V(0.12, -0.16, 0.20),
            V(0.10, 0.32, 0.04),
            mat(0.76, 0.58, 0.16).with(Pattern::Hazard(0.08)),
        );
        // Curved metallic dome (`ball`) driving normal smoothing/voting and round rims.
        body.ball(
            V(0.18, 0.0, 0.28),
            V(0.16, 0.15, 0.14),
            mat(0.68, 0.42, 0.32).metal(0.9),
        );
        // Oblique metallic cylinder (`rod`) intersecting hull and dome.
        body.rod(
            V(-0.18, 0.08, 0.34),
            V(0.34, -0.06, 0.22),
            0.055,
            mat(0.52, 0.58, 0.64).metal(0.9),
        );
        // Glowing lamp flush on the front face (lamp palette + spill at r=3,6).
        body.slab(
            V(0.33, -0.05, 0.08),
            V(0.07, 0.10, 0.07),
            glow(1.0, 0.82, 0.20),
        );

        // Thin rod spanning > 250 voxels along x so the grid clamps at 250 and
        // solid voxels sit directly on the `x == n[0] - 1` boundary.
        let mut barrel = Model::new();
        barrel.rod(
            V(-1.55, 0.0, 0.22),
            V(1.55, 0.0, 0.22),
            0.045,
            mat(0.56, 0.58, 0.62).metal(0.9),
        );

        let craft = Craft {
            body: vec![Section::fixed(body)],
            turret: None,
            barrel: Some(barrel),
            turret_offset: 16,
            footprint: Footprint::Body,
        };
        let files = craft.files();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].0, "");
        assert_eq!(files[1].0, "BARL");

        // Decoded body VXL (expected values captured directly from base `738bf3feb`).
        let body_vxl = Vxl::parse(&files[0].1).unwrap();
        let [size_limb, shade_limb, hull_limb] = &body_vxl.limbs[..] else {
            panic!("expected 3 body limbs, got {}", body_vxl.limbs.len());
        };
        assert_eq!(size_limb.name, b"size");
        assert_eq!(size_limb.size, [35, 22, 19]);
        assert_eq!(size_limb.voxels.len(), 1);
        assert_eq!(fnv1a_64_voxels(&size_limb.voxels), 0x95ee_e984_e58c_430a);
        assert_eq!(
            size_limb.voxels[0],
            Voxel {
                x: 1,
                y: 11,
                z: 4,
                color: 224,
                normal: 7,
            }
        );

        assert_eq!(shade_limb.name, b"shade");
        assert_eq!(shade_limb.size, [39, 26, 1]);
        assert!(shade_limb.voxels.is_empty());
        assert_eq!(shade_limb.columns.iter().flatten().count(), 972);
        assert_eq!(
            shade_limb.columns.iter().filter(|c| c.is_none()).count(),
            42
        );
        assert_eq!(fnv1a_64_columns(&shade_limb.columns), 0x2b29_86df_d3d3_9bd5);

        assert_eq!(hull_limb.name, b"part0");
        assert_eq!(hull_limb.size, [69, 44, 38]);
        assert_eq!(hull_limb.voxels.len(), 43_405);
        assert_eq!(hull_limb.columns.iter().flatten().count(), 2_576);
        assert_eq!(fnv1a_64_voxels(&hull_limb.voxels), 0xbac7_173f_bca4_bed4);
        assert!(
            hull_limb
                .voxels
                .iter()
                .any(|v| (palette::HOUSE..palette::HOUSE + 16).contains(&v.color)),
            "expected house-painted voxels"
        );
        assert!(
            hull_limb.voxels.iter().any(|v| v.color >= palette::LAMPS),
            "expected tint-exempt lamp voxels"
        );

        let voxel_at = |limb: &Limb, x: u8, y: u8, z: u8| {
            limb.voxels
                .iter()
                .copied()
                .find(|v| (v.x, v.y, v.z) == (x, y, z))
                .unwrap_or_else(|| panic!("missing voxel at ({x}, {y}, {z})"))
        };
        // Feature-specific body voxel samples verified against base `738bf3feb`:
        // normal-voted, fold-darkened, rim-brightened, house-painted, lamp,
        // lamp-spill, calm-filtered, settle-adjusted, and thicken-added interior.
        for (label, expected) in [
            (
                "normal-vote",
                Voxel {
                    x: 2,
                    y: 2,
                    z: 8,
                    color: 224,
                    normal: 7,
                },
            ),
            (
                "fold-crease",
                Voxel {
                    x: 16,
                    y: 5,
                    z: 19,
                    color: 231,
                    normal: 221,
                },
            ),
            (
                "metallic-rim",
                Voxel {
                    x: 4,
                    y: 3,
                    z: 19,
                    color: 238,
                    normal: 220,
                },
            ),
            (
                "house-paint",
                Voxel {
                    x: 12,
                    y: 7,
                    z: 20,
                    color: 26,
                    normal: 7,
                },
            ),
            (
                "lamp-surface",
                Voxel {
                    x: 66,
                    y: 18,
                    z: 8,
                    color: 184,
                    normal: 52,
                },
            ),
            (
                "lamp-spill",
                Voxel {
                    x: 65,
                    y: 12,
                    z: 8,
                    color: 224,
                    normal: 106,
                },
            ),
            (
                "calm-filtered",
                Voxel {
                    x: 2,
                    y: 2,
                    z: 1,
                    color: 224,
                    normal: 16,
                },
            ),
            (
                "settle-adjusted",
                Voxel {
                    x: 47,
                    y: 8,
                    z: 20,
                    color: 195,
                    normal: 221,
                },
            ),
            (
                "thicken-interior",
                Voxel {
                    x: 3,
                    y: 3,
                    z: 2,
                    color: 224,
                    normal: 16,
                },
            ),
            (
                "mid-house-curved",
                Voxel {
                    x: 29,
                    y: 11,
                    z: 25,
                    color: 26,
                    normal: 105,
                },
            ),
            (
                "last-voxel",
                Voxel {
                    x: 65,
                    y: 41,
                    z: 19,
                    color: 235,
                    normal: 232,
                },
            ),
        ] {
            assert_eq!(
                voxel_at(hull_limb, expected.x, expected.y, expected.z),
                expected,
                "body sample mismatch for {label}"
            );
        }

        // Decoded clamped-boundary barrel VXL (expected values from base `738bf3feb`).
        let barrel_vxl = Vxl::parse(&files[1].1).unwrap();
        let [barrel_limb] = &barrel_vxl.limbs[..] else {
            panic!("expected 1 barrel limb, got {}", barrel_vxl.limbs.len());
        };
        assert_eq!(barrel_limb.name, b"part0");
        assert_eq!(barrel_limb.size, [250, 10, 11]);
        assert_eq!(barrel_limb.voxels.len(), 11_454);
        assert_eq!(barrel_limb.columns.iter().flatten().count(), 1_992);
        assert_eq!(fnv1a_64_voxels(&barrel_limb.voxels), 0x6804_39e4_6e3c_b18d);
        for (label, expected) in [
            (
                "clamped-boundary",
                Voxel {
                    x: 249,
                    y: 1,
                    z: 4,
                    color: 228,
                    normal: 26,
                },
            ),
            (
                "barrel-vote",
                Voxel {
                    x: 2,
                    y: 1,
                    z: 4,
                    color: 229,
                    normal: 29,
                },
            ),
            (
                "barrel-rim",
                Voxel {
                    x: 3,
                    y: 3,
                    z: 8,
                    color: 239,
                    normal: 206,
                },
            ),
            (
                "barrel-thicken",
                Voxel {
                    x: 2,
                    y: 2,
                    z: 4,
                    color: 229,
                    normal: 29,
                },
            ),
            (
                "barrel-last-boundary",
                Voxel {
                    x: 249,
                    y: 8,
                    z: 6,
                    color: 238,
                    normal: 216,
                },
            ),
        ] {
            assert_eq!(
                voxel_at(barrel_limb, expected.x, expected.y, expected.z),
                expected,
                "barrel sample mismatch for {label}"
            );
        }
    }

    #[test]
    fn voxelizer_handles_part_indices_at_and_above_u16_max() {
        use crate::solid::{HOUSE, glow};

        let lo = V(0.0, 0.0, 0.0);
        let size = V(0.01, 0.01, 0.01);
        let base_mat = mat(0.2, 0.25, 0.8);
        let lamp_mat = glow(1.0, 0.82, 0.20);

        let voxelize_one = |m: Model| {
            let (vxl_bytes, _) = files(&[Section::fixed(m)], false);
            let parsed = Vxl::parse(&vxl_bytes).unwrap();
            assert_eq!(parsed.limbs.len(), 1);
            parsed.limbs.into_iter().next().unwrap().voxels
        };

        let mut single_base = Model::new();
        single_base.slab(lo, size, base_mat);
        let base_voxels = voxelize_one(single_base);
        assert_eq!(base_voxels.len(), 1);

        let mut single_house = Model::new();
        single_house.slab(lo, size, HOUSE);
        let house_voxels = voxelize_one(single_house);
        assert_eq!(house_voxels.len(), 1);
        assert!(
            (palette::HOUSE..palette::HOUSE + 16).contains(&house_voxels[0].color),
            "expected house color for reference slab, got {}",
            house_voxels[0].color
        );
        assert_ne!(base_voxels[0].color, house_voxels[0].color);

        let mut single_lamp = Model::new();
        single_lamp.slab(lo, size, lamp_mat);
        let lamp_voxels = voxelize_one(single_lamp);
        assert_eq!(lamp_voxels.len(), 1);
        assert!(lamp_voxels[0].color >= palette::LAMPS);

        // 65,536 overlapping 0.01³ slabs: part index 65_535 (1-based owner
        // 65_536) overflowed `u16` in debug and wrapped to `0` (empty) in release.
        let mut model = Model::new();
        for _ in 0..usize::from(u16::MAX) {
            model.slab(lo, size, base_mat);
        }
        model.slab(lo, size, HOUSE);
        let voxels_65536 = voxelize_one(model.clone());
        assert_eq!(
            voxels_65536, house_voxels,
            "65,536th part must own the voxel and preserve HOUSE material"
        );

        // 65,537 overlapping 0.01³ slabs: part index 65_536 (1-based owner
        // 65_537) would wrap to `1` in `u16` and read part 0's `base_mat`.
        model.slab(lo, size, lamp_mat);
        let voxels_65537 = voxelize_one(model);
        assert_eq!(
            voxels_65537, lamp_voxels,
            "65,537th part must own the voxel and preserve lamp material"
        );
    }
}
