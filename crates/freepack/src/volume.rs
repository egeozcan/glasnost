//! Smoke and fire as a body of gas: a grid of densities that shades itself,
//! glows where it is hot, and is seen from the front to the back.

use std::sync::OnceLock;

use crate::palette::{self, Rgb};
use crate::solid::{V, noise};

/// A ball of gas: its middle in pixels, x to the right, y down and z toward
/// the viewer; its radius; and how hot it is, from 0, black smoke, to 1.
#[derive(Clone, Copy)]
pub struct Puff {
    /// Its middle.
    pub at: V,
    /// Its radius.
    pub r: f32,
    /// Its heat.
    pub heat: f32,
}

/// What one sees at a point.
#[derive(Clone, Copy, Default)]
pub struct Sight {
    /// How much of the ground is hidden.
    pub cover: f32,
    /// How bright the smoke is, 0 to 1.
    pub light: f32,
    /// How much of what one sees is fire.
    pub fire: f32,
    /// How hot that fire is, 0 to 1.
    pub heat: f32,
    /// How open to the sky that spot is, 0 to 1, whatever it is made of.
    pub form: f32,
}

const N: usize = 64;

/// A cube of lumpy noise that repeats: round heads with sharp creases
/// between them, and beside it plain wisps.
fn lumps() -> &'static [[f32; 2]] {
    static CUBE: OnceLock<Vec<[f32; 2]>> = OnceLock::new();
    CUBE.get_or_init(|| {
        let layer = |p: [f32; 3], n: i32, k: i32| {
            let c = p.map(|v| v * n as f32 / N as f32);
            let i = c.map(|v| v.floor() as i32);
            let f = [0, 1, 2].map(|a| {
                let t = c[a] - i[a] as f32;
                t * t * (3.0 - 2.0 * t)
            });
            let mut sum = 0.0;
            for q in 0..8 {
                let d = [q & 1, q >> 1 & 1, q >> 2];
                let at = |a: usize| (i[a] + d[a]).rem_euclid(n);
                let w: f32 = (0..3)
                    .map(|a| if d[a] == 1 { f[a] } else { 1.0 - f[a] })
                    .product();
                sum += w * noise(at(0) + 97 * at(2), at(1), k);
            }
            sum
        };
        let mut cube = Vec::with_capacity(N * N * N);
        for z in 0..N {
            for y in 0..N {
                for x in 0..N {
                    let p = [x as f32, y as f32, z as f32];
                    let (mut round, mut plain) = (0.0, 0.0);
                    for (n, a, k) in [(4, 0.52, 1), (8, 0.27, 2), (16, 0.14, 3), (32, 0.07, 4)] {
                        let v = layer(p, n, 700 + k);
                        round += a * (1.0 - (2.0 * v - 1.0).abs() * 1.6).max(0.0);
                        plain += a * layer(p, n, 720 + k);
                    }
                    // The heads are where the noise is far from its middle.
                    cube.push([1.0 - round, plain]);
                }
            }
        }
        cube
    })
}

/// The noise at a point, whose lumps are 16 units wide.
fn lump(p: V) -> [f32; 2] {
    let cube = lumps();
    // Turned and bent, so that no row of lumps lies along the picture.
    let q = V(
        0.36 * p.0 + 0.80 * p.1 - 0.48 * p.2,
        -0.80 * p.0 + 0.52 * p.1 + 0.30 * p.2,
        0.48 * p.0 + 0.30 * p.1 + 0.82 * p.2,
    );
    let c = [
        q.0 + 1.3 * (0.31 * q.1 + 1.0).sin(),
        q.1 + 1.3 * (0.27 * q.2 + 2.0).sin(),
        q.2 + 1.3 * (0.29 * q.0 + 3.0).sin(),
    ];
    let i = c.map(|v| v.floor());
    let f = [0, 1, 2].map(|a| c[a] - i[a]);
    let mut out = [0.0; 2];
    for q in 0..8usize {
        let d = [q & 1, q >> 1 & 1, q >> 2];
        let at = |a: usize| (i[a] as i32 + d[a] as i32).rem_euclid(N as i32) as usize;
        let w: f32 = (0..3)
            .map(|a| if d[a] == 1 { f[a] } else { 1.0 - f[a] })
            .product();
        let v = cube[(at(2) * N + at(1)) * N + at(0)];
        out[0] += w * v[0];
        out[1] += w * v[1];
    }
    out
}

/// The densities in a box.
struct Grid {
    n: [usize; 3],
    cell: f32,
    from: V,
    dens: Vec<f32>,
}

impl Grid {
    /// The density at a point, blended between cells.
    fn at(&self, p: V) -> f32 {
        let q = (p - self.from).times(1.0 / self.cell);
        let c = [q.0 - 0.5, q.1 - 0.5, q.2 - 0.5];
        let mut sum = 0.0;
        let i = c.map(|v| v.floor());
        for k in 0..8usize {
            let d = [k & 1, k >> 1 & 1, k >> 2];
            let (mut w, mut at) = (1.0, [0usize; 3]);
            for a in 0..3 {
                let v = i[a] as i32 + d[a] as i32;
                if v < 0 || v >= self.n[a] as i32 {
                    w = 0.0;
                    break;
                }
                let f = c[a] - i[a];
                w *= if d[a] == 1 { f } else { 1.0 - f };
                at[a] = v as usize;
            }
            if w > 0.0 {
                sum += w * self.dens[(at[2] * self.n[1] + at[1]) * self.n[0] + at[0]];
            }
        }
        sum
    }
}

/// Looks at `puffs` through a frame of the given size with its middle at the
/// origin. `thin` from 0 to 1 tears the gas apart; `seed` picks its lumps.
pub fn look((w, h): (i32, i32), puffs: &[Puff], thin: f32, seed: i32) -> Vec<Sight> {
    let mut out = vec![Sight::default(); (w * h) as usize];
    let puffs: Vec<Puff> = puffs.iter().copied().filter(|p| p.r > 0.4).collect();
    if puffs.is_empty() {
        return out;
    }
    // Small jets do not make the lumps of a great cloud small.
    let total: f32 = puffs.iter().map(|p| p.r).sum();
    let mean = puffs.iter().map(|p| p.r * p.r).sum::<f32>() / total;
    let cell = (mean / 9.0).clamp(0.7, 1.7);
    const REACH: f32 = 1.30;
    let edge = |f: fn(f32, f32) -> f32, k: f32, g: &dyn Fn(&Puff) -> f32| {
        puffs
            .iter()
            .map(|p| g(p) + k * REACH * p.r)
            .fold(-k * f32::MAX, f)
    };
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let lo = V(
        edge(f32::min, -1.0, &|p| p.at.0).max(-hw - 2.0),
        edge(f32::min, -1.0, &|p| p.at.1).max(-hh - 2.0),
        edge(f32::min, -1.0, &|p| p.at.2),
    );
    let hi = V(
        edge(f32::max, 1.0, &|p| p.at.0).min(hw + 2.0),
        edge(f32::max, 1.0, &|p| p.at.1).min(hh + 2.0),
        edge(f32::max, 1.0, &|p| p.at.2),
    );
    let n = [hi.0 - lo.0, hi.1 - lo.1, hi.2 - lo.2].map(|d| (d.max(0.0) / cell) as usize + 1);
    let all = n[0] * n[1] * n[2];
    // The puffs melt into one shape, and share their heat.
    let (mut gap, mut warm, mut sum) = (vec![1.0f32; all], vec![0.0f32; all], vec![0.0f32; all]);
    for p in &puffs {
        let r = REACH * p.r;
        let c = [p.at.0 - lo.0, p.at.1 - lo.1, p.at.2 - lo.2];
        let span = |a: usize| {
            let from = ((c[a] - r) / cell).floor().max(0.0) as usize;
            let to = ((c[a] + r) / cell).ceil().clamp(0.0, n[a] as f32) as usize;
            from..to
        };
        for k in span(2) {
            for j in span(1) {
                for i in span(0) {
                    let d = [i, j, k].map(|v| (v as f32 + 0.5) * cell);
                    let q = (0..3).map(|a| (d[a] - c[a]).powi(2)).sum::<f32>() / (r * r);
                    if q < 1.0 {
                        let f = (1.0 - q) * (1.0 - q);
                        let at = (k * n[1] + j) * n[0] + i;
                        gap[at] *= 1.0 - f;
                        warm[at] += f * f * p.heat;
                        sum[at] += f * f;
                    }
                }
            }
        }
    }
    let mut grain = vec![1.0f32; all];
    // Lumps swell out of it and creases cut into it.
    let wide = 16.0 / (1.25 * mean).max(3.0);
    let (go, own) = (thin.clamp(0.0, 1.2), seed as f32 * 7.31);
    let mut grid = Grid {
        n,
        cell,
        from: lo,
        dens: vec![0.0; all],
    };
    for k in 0..n[2] {
        for j in 0..n[1] {
            for i in 0..n[0] {
                let at = (k * n[1] + j) * n[0] + i;
                if sum[at] <= 0.0 {
                    continue;
                }
                let p = lo + V(i as f32 + 0.5, j as f32 + 0.5, k as f32 + 0.5).times(cell);
                let [round, wisp] = lump(p.times(wide) + V(own, 0.6 * own, 0.3 * own));
                let heat = warm[at] / sum[at];
                let shape = 1.0 - gap[at];
                // Going, it is torn along finer wisps than its lumps; and
                // always its skin is in turmoil down to the size of a pixel.
                let fine = lump(p.times(1.7 * wide) + V(own, 0.0, own))[1] - 0.5;
                let [knot, curl] = lump(p.times(3.1 * wide) + V(0.0, own, own));
                let rough = 0.42 * (knot - 0.60) + 0.75 * (curl - 0.5);
                let rim = 0.30 + 0.40 * go;
                let v = shape - rim
                    + (0.95 - 0.4 * go.min(1.0)) * (round - 0.60)
                    + 0.55 * (wisp - 0.5)
                    + 0.55 * fine
                    + rough
                    + go * (1.6 * (wisp - 0.5) + 1.7 * fine);
                grid.dens[at] = (v / 0.30).clamp(0.0, 1.0) * (1.0 - 0.80 * go).max(0.06);
                // Fire licks out along the wisps.
                warm[at] = heat + 1.10 * (wisp - 0.5) + 0.80 * (shape - 0.86)
                    - 0.75 * (round - 0.6)
                    + 1.5 * fine
                    + 0.8 * rough;
                grain[at] = (1.0 + 1.5 * rough + 1.1 * fine).clamp(0.45, 1.5);
            }
        }
    }
    // How much sun comes through to each cell, and light from the fire.
    let sun = V(0.52, -0.66, 0.54).unit();
    let thick = 5.4 / mean.max(3.0);
    let stride = (0.26 * mean).max(cell);
    let lit: Vec<[f32; 2]> = (0..all)
        .map(|at| {
            if grid.dens[at] <= 0.0 {
                return [0.0; 2];
            }
            let (i, j, k) = (at % n[0], at / n[0] % n[1], at / n[0] / n[1]);
            let p = lo + V(i as f32 + 0.5, j as f32 + 0.5, k as f32 + 0.5).times(cell);
            let deep: f32 = (1..9)
                .map(|s| grid.at(p + sun.times(stride * (s as f32 - 0.4))))
                .sum();
            let sky: f32 = (1..4)
                .map(|s| grid.at(p + V(0.0, -1.0, 0.45).times(1.5 * stride * s as f32)))
                .sum();
            // What has just burnt is black with soot; it pales as it cools.
            let soot = 1.0 - 0.62 * ((warm[at] + 0.45) / 0.70).clamp(0.0, 1.0);
            let open = 0.68 * (-0.80 * thick * stride * deep).exp()
                + 0.32 * (-0.80 * thick * stride * sky).exp();
            [open * soot * grain[at], open]
        })
        .collect();
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5 - hw, y as f32 + 0.5 - hh);
            let (i, j) = (((px - lo.0) / cell).floor(), ((py - lo.1) / cell).floor());
            if i < 0.0 || j < 0.0 || i >= n[0] as f32 || j >= n[1] as f32 {
                continue;
            }
            // Between the columns of cells the view is blended.
            let mut s = Sight::default();
            let (fx, fy) = ((px - lo.0) / cell - 0.5, (py - lo.1) / cell - 0.5);
            for q in 0..4 {
                let (dx, dy) = ((q & 1) as f32, (q >> 1) as f32);
                let (ci, cj) = (fx.floor() + dx, fy.floor() + dy);
                let wx = if dx > 0.0 {
                    fx - fx.floor()
                } else {
                    1.0 - fx + fx.floor()
                };
                let wy = if dy > 0.0 {
                    fy - fy.floor()
                } else {
                    1.0 - fy + fy.floor()
                };
                let ci = ci.clamp(0.0, n[0] as f32 - 1.0) as usize;
                let cj = cj.clamp(0.0, n[1] as f32 - 1.0) as usize;
                let (mut left, mut light, mut fire, mut heat) = (1.0f32, 0.0, 0.0, 0.0);
                let mut form = 0.0;
                for k in (0..n[2]).rev() {
                    let at = (k * n[1] + cj) * n[0] + ci;
                    let d = grid.dens[at];
                    if d <= 0.0 {
                        continue;
                    }
                    let hide = left * (1.0 - (-thick * cell * d * 1.25).exp());
                    let burn = ((warm[at] - 0.30) / 0.22).clamp(0.0, 1.0);
                    light += hide * (1.0 - burn) * lit[at][0];
                    form += hide * lit[at][1];
                    fire += hide * burn;
                    heat += hide * burn * ((warm[at] - 0.30) / 1.05).clamp(0.0, 1.0);
                    left -= hide;
                    if left < 0.02 {
                        break;
                    }
                }
                let w = wx * wy;
                s.cover += w * (1.0 - left);
                s.light += w * light;
                s.fire += w * fire;
                s.heat += w * heat;
                s.form += w * form;
            }
            out[(y * w + x) as usize] = Sight {
                cover: s.cover,
                light: s.light / (s.cover - s.fire).max(0.02),
                fire: s.fire / s.cover.max(0.02),
                heat: s.heat / s.fire.max(0.02),
                form: s.form / s.cover.max(0.02),
            };
        }
    }
    out
}

/// The nearest of some palette entries to a colour.
pub fn pick(from: &[u8], c: Rgb) -> u8 {
    let m = palette::master();
    let far = |i: u8| {
        let d = m[usize::from(i)];
        (0..3)
            .map(|k| [0.30, 0.50, 0.20][k] * (d[k] - c[k]).powi(2))
            .sum::<f32>()
    };
    from.iter()
        .copied()
        .min_by(|a, b| far(*a).total_cmp(&far(*b)))
        .unwrap_or(0)
}
