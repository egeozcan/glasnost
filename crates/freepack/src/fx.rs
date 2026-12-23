//! Explosions, flashes, smoke, deaths, special effects and projectiles.
//!
//! An effect is painted from a function that gives each point of a frame a
//! ramp and a brightness, or nothing.

use std::f32::consts::{PI, TAU};

use crate::infantry;
use crate::palette::{LAMPS, Ramp};
use crate::rules::{ANIMATIONS, SHOTS};
use crate::solid::{HOUSE, Lens, Mat, Model, Pattern, Picture, V, glow, mat, noise, smooth};
use crate::sprite;

/// A painted point: ramp and brightness from 0 to 1, or a lamp.
#[derive(Clone, Copy)]
enum Dot {
    Tone(Ramp, f32),
    Lamp(u8),
}

fn index(d: Dot, x: i32, y: i32) -> u8 {
    match d {
        // A little ordered dither smooths the steps.
        Dot::Tone(r, v) => {
            let o = [0.0, 0.5, 0.75, 0.25][((x & 1) + 2 * (y & 1)) as usize];
            r.at((v.clamp(0.0, 1.0) * 15.0 + o) as i32)
        }
        Dot::Lamp(k) => LAMPS + k,
    }
}

/// Paints a frame; the function gets pixels from the canvas centre.
fn paint(w: i32, h: i32, f: impl Fn(f32, f32) -> Option<Dot>) -> Picture {
    let mut p = Picture::new(w, h);
    for y in 0..h {
        for x in 0..w {
            if let Some(d) = f(
                x as f32 + 0.5 - w as f32 / 2.0,
                y as f32 + 0.5 - h as f32 / 2.0,
            ) {
                p.set(x, y, index(d, x, y));
            }
        }
    }
    p
}

/// Two layers of moving noise.
fn wisps(x: f32, y: f32, wave: f32, k: i32) -> f32 {
    0.62 * smooth(x / wave + 90.0, y / wave + 90.0, k)
        + 0.38 * smooth(x / wave * 2.3 + 40.0, y / wave * 2.3 + 40.0, k + 1)
}

/// The colours a blast runs through: its hot ramp and its smoke.
#[derive(Clone, Copy)]
struct Heat(Ramp, Ramp, u8);
const FLAME: Heat = Heat(Ramp::Fire, Ramp::Grey, 1);

/// A blast of a radius in pixels.
fn blast(r: f32, frames: usize, seed: i32, heat: Heat) -> Vec<Picture> {
    let size = (r * 2.9) as i32 / 2 * 2 + 8;
    // Lobes thrown out of the middle.
    let n = 5 + (r / 9.0) as i32;
    let lobes: Vec<(f32, f32, f32, f32)> = (0..n)
        .map(|i| {
            let a = (i as f32 + noise(i, seed, 1)) / n as f32 * TAU;
            let d = 0.25 + 0.55 * noise(i, seed, 2);
            (
                a.cos() * d,
                a.sin() * d * 0.72 - 0.18,
                0.34 + 0.24 * noise(i, seed, 3),
                0.12 * noise(i, seed, 4),
            )
        })
        .chain([(0.0, -0.1, 0.62, 0.0)])
        .collect();
    (0..frames)
        .map(|f| {
            let t = f as f32 / (frames - 1).max(1) as f32;
            let grow = 1.0 - (1.0 - t).powf(3.2);
            let rise = -0.42 * t * t;
            paint(size, size, |x, y| {
                let (x, y) = (x / r, y / r);
                let mut best = 0.0f32;
                let mut lit = 0.0f32;
                for (cx, cy, q, late) in &lobes {
                    let g = ((t - late) / (1.0 - late)).clamp(0.0, 1.0);
                    let open = 1.0 - (1.0 - g).powf(3.0);
                    let (px, py) = (cx * grow * 1.15, cy * grow * 1.15 + rise);
                    let rad = q * (0.35 + 0.75 * open);
                    let d = 1.0 - ((x - px).powi(2) + (y - py).powi(2)) / (rad * rad);
                    if d > best {
                        best = d;
                        // Lit from the upper right.
                        lit = 0.5 + 0.5 * ((x - px) * 0.55 - (y - py) * 0.8) / rad;
                    }
                }
                let n = wisps(x * r, y * r - 14.0 * t, 5.0 + r * 0.10, seed);
                let fine = wisps(x * r + 90.0, y * r - 20.0 * t, 2.6 + r * 0.03, seed + 5);
                // The cloud tears open as it thins.
                let tear = (t - 0.40).max(0.0);
                let body = best.sqrt() * 1.25
                    - 0.60 * (1.0 - n)
                    - 0.30 * (1.0 - fine)
                    - tear * (1.0 + 1.1 * (1.0 - fine));
                if body <= 0.08 {
                    // Splinters fly ahead of the blast, burning at the tip
                    // and trailing smoke, and drop as they slow.
                    let mut out = None;
                    for i in 0..(7 + (r / 6.0) as i32) {
                        let q = |k: i32| noise(i, seed, 20 + k);
                        let a = q(0) * TAU;
                        let far = (0.9 + 0.75 * q(1)) * (1.0 - (1.0 - t).powf(2.2));
                        let (dx, dy) = (a.cos(), a.sin() * 0.75 - 0.35);
                        let drop = 0.55 * t * t * q(2);
                        let along = (x * dx + (y - drop) * dy) / (dx * dx + dy * dy);
                        if along > far || along < far * 0.35 || t > 0.72 {
                            continue;
                        }
                        let off =
                            ((x - dx * along).powi(2) + (y - drop - dy * along).powi(2)).sqrt();
                        let k = (along - far * 0.35) / (far * 0.65).max(0.01);
                        if off * r < 0.45 + 1.1 * k * (1.0 - t) {
                            out = Some(if k > 0.80 {
                                Dot::Lamp(heat.2)
                            } else if k > 0.5 && t < 0.45 {
                                Dot::Tone(heat.0, 0.35 + 0.6 * k)
                            } else {
                                Dot::Tone(heat.1, 0.40)
                            });
                        }
                    }
                    return out;
                }
                // Hot in the middle of each lobe and in the folds, cooling
                // from the rim inward.
                // The heart of the fire lies low; the crown cools first and
                // turns to rising smoke.
                let heart = 1.0 - (x * x + (y - 0.12 - 0.5 * rise).powi(2)).sqrt() / (0.35 + grow);
                let hot = 0.92 - 2.05 * t
                    + 0.35 * (body - 0.45)
                    + 0.95 * heart
                    + 0.34 * y
                    + 0.62 * (n - 0.5)
                    + 0.38 * (fine - 0.5);
                if hot > 1.48 {
                    Some(Dot::Lamp(0))
                } else if hot > 1.22 {
                    Some(Dot::Lamp(heat.2))
                } else if hot > 0.22 {
                    Some(Dot::Tone(heat.0, 0.06 + 0.80 * hot - 0.16 * (1.0 - lit)))
                } else {
                    // Smoke, lit from above, glowing where it is still thin.
                    let rim = (0.30 - body).max(0.0);
                    Some(Dot::Tone(
                        heat.1,
                        (0.10 + 0.42 * lit + 0.40 * (n - 0.4) + 0.25 * (fine - 0.5))
                            * (1.0 + 0.35 * t)
                            + 0.4 * rim,
                    ))
                }
            })
        })
        .collect()
}

/// A muzzle or hit flash: a hot core in a ragged ball of flame that breaks
/// up as it cools.
fn flash(r: f32, frames: usize, ramp: Ramp, lamp: u8, seed: i32) -> Vec<Picture> {
    let s = (r * 2.4) as i32 / 2 * 2 + 4;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let k = r * (0.72 + 0.40 * t);
            paint(s, s, |x, y| {
                let d = (x * x + y * y).sqrt().max(0.01);
                let (c, z) = (x / d, y / d);
                let g =
                    |q: f32, n: i32| smooth(c * q + 40.0, z * q + 40.0, seed + n + 5 * f as i32);
                let edge = 0.42 + 0.50 * g(2.6, 0) + 0.28 * (g(6.0, 1) - 0.5);
                let curl = smooth(x / 3.2 + 60.0, y / 3.2 + 60.0, seed + f as i32) - 0.5;
                let v = 1.0 - d / (k * edge) + 0.35 * curl - 0.75 * t * t;
                (v > 0.02).then_some(if v > 0.62 - 0.1 * t {
                    Dot::Lamp(if v > 0.76 && t < 0.5 { 0 } else { lamp })
                } else {
                    Dot::Tone(ramp, (0.34 + 0.95 * v) * (1.0 - 0.35 * t))
                })
            })
        })
        .collect()
}

/// Dust and chips where a shot strikes.
fn chips(ramp: Ramp, n: i32, frames: usize, seed: i32) -> Vec<Picture> {
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.6) / frames as f32;
            let mut p = paint(44, 44, |x, y| {
                let d =
                    ((x / 12.0).powi(2) + ((y + 7.0 * t) / 8.5).powi(2)).sqrt() / (0.35 + 0.8 * t);
                let v = (1.0 - d) * (1.0 - t)
                    - 0.30 * (1.0 - smooth(x / 3.0 + 40.0, y / 3.0 + 40.0, seed));
                (v > 0.0).then_some(Dot::Tone(ramp, 0.50 + v * 0.7))
            });
            for i in 0..n {
                let (a, s) = (noise(i, seed, 1) * PI, 8.0 + 11.0 * noise(i, seed, 2));
                let (x, y) = (
                    22.0 + a.cos() * s * t,
                    23.0 - a.sin() * s * t * 1.5 + 15.0 * t * t,
                );
                let c = index(Dot::Tone(ramp, 1.0 - 0.5 * t), 0, 0);
                p.set(x as i32, y as i32, c);
                if i % 2 == 0 && t < 0.6 {
                    p.set(x as i32 + 1, y as i32, c);
                }
            }
            p
        })
        .collect()
}

/// A crooked bright line.
fn crook(
    p: &mut Picture,
    a: (f32, f32),
    b: (f32, f32),
    wild: f32,
    seed: i32,
    core: u8,
    rim: Option<Ramp>,
) {
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt().max(1.0);
    let (nx, ny) = (-(b.1 - a.1) / len, (b.0 - a.0) / len);
    let steps = (len * 1.5) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let bend = (smooth(t * len / 9.0 + 7.0, 3.0, seed) - 0.5
            + 0.5 * (smooth(t * len / 3.0 + 3.0, 8.0, seed + 1) - 0.5))
            * wild
            * (t * PI).sin().max(0.15);
        let (x, y) = (
            a.0 + (b.0 - a.0) * t + nx * bend,
            a.1 + (b.1 - a.1) * t + ny * bend,
        );
        let (x, y) = (x as i32, y as i32);
        if let Some(r) = rim {
            for (i, j) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                if p.get(x + i, y + j) == 0 {
                    p.set(x + i, y + j, r.at(9));
                }
            }
        }
        p.set(x, y, LAMPS + core);
    }
}

/// A discharge around a point.
fn zap(r: f32, frames: usize, ramp: Ramp, lamp: u8, seed: i32) -> Vec<Picture> {
    let s = (r * 2.4) as i32 / 2 * 2 + 4;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let c = s as f32 / 2.0;
            let mut p = paint(s, s, |x, y| {
                let d = (x * x + y * y * 1.6).sqrt() / (r * (0.55 + 0.35 * t));
                let v = (1.0 - d) * (1.0 - t) * 1.5
                    - 0.25 * smooth(x / 3.0 + 50.0, y / 3.0 + 50.0, seed + f as i32);
                (v > 0.05).then_some(if v > 0.85 {
                    Dot::Lamp(0)
                } else {
                    Dot::Tone(ramp, 0.4 + 0.7 * v)
                })
            });
            for i in 0..(5.0 * (1.0 - t) + 1.0) as i32 {
                let a = noise(i, f as i32, seed) * TAU;
                let d = r * (0.6 + 0.6 * noise(i, f as i32, seed + 1)) * (0.6 + 0.5 * t);
                crook(
                    &mut p,
                    (c, c),
                    (c + a.cos() * d, c + a.sin() * d * 0.7),
                    r * 0.5,
                    seed + i + f as i32 * 9,
                    lamp,
                    None,
                );
            }
            p
        })
        .collect()
}

/// Sap that bursts, spreads in a seething pool and eats away in vapour.
fn acid(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let (w, h) = ((r * 2.6) as i32 / 2 * 2 + 4, (r * 2.8) as i32 / 2 * 2 + 4);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let wide = r * (0.35 + 0.65 * (1.0 - (1.0 - t).powi(4)));
            let dry = (t - 0.55).max(0.0) * 2.2;
            paint(w, h, |x, y| {
                // Drops thrown out in low arcs, each with a thin tail.
                for i in 0..(9 + (r * 0.35) as i32) {
                    let q = |k: i32| noise(i, k, seed + 9);
                    let a = (i as f32 + q(1)) * 2.4;
                    let far = r * (0.45 + 0.70 * q(2));
                    let life = 0.45 + 0.35 * q(3);
                    for tail in 0..3 {
                        let u = t / life - tail as f32 * 0.055;
                        if !(0.0..1.0).contains(&u) || t > life {
                            continue;
                        }
                        let px = a.cos() * far * u;
                        let py = a.sin() * far * 0.5 * u - r * (1.2 + 1.8 * q(4)) * u * (1.0 - u);
                        let size = (0.7 + r * 0.045 * (0.5 + q(5))) * (1.0 - 0.28 * tail as f32);
                        let (dx, dy) = (x - px, y - py);
                        if dx * dx + dy * dy < size * size {
                            return Some(if tail == 0 && dx - dy > size * 0.3 {
                                Dot::Lamp(1)
                            } else if tail < 2 {
                                Dot::Lamp(6)
                            } else {
                                Dot::Tone(Ramp::Grass, 0.55)
                            });
                        }
                    }
                }
                // The first gush stands up in the middle.
                let gush = 1.0 - t / 0.34;
                if gush > 0.0 {
                    let up = -y / (r * 1.15 * (0.35 + 2.6 * t).min(1.0));
                    let half = r
                        * 0.34
                        * gush.sqrt()
                        * (1.0 - 0.75 * up)
                        * (0.65 + 0.8 * wisps(x + 40.0, y + 60.0 * t, 3.0 + r * 0.06, seed + 2));
                    if (-0.12..1.0).contains(&up) && x.abs() < half {
                        let lit = 0.5 + 0.5 * x / half;
                        return Some(if lit > 0.80 {
                            Dot::Lamp(1)
                        } else if lit > 0.42 {
                            Dot::Lamp(6)
                        } else {
                            Dot::Tone(Ramp::Grass, 0.40 + 0.7 * lit)
                        });
                    }
                }
                // Bubbles swell in the pool and burst.
                for i in 0..(5 + (r * 0.35) as i32) {
                    let q = |k: i32| noise(i, k, seed + 31);
                    let u = (t * 2.6 + q(1)).fract();
                    let (a, d) = (q(2) * TAU, wide * 0.72 * q(3).sqrt());
                    let size = (0.8 + r * 0.10 * (0.4 + q(4))) * u;
                    let (dx, dy) = (x - a.cos() * d, y - a.sin() * d * 0.5 + size * 0.4);
                    let e = (dx * dx + dy * dy).sqrt() / size.max(0.1);
                    if e < 1.0 && t > 0.08 && dry < 0.75 {
                        return Some(if dx - dy > size * 0.7 {
                            Dot::Lamp(1)
                        } else if e > 0.72 {
                            Dot::Tone(Ramp::Grass, 0.28)
                        } else {
                            Dot::Tone(Ramp::Grass, 0.80)
                        });
                    }
                }
                let ragged = wisps(x, y * 2.0, 3.0 + r * 0.12, seed);
                let d = ((x / wide).powi(2) + (y * 2.0 / wide).powi(2)).sqrt();
                let pool = 1.0 - d - 0.55 * (1.0 - ragged) - dry * (0.4 + ragged * 0.8) + 0.12;
                if pool > 0.0 {
                    return Some(if pool < 0.09 {
                        Dot::Tone(Ramp::Grass, 0.22)
                    } else if pool > 0.34 && dry < 0.2 {
                        Dot::Lamp(6)
                    } else {
                        Dot::Tone(Ramp::Grass, 0.42 + 0.9 * pool)
                    });
                }
                // Vapour, thin enough to see through.
                let up = -y / (r * 1.25);
                let spread = 1.0 - (x / (wide * (0.75 + 0.35 * up))).powi(2);
                let mist = wisps(x + 6.0 * up, y + r * 1.3 * t, 3.4 + r * 0.10, seed + 6);
                let k = mist + 0.30 * spread - 0.55 * up - 0.45 * (t - 0.55).abs();
                let gap = ((x.floor() + y.floor()) as i32).rem_euclid(2) == 0;
                ((0.0..1.0).contains(&up) && spread > 0.0 && k > if gap { 0.58 } else { 0.76 })
                    .then_some(Dot::Tone(Ramp::Grass, 0.34 + 0.45 * k))
            })
        })
        .collect()
}

/// Drops of water thrown out.
fn splat(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let s = (r * 2.8) as i32 / 2 * 2 + 4;
    let n = 9 + (r * 0.5) as i32;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            paint(s, s, |x, y| {
                let mut v = 0.0f32;
                let mut all = 0.0f32;
                let mut top = 0.0f32;
                for i in 0..n {
                    let a = (i as f32 + noise(i, seed, 1)) / n as f32 * TAU;
                    let q = r * (0.35 + 0.75 * noise(i, seed, 2));
                    let (px, py) = (
                        a.cos() * q * t.sqrt(),
                        a.sin() * q * 0.55 * t.sqrt()
                            - r * 1.5 * (0.5 + noise(i, seed, 3)) * t * (1.0 - t),
                    );
                    let rad = r * (0.13 + 0.16 * noise(i, seed, 4)) * (1.0 - 0.75 * t).max(0.1);
                    // Drops stretch along their flight and wobble.
                    let (c, z) = (a.cos(), a.sin() * 0.55 - 0.9 * (1.0 - 2.0 * t));
                    let l = (c * c + z * z).sqrt().max(0.1);
                    let (c, z) = (c / l, z / l);
                    let along = (x - px) * c + (y - py) * z;
                    let across = (y - py) * c - (x - px) * z;
                    let long = 1.0 + 1.3 * noise(i, seed, 5) * (1.0 - t);
                    let rad = rad * (0.75 + 0.55 * smooth(x / 3.0 + 20.0, y / 3.0 + 20.0, seed));
                    let d = 1.0 - ((along / long).powi(2) + (across * 1.15).powi(2)) / (rad * rad);
                    if d > 0.0 {
                        // Drops that touch run into one another.
                        v = v.max(d);
                        all += d;
                        top += d * ((x - px) * 0.5 - (y - py)) / rad;
                    }
                }
                let top = top / all.max(1e-3);
                // The pool that spreads on the ground.
                let pool = 1.0
                    - ((x / (r * (0.35 + 0.6 * t))).powi(2)
                        + (y / (r * 0.5 * (0.35 + 0.6 * t))).powi(2))
                    - 0.7 * (1.0 - smooth(x / 4.0 + 30.0, y / 4.0 + 30.0, seed))
                    - (t - 0.5).max(0.0) * 1.6;
                if v > 0.0 {
                    Some(Dot::Tone(Ramp::Water, 0.55 + 0.40 * top))
                } else if pool > 0.0 {
                    Some(Dot::Tone(Ramp::Water, 0.34 + 0.5 * pool.min(0.8)))
                } else {
                    None
                }
            })
        })
        .collect()
}

/// Flames and black smoke from the pixels where a building broke, as an
/// endless loop of pictures of a size.
pub fn blaze((w, h): (i32, i32), at: &[(f32, f32)], frames: usize, seed: i32) -> Vec<Picture> {
    let mut out = vec![Picture::new(w, h); frames];
    for (k, &(x, y)) in at.iter().enumerate() {
        let k = k as i32;
        let big = 1.0 - 0.25 * (k % 3) as f32;
        let flames = fire(8.0 * big, 19.0 * big, frames, seed + 13 * k);
        for (f, on) in out.iter_mut().enumerate() {
            let t = f as f32 / frames as f32;
            plume(on, x, y - 12.0 * big, 0.62 * big, t, seed + k, "FIRE");
            let p = &flames[f];
            on.paste(p, x as i32 - p.w / 2, y as i32 + 4 - p.h / 2);
        }
    }
    out
}

/// A fire that burns without end.
fn fire(w: f32, h: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let (cw, ch) = ((w * 2.6) as i32 / 2 * 2, (h * 2.4) as i32 / 2 * 2);
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            paint(cw, ch, |x, y| {
                // 0 at the foot, 1 at the tip; the noise climbs and wraps.
                let up = -y / h + 0.15;
                if !(-0.05..1.15).contains(&up) {
                    return None;
                }
                let one = |s: f32| wisps(x, y + s * h, 4.0 + w * 0.10, seed);
                let n = one(t) * (1.0 - t) + one(t - 1.0) * t;
                let sway = (up * 4.0 + t * TAU).sin() * 0.10 * up;
                let side = (x / w - sway).abs() / (1.0 - 0.75 * up.max(0.0)).max(0.1);
                // The foot is round, as on uneven ground.
                let foot = ((0.14 - up) / 0.19).max(0.0).powi(2) * (0.35 + 1.4 * side);
                let v = 1.15 - side * 1.55 - up * 0.85 + (n - 0.5) * 1.7 - foot;
                if v > 0.95 {
                    Some(Dot::Lamp(1))
                } else if v > 0.18 {
                    Some(Dot::Tone(Ramp::Fire, 0.15 + v * 0.85))
                } else {
                    None
                }
            })
        })
        .collect()
}

/// A puff that rises and thins out.
fn smoke(r: f32, frames: usize, ramp: Ramp, base: f32, seed: i32) -> Vec<Picture> {
    let s = (r * 3.0) as i32 / 2 * 2 + 4;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            paint(s, s, |x, y| {
                let y = y + r * 0.9 * t - r * 0.3;
                let q = r * (0.42 + 0.62 * t);
                let d = (x * x + y * y).sqrt() / q;
                let v = 1.0 - d - 0.85 * (1.0 - wisps(x, y, 3.0 + r * 0.15, seed)) - t * 0.42;
                let thin = noise(x as i32 + 300, y as i32 + 300, seed + 5) < 1.5 - 1.2 * t;
                (v > -0.32 && d < 1.0 && thin)
                    .then(|| Dot::Tone(ramp, base + 0.22 * (x * 0.5 - y) / q + 0.25 * v))
            })
        })
        .collect()
}

/// Draws what rises from a building's vent at time `t` of an endless loop
/// from 0 to 1: smoke for the Combine, mist for the Compact, spores for the
/// Choir.
pub fn plume(on: &mut Picture, x: f32, y: f32, strength: f32, t: f32, seed: i32, side: &str) {
    if side == "VC" {
        for i in 0..(15.0 * strength) as i32 {
            let a = (t + noise(i, 1, seed)).fract();
            let sway = (a * 5.0 + noise(i, 2, seed) * TAU).sin() * 5.0;
            let from = (noise(i, 3, seed) - 0.5) * 26.0 * strength;
            let (px, py) = ((x + from + sway) as i32, (y - 42.0 * strength * a) as i32);
            let c = if a < 0.55 { LAMPS + 6 } else { LAMPS + 7 };
            on.set(px, py, c);
            if a < 0.7 {
                on.set(px + 1, py, c);
                on.set(px + 1, py - 1, c);
                on.set(px, py - 1, Ramp::Grass.at(if a < 0.4 { 15 } else { 10 }));
            }
        }
        return;
    }
    let (ramp, base, rise) = if side == "KI" {
        (Ramp::Grey, 0.40, 54.0)
    } else if side == "FIRE" {
        (Ramp::Grey, 0.12, 62.0)
    } else {
        (Ramp::Snow, 0.72, 24.0)
    };
    // Puffs that melt into one trail, widening and thinning as it drifts off.
    const PUFFS: i32 = 13;
    let puffs: Vec<(f32, f32, f32, f32)> = (0..PUFFS)
        .map(|i| {
            let a = (t + i as f32 / PUFFS as f32).fract();
            let side = (noise(i, 7, seed) - 0.5) * (2.0 + 9.0 * a);
            (
                x + strength * (17.0 * a * a + side),
                y - rise * strength * a,
                strength * (3.4 + 9.0 * a) * (0.8 + 0.4 * noise(i, 8, seed)),
                a,
            )
        })
        .collect();
    let reach = (rise * strength) as i32 + 16;
    for py in y as i32 - reach..=y as i32 + 8 {
        for px in x as i32 - 20..=x as i32 + 34 {
            let (mut all, mut lit, mut age) = (0.0f32, 0.0f32, 0.0f32);
            for &(cx, cy, r, a) in &puffs {
                let (dx, dy) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
                let d = 1.0 - (dx * dx + dy * dy) / (r * r);
                if d > 0.0 {
                    // The youngest are dense, the oldest a haze.
                    let k = d * (1.15 - a);
                    all += k;
                    lit += k * (dx * 0.4 - dy) / r;
                    age += k * a;
                }
            }
            if all <= 0.0 {
                continue;
            }
            let (lit, age) = (lit / all, age / all);
            // The holes rise with the smoke and close on themselves.
            let climb = (py as f32 - y) / (rise * strength) + t;
            let ragged = 0.6 * noise_loop((px as f32 - x) / 5.0 + 30.0, climb * 9.0, 9, seed)
                + 0.4 * noise_loop((px as f32 - x) / 2.4 + 30.0, climb * 18.0, 18, seed + 1);
            if all < 0.16 + (0.10 + 1.0 * age * age) * ragged {
                continue;
            }
            let light = base + 0.24 * age + 0.26 * lit + 0.18 * (ragged - 0.5);
            on.set(px, py, ramp.at((light.clamp(0.0, 1.0) * 15.0 + 0.5) as i32));
        }
    }
}

/// Smooth noise that repeats after `n` steps of `y`.
fn noise_loop(x: f32, y: f32, n: i32, k: i32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (a, b) = (s(x - i), s(y - j));
    let g = |p: i32, q: i32| noise(i as i32 + p, (j as i32 + q).rem_euclid(n), k);
    let top = g(0, 0) + (g(1, 0) - g(0, 0)) * a;
    let low = g(0, 1) + (g(1, 1) - g(0, 1)) * a;
    top + (low - top) * b
}

/// The Compact's burst: a white star, a broken ring of light and flying
/// slivers of crystal.
fn nova(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let size = (r * 3.2) as i32 / 2 * 2 + 8;
    let n = 7 + (r / 5.0) as i32;
    (0..frames)
        .map(|f| {
            let t = f as f32 / (frames - 1).max(1) as f32;
            let mut p = paint(size, size, |x, y| {
                let (x, y) = (x / r, y / r);
                for i in 0..n {
                    let q = |k: i32| noise(i, k, seed);
                    let a = (i as f32 + 0.8 * q(1)) / n as f32 * TAU;
                    let far = (0.75 + 0.65 * q(2)) * (1.0 - (1.0 - t).powf(2.4));
                    let (c, s) = (a.cos(), a.sin() * 0.8);
                    let (dx, dy) = (x - c * far, y - s * far - 0.35 * t * t * q(3));
                    let l = (c * c + s * s).sqrt();
                    let along = (dx * c + dy * s) / l;
                    let across = (dy * c - dx * s) / l;
                    let k = (1.0 - 0.75 * t) * (0.7 + 0.5 * q(4));
                    let e = along.abs() / (0.26 * k) + across.abs() / (0.075 * k + 0.6 / r);
                    if e < 1.0 && t > 0.06 {
                        // Each sliver has a lit and a dark facet.
                        return Some(if across > 0.0 {
                            Dot::Tone(Ramp::Steel, 0.62 - 0.35 * t)
                        } else if t < 0.6 {
                            Dot::Lamp(if e < 0.35 { 0 } else { 8 })
                        } else {
                            Dot::Tone(Ramp::Teal, 0.95 - 0.4 * t)
                        });
                    }
                }
                let d = (x * x + y * y * 1.3).sqrt();
                let a = y.atan2(x);
                let star = 0.70 + 0.30 * (a * 5.0 + seed as f32).cos().abs().powi(4);
                let core = 0.85 * star * (1.0 - t).powf(0.8) * (0.45 + 2.2 * t).min(1.0);
                if d < core {
                    let e = 1.0 - d / core;
                    return Some(if e > 0.55 && t < 0.55 {
                        Dot::Lamp(0)
                    } else if e > 0.30 && t < 0.7 {
                        Dot::Lamp(8)
                    } else {
                        Dot::Tone(Ramp::Teal, 0.45 + 0.9 * e)
                    });
                }
                // The ring runs out along the ground.
                let d = (x * x + 3.6 * (y - 0.10).powi(2)).sqrt();
                let a = (1.9 * (y - 0.10)).atan2(x);
                let front = 1.38 * (1.0 - (1.0 - t).powf(2.6));
                let wide = 0.13 * (1.0 - t) + 0.04;
                let e = 1.0 - (d - front).abs() / wide;
                let piece = noise((a / TAU * 26.0).floor() as i32 + 40, 5, seed);
                if e > 0.0 && t > 0.05 && piece > 1.25 * t - 0.25 {
                    return Some(if e > 0.6 && t < 0.4 {
                        Dot::Lamp(8)
                    } else {
                        Dot::Tone(Ramp::Teal, 0.30 + 0.70 * e * (1.0 - 0.6 * t))
                    });
                }
                // A cold haze stays inside the ring for a while.
                let haze = wisps(x * r, y * r - 9.0 * t, 3.0 + r * 0.10, seed);
                let sieve = noise((x * r) as i32 + 300, (y * r) as i32 + 300, seed);
                (d < front && haze - 0.30 * sieve > 0.50 + 0.5 * (t - 0.35).abs())
                    .then_some(Dot::Tone(Ramp::Teal, 0.35 + 0.8 * (haze - 0.4)))
            });
            let c = size as f32 / 2.0;
            for i in 0..(3.0 * (1.0 - 1.4 * t)).ceil().max(0.0) as i32 {
                let a = noise(i, f as i32, seed + 3) * TAU;
                crook(
                    &mut p,
                    (c, c),
                    (c + a.cos() * r * 1.05, c + a.sin() * r * 0.85),
                    r * 0.4,
                    seed + i + f as i32 * 7,
                    8,
                    None,
                );
            }
            p
        })
        .collect()
}

/// An ellipse on the ground.
fn ring(r: f32, frames: usize, ramp: Ramp, out: bool, thick: f32) -> Vec<Picture> {
    let (w, h) = ((r * 2.0) as i32 / 2 * 2 + 6, r as i32 / 2 * 2 + 6);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let k = if out { t } else { 1.0 - 0.8 * t };
            paint(w, h, |x, y| {
                let d = (x * x + 4.0 * y * y).sqrt();
                let e = 1.0 - (d - r * k).abs() / (thick * (1.0 - 0.6 * t));
                (e > 0.0).then_some(Dot::Tone(ramp, 1.05 - 0.55 * t - 0.3 * (1.0 - e)))
            })
        })
        .collect()
}

/// Water thrown up.
fn splash(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let s = (r * 3.0) as i32 / 2 * 2;
    let drops = splat(r, frames, seed);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let mut p = paint(s, s, |x, y| {
                let d = (x * x + 4.0 * y * y).sqrt();
                let e = 1.0 - (d - r * (0.4 + 0.9 * t)).abs() / (2.6 * (1.0 - t) + 0.4);
                let col = 1.0
                    - (x / (r * 0.34)).abs()
                    - (-y / (r * 1.5 * (t * PI).sin().max(0.05)) - 0.5).abs() * 1.4;
                if col > 0.55 * smooth(x / 2.0 + 20.0, y / 3.0 + 40.0 * t, seed) && y < 2.0 {
                    Some(Dot::Tone(Ramp::Snow, 0.75 + 0.3 * col))
                } else {
                    (e > 0.0).then_some(Dot::Tone(Ramp::Water, 0.95 - 0.3 * t))
                }
            });
            let o = &drops[f];
            for y in 0..o.h {
                for x in 0..o.w {
                    let c = o.get(x, y);
                    if c != 0 {
                        p.set(
                            x + (s - o.w) / 2,
                            y + (s - o.h) / 2,
                            c.max(Ramp::Water.at(10)),
                        );
                    }
                }
            }
            p
        })
        .collect()
}

/// A dome that closes over a place.
fn dome(r: f32, frames: usize, ramp: Ramp, lamp: u8) -> Vec<Picture> {
    let (w, h) = ((r * 2.0) as i32 / 2 * 2 + 8, (r * 2.0) as i32 / 2 * 2 + 8);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let (grow, thin) = ((t * 2.2).min(1.0), ((t - 0.6) * 2.5).max(0.0));
            paint(w, h, |x, y| {
                let y = y + r * 0.05;
                let k = r * (1.0 - (1.0 - grow).powi(2));
                // The upper half of a ball and its foot on the ground.
                let edge = if y < 0.0 {
                    (x * x + y * y * 1.3).sqrt()
                } else {
                    (x * x + 4.0 * y * y).sqrt()
                } / k.max(1.0);
                if edge > 1.0 {
                    return None;
                }
                let hex =
                    ((x * 0.22).sin() + (x * 0.11 + y * 0.19).sin() + (x * 0.11 - y * 0.19).sin())
                        .abs();
                let hex = if ramp == Ramp::Rust {
                    // The Combine's is of riveted plates, molten at the seams.
                    let (a, b) = (x / k.max(1.0), (y / k.max(1.0)).min(0.0));
                    let row = (1.0 + b) * 5.0;
                    let round = a / (1.0 - 0.95 * b * b).max(0.05).sqrt();
                    let col = round.clamp(-1.0, 1.0).asin() * 2.6 + 0.5 * (row.floor() % 2.0) + 9.0;
                    let seam = row.fract() < 0.13 || col.fract() < 0.09;
                    let rivet =
                        (row.fract() - 0.32).abs() < 0.06 && (col.fract() * 5.0).fract() < 0.22;
                    if y > 0.0 {
                        // Its foot lies open on the ground.
                        1.0
                    } else if seam || rivet {
                        0.0
                    } else {
                        1.0
                    }
                } else {
                    hex
                };
                let rim = edge.powi(5);
                let v = rim * 1.1 + if hex < 0.22 { 0.45 } else { 0.0 } - thin;
                let speck = noise(x as i32 + 200, y as i32 + 200, 5) < 0.10 * (1.0 - thin);
                if v > 0.95 {
                    Some(Dot::Lamp(lamp))
                } else if v > 0.25 || speck {
                    Some(Dot::Tone(ramp, 0.45 + 0.6 * v.max(0.1)))
                } else {
                    None
                }
            })
        })
        .collect()
}

/// The cloud of the greatest blast.
fn mushroom(frames: usize) -> Vec<Picture> {
    (0..frames)
        .map(|f| {
            let t = f as f32 / (frames - 1) as f32;
            paint(296, 400, |x, y| {
                let up = 1.0 - (1.0 - t).powf(2.4);
                let foot = 40.0;
                let top = foot - 60.0 - 105.0 * up;
                let roll = t * 60.0;
                let n = wisps(x, y + roll, 17.0, 71);
                let cap_r = 26.0 + 78.0 * up;
                let cap = 1.0 - ((x / cap_r).powi(2) + ((y - top) / (cap_r * 0.62)).powi(2));
                let under = 1.0
                    - ((x / (cap_r * 0.7)).powi(2)
                        + ((y - top - cap_r * 0.42) / (cap_r * 0.30)).powi(2));
                let stem_w = 15.0 + 17.0 * up + 16.0 * ((y - foot + 40.0) / 60.0).clamp(0.0, 1.0);
                let stem = if y > top && y < foot {
                    1.0 - (x / stem_w).powi(2)
                } else {
                    0.0
                };
                let skirt = 1.0
                    - ((x / (30.0 + 100.0 * up)).powi(2)
                        + ((y - foot) / (10.0 + 20.0 * up)).powi(2));
                let body = cap.max(under * 0.8).max(stem).max(skirt * 0.9);
                let v = body - 0.55 * (1.0 - n) - (t - 0.62).max(0.0) * 2.3;
                if t < 0.16 {
                    // The first light.
                    let d = (x * x + 3.0 * (y - foot + 24.0).powi(2)).sqrt() / (60.0 + 420.0 * t);
                    if d < 1.0 {
                        return Some(if d < 0.55 {
                            Dot::Lamp(0)
                        } else {
                            Dot::Tone(Ramp::Fire, 1.35 - 0.7 * d)
                        });
                    }
                }
                if v <= 0.0 {
                    let d = (x * x + 4.0 * (y - foot).powi(2)).sqrt();
                    let e = 1.0 - (d - 138.0 * (t * 2.2).min(1.0)).abs() / 5.0;
                    return (e > 0.0
                        && t < 0.45
                        && noise(x as i32 + 400, y as i32 + 400, 3) < 0.75)
                        .then_some(Dot::Tone(Ramp::Sand, 0.9 - t));
                }
                let lit = 0.5 + 0.35 * x / cap_r - 0.4 * (y - top) / cap_r;
                // Billows roll over each other: bright folds, dark creases.
                let roils = wisps(x + 300.0, y + 1.4 * roll, 7.0 + 6.0 * up, 74);
                let hot = 0.98 - t * 1.45 + 0.75 * (roils - 0.5) + 0.35 * (n - 0.5) + 0.30 * v
                    - 0.30 * lit
                    + 0.20 * ((y - top) / 120.0).clamp(0.0, 1.0);
                if hot > 1.12 {
                    return Some(Dot::Lamp(if hot > 1.26 { 0 } else { 1 }));
                }
                Some(if hot > 0.42 {
                    Dot::Tone(Ramp::Fire, hot * 0.85)
                } else {
                    Dot::Tone(
                        Ramp::Concrete,
                        0.14 + 0.40 * lit.clamp(0.0, 1.0)
                            + 0.22 * (n - 0.35)
                            + 0.42 * (roils - 0.45),
                    )
                })
            })
        })
        .collect()
}

/// A storm cloud lit from within.
fn cloud(seed: i32) -> Vec<Picture> {
    let frames = 24;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let on = (t * 5.0).min(1.0) * ((1.0 - t) * 5.0).min(1.0);
            let spark = noise(f, seed, 8) > 0.62;
            paint(250, 190, |x, y| {
                // An anvil of heaped lobes over a flat dark base.
                let mut v = -1.0f32;
                let mut top = 0.0f32;
                for i in 0..22 {
                    let q = |k: i32| noise(i, k, seed + 3);
                    let (cx, cy) = (
                        (i as f32 - 10.5) * 8.4 + 14.0 * (q(1) - 0.5),
                        20.0 - 66.0
                            * q(2)
                            * (1.0 - ((i as f32 - 10.5 + 5.0 * (q(6) - 0.5)) / 11.5).powi(2))
                                .max(0.0),
                    );
                    let r = 13.0 + 15.0 * q(3) + 0.10 * (cy + 40.0).max(0.0);
                    let e = 1.0 - (((x - cx) / r).powi(2) + ((y - cy) / (r * 0.98)).powi(2)).sqrt();
                    if e > v {
                        v = e;
                        top = (-(y - cy) * 0.9 + (cx - x) * 0.35) / r;
                    }
                }
                let n = wisps(x + 12.0 * t, y, 9.0, seed);
                let base = ((y - 34.0 - 14.0 * (smooth(x / 14.0 + 50.0, 4.0, seed) - 0.5)) / 16.0)
                    .max(0.0);
                let v = v - 0.42 * (1.0 - n) - 0.8 * base * base - 1.1 * (1.0 - on) + 0.12;
                if v <= 0.0 {
                    return None;
                }
                let core = ((x - 20.0).powi(2) + ((y - 6.0) * 1.5).powi(2)).sqrt();
                let glow = if spark {
                    (1.15 - core / 62.0 + 0.7 * (n - 0.5)).max(0.0)
                } else {
                    0.0
                };
                Some(if glow > 0.80 {
                    Dot::Lamp(if glow > 0.98 { 0 } else { 8 })
                } else if glow > 0.38 {
                    Dot::Tone(Ramp::Teal, 0.10 + 0.85 * glow)
                } else {
                    Dot::Tone(
                        Ramp::Steel,
                        // Pale crowns above, slate below.
                        0.22 + 0.24 * top - 0.0042 * y + 0.34 * (n - 0.4) + 0.3 * glow,
                    )
                })
            })
        })
        .collect()
}

/// One straight piece of lightning: its ends and the width at each.
type Run = ((f32, f32), (f32, f32), f32, f32);

/// Corner points of a stroke of lightning: straight runs of uneven length
/// that keep falling.
fn stroke(a: (f32, f32), b: (f32, f32), wild: f32, seed: i32) -> Vec<(f32, f32)> {
    let mut out = vec![a];
    let mut t = 0.0;
    for i in 0.. {
        t += 0.018 + 0.050 * noise(i, seed, 1);
        if t >= 0.96 {
            break;
        }
        // A wide wander with sharp kinks upon it.
        let side = ((smooth(t * 4.5 + 9.0, 2.0, seed) - 0.5) * 1.1
            + (noise(i, seed, 2) - 0.5) * 0.42)
            * wild
            * (1.0 - t * t)
            * (t * 8.0).min(1.0);
        out.push((a.0 + (b.0 - a.0) * t + side, a.1 + (b.1 - a.1) * t));
    }
    out.push(b);
    out
}

/// A bolt that falls from the clouds to the canvas centre: a tapering trunk
/// with branches, another shape at every restrike.
fn bolt(seed: i32) -> Vec<Picture> {
    // The strength of each frame and the shape it shows.
    const SHOW: [(f32, i32); 6] = [(0.65, 0), (1.0, 0), (0.0, 0), (1.0, 1), (0.75, 1), (0.4, 2)];
    SHOW.iter()
        .map(|&(power, shape)| {
            let k = seed * 10 + shape;
            let from = (75.0 + 40.0 * (noise(k, 1, 1) - 0.5), 0.0);
            let trunk = stroke(from, (75.0, 319.0), 46.0, k);
            let mut runs: Vec<Run> = Vec::new();
            let n = trunk.len() - 1;
            for i in 0..n {
                let w = |i: usize| 3.0 - 1.1 * i as f32 / n as f32;
                runs.push((trunk[i], trunk[i + 1], w(i), w(i + 1)));
                if i > 0 && i + 2 < n && noise(i as i32, k, 4) > 0.68 {
                    let side = if noise(i as i32, k, 5) > 0.5 {
                        1.0
                    } else {
                        -1.0
                    };
                    let p = trunk[i];
                    let reach = 26.0 + 34.0 * noise(i as i32, k, 6);
                    let end = (p.0 + side * reach, (p.1 + reach * 1.7).min(312.0));
                    let arm = stroke(p, end, 20.0, k + 7 * i as i32);
                    // A twig off each branch.
                    let q = arm[arm.len() / 2];
                    let tip = (q.0 + side * 0.2 * reach, q.1 + 0.8 * reach);
                    for w in stroke(q, tip, 9.0, k + 11 * i as i32).windows(2) {
                        runs.push((w[0], w[1], 0.55, 0.3));
                    }
                    let m = arm.len() - 1;
                    for j in 0..m {
                        let w = |j: usize| 1.7 * (1.0 - j as f32 / m as f32) + 0.25;
                        runs.push((arm[j], arm[j + 1], w(j), w(j + 1)));
                    }
                }
            }
            paint(150, 640, |x, y| {
                let (x, y) = (x + 75.0, y + 320.0);
                if power == 0.0 || y > 330.0 {
                    return None;
                }
                let mut v = 0.0f32;
                for &(a, b, wa, wb) in &runs {
                    if y < a.1.min(b.1) - 12.0 || y > a.1.max(b.1) + 12.0 {
                        continue;
                    }
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let l = (dx * dx + dy * dy).max(0.01);
                    let t = (((x - a.0) * dx + (y - a.1) * dy) / l).clamp(0.0, 1.0);
                    let d = ((x - a.0 - dx * t).powi(2) + (y - a.1 - dy * t).powi(2)).sqrt();
                    let w = (wa + (wb - wa) * t) * power;
                    v = v.max(w / (d + 0.35 * w));
                }
                // Light on the ground where it strikes.
                let (gx, gy) = (x - 75.0, 2.0 * (y - 319.0));
                let q = (gx * gx + gy * gy).sqrt().max(0.1);
                // Sparks run out along the ground in uneven rays.
                let ray = smooth(gx / q * 3.0 + 30.0, gy / q * 3.0 + 30.0, k);
                let g = 1.0 - q / (6.0 + 46.0 * ray * ray * ray);
                let v = v.max(2.2 * g * power);
                if v > 1.7 {
                    Some(Dot::Lamp(0))
                } else if v > 1.0 {
                    Some(Dot::Lamp(8))
                } else {
                    let n = noise(x as i32, y as i32, seed);
                    (v > 0.28 + 0.30 * n).then_some(Dot::Tone(Ramp::Teal, 0.18 + 0.75 * v))
                }
            })
        })
        .collect()
}

/// The great chorus: braided strands of violet light and sap spores gather
/// into a pillar, then it bursts over the ground.
fn chorus(second: bool) -> Vec<Picture> {
    let frames = if second { 16 } else { 24 };
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            paint(300, 260, |x, y| {
                let y = y - 40.0;
                let q = noise(x as i32 + 300, y as i32 + 300, 11);
                let d = (x * x + 4.0 * y * y).sqrt();
                // Spores drift up everywhere in the light.
                let cell = ((x + 300.0) / 9.0, (y + 300.0 + 90.0 * t) / 9.0);
                let own = (cell.0.floor() as i32, cell.1.floor() as i32);
                let at = |k| 0.25 + 0.5 * noise(own.0, own.1, k);
                let speck = (cell.0.fract() - at(1)).abs() < 0.13
                    && (cell.1.fract() - at(2)).abs() < 0.13
                    && noise(own.0, own.1, 3) > 0.80;
                // The pillar: soft at the sides, broader at foot and top.
                let height = (-y / 170.0).clamp(0.0, 1.0);
                let girth =
                    if second {
                        30.0 * (1.0 - t).powf(0.7)
                    } else {
                        4.0 + 22.0 * t * t
                    } * (0.72 + 1.1 * (1.0 - height * 5.0).max(0.0).powi(2) + 0.35 * height);
                let sway = 0.22 * girth * (y / 17.0 + 9.0 * t).sin();
                let fade = if second {
                    1.0 - t * t
                } else {
                    (t * 2.5 - 0.3).clamp(0.0, 1.0)
                };
                let flow = wisps(x * 2.2, y * 0.6 + 120.0 * t, 8.0, 4);
                // It stands on the ground with a rounded, soft foot.
                let side = (1.0 - (x / (girth * 1.15).max(0.5)).powi(2)).max(0.0);
                let pillar = if y < 9.0 * side.sqrt() + 5.0 * (q - 0.5) {
                    (1.0 - ((x - sway * 0.4) / girth.max(0.5)).powi(2))
                        * fade
                        * (0.62 + 0.75 * flow)
                } else {
                    0.0
                };
                // On the ground: a wave with a torn front, or a gathering glow.
                let ground = if second {
                    let a = (x / d.max(0.01), 2.0 * y / d.max(0.01));
                    let torn = smooth(a.0 * 5.0 + 50.0, a.1 * 5.0 + 50.0, 21) - 0.5;
                    let front = 140.0 * (1.0 - (1.0 - t).powi(2)) * (1.0 + 0.16 * torn);
                    let behind = (front - d) / (62.0 * (1.0 - 0.4 * t));
                    if behind < 0.0 {
                        0.0
                    } else {
                        ((1.0 - behind) * 1.15 * (1.0 - t * 0.75)).max(0.0)
                            * (0.45 + 0.9 * wisps(x, y * 2.0, 9.0, 9))
                    }
                } else {
                    // Strands wind inward along the ground.
                    let a = y.atan2(x * 0.5);
                    let arm = ((a * 3.0 + d / 13.0 + 14.0 * t).sin() * 0.5 + 0.5).powi(3);
                    let reach = 118.0 * (1.0 - t).powf(0.6) + 24.0;
                    (1.0 - d / reach).max(0.0) * (0.30 + 1.15 * arm) * (t * 6.0).min(1.0)
                };
                let v = pillar.max(ground);
                if speck && (v > 0.06 || (y < 0.0 && x.abs() < 70.0 * fade)) {
                    return Some(Dot::Lamp(6));
                }
                if v > 1.02 {
                    Some(Dot::Lamp(0))
                } else if v > 0.84 {
                    Some(Dot::Lamp(12))
                } else {
                    (v > 0.12 + 0.30 * q).then_some(Dot::Tone(Ramp::Violet, 0.28 + 0.80 * v))
                }
            })
        })
        .collect()
}

/// A picture of a small model turned about.
fn lump(m: &Model, w: i32, h: i32, zoom: f32) -> Picture {
    let mut l = Lens::centred(w, h);
    l.zoom = zoom;
    l.body(m)
}

const DARK: Mat = mat(0.20, 0.20, 0.22);

/// Turning pieces of wreckage.
fn debris(kind: i32) -> Vec<Picture> {
    (0..12)
        .map(|f| {
            let a = f as f32 / 12.0 * TAU;
            let mut m = Model::new();
            let (c, s) = (a.cos() * 0.16, a.sin() * 0.16);
            match kind {
                1 => {
                    m.rod(V(-c, 0.0, -s), V(c, 0.0, s), 0.06, mat(0.38, 0.36, 0.34));
                    m.ball(V(c, 0.0, s), V(0.08, 0.08, 0.08), glow(1.0, 0.5, 0.1));
                }
                2 => {
                    m.rod(V(-c, -0.05, -s), V(c, 0.05, s), 0.03, mat(0.62, 0.62, 0.64));
                    m.rod(V(-s, 0.0, c), V(s, 0.0, -c), 0.03, mat(0.5, 0.5, 0.52));
                }
                _ => {
                    m.ball(
                        V(0.0, 0.0, 0.0),
                        V(0.07 + c.abs() * 0.4, 0.08, 0.06 + s.abs() * 0.4),
                        DARK,
                    );
                    m.ball(
                        V(c * 0.4, 0.0, s * 0.4),
                        V(0.05, 0.05, 0.05),
                        glow(1.0, 0.8, 0.3),
                    );
                }
            }
            lump(&m, 24, 24, 1.0)
        })
        .collect()
}

/// A death: a figure and what happens to it.
fn death(kind: &str) -> Vec<Picture> {
    let lens = Lens::centred(64, 104);
    let one = |t: f32, facing: usize, seed: i32| {
        let p = lens.body(&infantry::victim(kind, t, facing));
        let (w, h) = (p.w, p.h);
        let mut out = Picture::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let c = p.get(x, y);
                let n = noise(x, y, seed);
                let (fx, fy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                let d = match kind {
                    "SHOCKED" if c != 0 => Some(if (t * 14.0) as i32 % 2 == 0 && t < 0.75 {
                        Dot::Lamp(if n < 0.4 { 0 } else { 8 })
                    } else {
                        Dot::Tone(Ramp::Grey, 0.12 + 0.2 * n)
                    }),
                    "ASHMAN" if c != 0 => (n > t * 1.2 - 0.15).then_some(if n < t * 1.2 {
                        Dot::Lamp(2)
                    } else {
                        Dot::Tone(Ramp::Grey, 0.10 + 0.25 * n)
                    }),
                    "MELTMAN" if c != 0 => (fy > -26.0 + 26.0 * t).then_some(Dot::Tone(
                        if n < t * 1.6 { Ramp::Grass } else { Ramp::Leaf },
                        0.35 + 0.6 * n,
                    )),
                    "PSYMAN" if c != 0 => (n > (t - 0.6) * 3.0).then_some(if n < t {
                        Dot::Tone(Ramp::Violet, 0.5 + 0.5 * n)
                    } else {
                        Dot::Tone(Ramp::Grey, 0.3 + 0.3 * n)
                    }),
                    "BURNMAN" if c != 0 => Some(Dot::Tone(
                        if n < 0.35 { Ramp::Fire } else { Ramp::Earth },
                        0.15 + 0.5 * n,
                    )),
                    "POPMAN" if c != 0 => None,
                    _ => None,
                };
                let extra = match kind {
                    "MELTMAN" => (fx * fx / (4.0 + 260.0 * t) + fy * fy / (1.0 + 40.0 * t)
                        < 1.0 - 0.6 * n - (t - 0.8).max(0.0) * 3.0)
                        .then_some(Dot::Tone(Ramp::Grass, 0.35 + 0.5 * n)),
                    "ASHMAN" => (fx * fx / 90.0 + fy * fy / 16.0 < t - 0.6 * n)
                        .then_some(Dot::Tone(Ramp::Grey, 0.12 + 0.2 * n)),
                    _ => None,
                };
                if let Some(d) = d.or(extra) {
                    out.set(x, y, index(d, x, y));
                } else if c != 0 && kind == "POPMAN" {
                    out.set(x, y, c);
                }
            }
        }
        out
    };
    if kind == "BURNMAN" {
        // spec: S-0615 F1 (eight cycles, stored counter-clockwise from north-west)
        let flames = fire(7.0, 26.0, 6, 31);
        let mut v = Vec::new();
        for cycle in 0..8 {
            for (f, o) in flames.iter().enumerate() {
                let mut p = one(f as f32 / 6.0, cycle, f as i32);
                for y in 0..o.h {
                    for x in 0..o.w {
                        if o.get(x, y) != 0 && noise(x, y + f as i32 * 5, 3) < 0.62 {
                            p.set(x + 28 - o.w / 2, y + 28 - o.h / 2, o.get(x, y));
                        }
                    }
                }
                v.push(p);
            }
        }
        return v;
    }
    let n = if kind == "SHOCKED" { 18 } else { 14 };
    let mut v: Vec<Picture> = (0..n)
        .map(|f| {
            one(
                f as f32 / (n - 1) as f32,
                4,
                7 + if kind == "SHOCKED" { f } else { 0 },
            )
        })
        .collect();
    if kind == "SHOCKED" {
        for (f, p) in v.iter_mut().enumerate().take(13) {
            for k in 0..3 {
                let a = noise(f as i32, k, 5) * TAU;
                crook(
                    p,
                    (28.0, 24.0),
                    (28.0 + a.cos() * 20.0, 24.0 + a.sin() * 18.0),
                    9.0,
                    f as i32 * 5 + k,
                    8,
                    None,
                );
            }
        }
    }
    if kind == "PSYMAN" {
        for (f, p) in v.iter_mut().enumerate() {
            let r = 4.0 + f as f32;
            for i in 0..24 {
                let a = i as f32 / 24.0 * TAU + f as f32 * 0.4;
                p.set(
                    (28.0 + a.cos() * r) as i32,
                    (30.0 - f as f32 + a.sin() * r * 0.4) as i32,
                    LAMPS + 12,
                );
            }
        }
    }
    v
}

/// The sign of a crate's gift, rising.
fn gift(kind: &str) -> Vec<Picture> {
    let frames = 18;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let lift = 26.0 * t;
            paint(48, 90, |x, y| {
                let (x, y) = (x * (1.0 + 0.0 * t), y + lift);
                let turn = (t * TAU).cos().abs().max(0.25);
                let x = x / turn;
                let r = (x * x + y * y).sqrt();
                let ink = match kind {
                    "PWMONEY" => (r < 9.0).then_some(Dot::Tone(
                        Ramp::Sand,
                        if (r - 7.0).abs() < 1.1 || x.abs() < 1.5 {
                            1.0
                        } else {
                            0.6
                        },
                    )),
                    "PWHEAL" => ((x.abs() < 3.0 && y.abs() < 9.0)
                        || (y.abs() < 3.0 && x.abs() < 9.0))
                        .then_some(Dot::Lamp(6)),
                    "PWARMOR" => (x.abs() < 8.0 - (y - 1.0).max(0.0) * 0.8
                        && (-9.0..11.0).contains(&y))
                    .then_some(Dot::Tone(
                        Ramp::Steel,
                        if x.abs() > 5.5 - (y - 1.0).max(0.0) * 0.8 || y < -6.5 {
                            1.0
                        } else {
                            0.5
                        },
                    )),
                    "PWPOWER" => {
                        let a = y.atan2(x);
                        (r < 5.0 + 5.0 * (a * 4.0).cos().abs().powi(3))
                            .then_some(Dot::Lamp(if r < 4.0 { 1 } else { 3 }))
                    }
                    "PWEYE" => {
                        let lid = 6.5 * (1.0 - (x / 12.0).powi(2));
                        (y.abs() < lid).then_some(if r < 2.4 {
                            Dot::Lamp(11)
                        } else if r < 4.6 {
                            Dot::Lamp(10)
                        } else {
                            Dot::Lamp(0)
                        })
                    }
                    "PWSPEED" => ((0..2).any(|k| {
                        ((x + 6.0 - k as f32 * 8.0) - (7.0 - y.abs())).abs() < 2.6 && y.abs() < 8.0
                    }))
                    .then_some(Dot::Lamp(8)),
                    _ => ((0..3).any(|k| {
                        (y + 5.0 - k as f32 * 5.0 - x.abs() * 0.6).abs() < 1.6 && x.abs() < 8.0
                    }))
                    .then_some(Dot::Lamp(1)),
                };
                if ink.is_some() {
                    return ink.filter(|_| t < 0.8 || (f + y as i32) % 2 == 0);
                }
                // Light streams up beside it.
                let k = (x * 0.31 + 40.0).floor() as i32;
                (noise(k, 1, 3) > 0.7
                    && ((y * 0.05 + t * 3.0 + noise(k, 2, 3) * 9.0).fract()) < 0.25
                    && y > 0.0
                    && t < 0.8
                    && x.abs() < 14.0)
                    .then_some(Dot::Tone(Ramp::Snow, 0.8))
            })
        })
        .collect()
}

/// The frames of an animation.
pub fn frames(name: &str) -> Vec<Picture> {
    match name {
        "BOOMS" => blast(13.0, 11, 3, FLAME),
        "BOOMM" => blast(28.0, 17, 12, FLAME),
        "BOOML" => blast(50.0, 22, 25, FLAME),
        // The Compact's craft go up in cold light, the Choir's in sap.
        "BURSTME" => blast(36.0, 19, 31, Heat(Ramp::Teal, Ramp::Steel, 8)),
        "BURSTVC" => blast(36.0, 19, 44, Heat(Ramp::Grass, Ramp::Violet, 6)),
        "BOOMAIR" => blast(17.0, 12, 37, FLAME),
        "BLAZE" => {
            let mut v = fire(13.0, 24.0, 10, 4);
            v.extend(smoke(14.0, 6, Ramp::Grey, 0.28, 6));
            v
        }
        "PIFF" => chips(Ramp::Sand, 10, 6, 1),
        "PIFF2" => chips(Ramp::Concrete, 13, 6, 9),
        "PIFFC" => chips(Ramp::Teal, 11, 6, 5),
        "PIFFG" => chips(Ramp::Grass, 11, 6, 6),
        "ZAPS" => nova(10.0, 9, 41),
        "ZAPM" => nova(16.0, 11, 47),
        "ZAPL" => nova(34.0, 15, 53),
        "ZAPG" => zap(17.0, 9, Ramp::Leaf, 6, 8),
        "SPLATS" => acid(13.0, 11, 3),
        "SPLATL" => acid(30.0, 18, 14),
        "FLASHO" => flash(12.0, 3, Ramp::Fire, 1, 1),
        "FLASHB" => flash(22.0, 5, Ramp::Fire, 2, 2),
        "FLASHC" => flash(13.0, 3, Ramp::Teal, 8, 1),
        "FLASHX" => flash(20.0, 5, Ramp::Teal, 8, 4),
        "DRIP" => drip(7),
        "FLASHG" => flash(12.0, 3, Ramp::Grass, 6, 1),
        "FIRE1" => fire(7.0, 17.0, 12, 1),
        "FIRE2" => fire(12.0, 28.0, 14, 2),
        "FIRE3" => fire(18.0, 40.0, 16, 3),
        "SMOKE1" => smoke(17.0, 14, Ramp::Grey, 0.38, 2),
        "SGRYSMK1" => smoke(14.0, 12, Ramp::Grey, 0.50, 3),
        "TRAIL" => smoke(10.0, 9, Ramp::Concrete, 0.55, 4),
        "SPLASH1" => splash(11.0, 11, 1),
        "SPLASH2" => splash(20.0, 14, 2),
        "WAKE" => ring(24.0, 11, Ramp::Snow, true, 2.6),
        "ORDER" => {
            // A cross of four darts closing on the point.
            (0..8)
                .map(|f| {
                    let k = 13.0 - f as f32 * 1.4;
                    paint(40, 24, |x, y| {
                        let (u, v) = ((x + 2.0 * y) / 1.6, (2.0 * y - x) / 1.6);
                        let dart = |a: f32, b: f32| {
                            a > k * 0.45 && a < k + 2.0 && b.abs() < (a - k * 0.45) * 0.55 + 0.4
                        };
                        (dart(u, v) || dart(-u, v) || dart(v, u) || dart(-v, u))
                            .then_some(Dot::Lamp(6))
                    })
                })
                .collect()
        }
        "SPARKLE" => (0..9)
            .map(|f| {
                let k = 7.0 * (f as f32 / 8.0 * PI).sin();
                paint(20, 20, |x, y| {
                    ((x.abs() * y.abs() < 0.6 && x.abs() + y.abs() < k) || x * x + y * y < k * 0.4)
                        .then_some(Dot::Lamp(0))
                })
            })
            .collect(),
        "PARACH" => (0..8)
            .map(|f| {
                let a = (f as f32 / 8.0 * TAU).sin() * 0.05;
                let mut m = Model::new();
                m.ball(
                    V(a, -a, 1.15),
                    V(0.52, 0.52, 0.30),
                    HOUSE.with(Pattern::Ribs(0.2)),
                );
                for (x, y) in [(0.4, 0.0), (-0.4, 0.0), (0.0, 0.4), (0.0, -0.4)] {
                    m.rod(
                        V(x + a, y - a, 1.05),
                        V(0.0, 0.0, 0.35),
                        0.012,
                        mat(0.85, 0.85, 0.8),
                    );
                }
                lump(&m, 72, 140, 1.0)
            })
            .collect(),
        "PSYLINK" => (0..12)
            .map(|f| {
                let t = f as f32 / 12.0;
                paint(34, 22, |x, y| {
                    let d = ((x / 13.0).powi(2) + (y / 6.0).powi(2)).sqrt();
                    let a = (y * 2.1).atan2(x) + t * TAU;
                    ((d - 1.0).abs() < 0.17).then(|| {
                        if (a * 3.0).sin() > 0.35 {
                            Dot::Lamp(12)
                        } else {
                            Dot::Tone(Ramp::Violet, 0.55)
                        }
                    })
                })
            })
            .collect(),
        "PSYRING" => ring(38.0, 14, Ramp::Violet, true, 5.0),
        "BURNMAN" | "POPMAN" | "PSYMAN" | "ASHMAN" | "MELTMAN" | "SHOCKED" => death(name),
        "DEBRIS1" => debris(1),
        "DEBRIS2" => debris(2),
        "DEBRIS3" => debris(3),
        "SLAGUP" => dome(74.0, 18, Ramp::Rust, 2),
        "DOMEUP" => dome(108.0, 20, Ramp::Teal, 8),
        "LIFTOFF" => {
            let mut v = blast(44.0, 14, 61, FLAME);
            v.extend(smoke(48.0, 14, Ramp::Concrete, 0.45, 9));
            v
        }
        "NUKEBALL" => (0..10)
            .map(|f| {
                let r = 14.0 + 9.0 * f as f32;
                paint(260, 260, |x, y| {
                    // White inside, cooling outward, with long soft rays.
                    let q = (x * x + y * y).sqrt().max(0.01);
                    let ray = smooth(x / q * 4.0 + 60.0, y / q * 4.0 + 60.0 + 0.1 * f as f32, 5);
                    let d = q / (r * (0.86 + 0.42 * ray));
                    let grain = noise(x as i32 + 500, y as i32 + 500, 6 + f) * 0.16;
                    let v = 1.0 - d + grain;
                    if d >= 1.0 {
                        None
                    } else if v > 0.52 {
                        Some(Dot::Lamp(0))
                    } else if v > 0.36 {
                        Some(Dot::Lamp(1))
                    } else {
                        (v > 0.13 || grain > 0.07).then_some(Dot::Tone(Ramp::Fire, 0.42 + 1.5 * v))
                    }
                })
            })
            .collect(),
        "NUKECLD" => mushroom(34),
        "PSIWARN" => (0..16)
            .map(|f| {
                let t = f as f32 / 16.0;
                paint(84, 60, |x, y| {
                    let d = (x * x + 4.0 * y * y).sqrt();
                    let a = (2.0 * y).atan2(x) + t * TAU / 3.0;
                    let on = ((d - 34.0).abs() < 2.2 && (a * 3.0).sin() > -0.4)
                        || (d - 34.0 * ((t * 2.0).fract())).abs() < 1.5;
                    let cross = d < 11.0 && (x.abs() < 1.2 || y.abs() < 0.8);
                    (on || cross).then_some(Dot::Lamp(12))
                })
            })
            .collect(),
        "CLOUD1" => cloud(81),
        "CLOUD2" => cloud(95),
        "BOLT1" => bolt(7),
        "BOLT2" => bolt(19),
        "BOLTHIT" => zap(34.0, 12, Ramp::Teal, 8, 33),
        "CHORUS1" => chorus(false),
        "CHORUS2" => chorus(true),
        _ => gift(name),
    }
}

/// Every animation's sprite.
pub fn animations() -> Vec<(String, Vec<u8>)> {
    ANIMATIONS
        .iter()
        .map(|(n, _)| (format!("{n}.SHP"), sprite::shp(&frames(n))))
        .collect()
}

/// A projectile seen flying toward +x.
fn missile(name: &str) -> Model {
    let mut m = Model::new();
    let cyan = glow(0.35, 1.0, 0.95);
    match name {
        "PRBOLT" => {
            m.rod(V(-0.26, 0.0, 0.0), V(0.22, 0.0, 0.0), 0.045, cyan);
            m.rod(
                V(-0.10, 0.0, 0.0),
                V(0.26, 0.0, 0.0),
                0.025,
                glow(1.0, 1.0, 1.0),
            );
        }
        "PRDART" => {
            m.cone(
                V(-0.18, 0.0, 0.0),
                V(0.24, 0.0, 0.0),
                0.05,
                0.01,
                mat(0.88, 0.90, 0.92),
            );
            m.slab(
                V(-0.20, -0.12, -0.01),
                V(0.10, 0.24, 0.02),
                mat(0.7, 0.74, 0.8),
            );
            m.ball(V(-0.22, 0.0, 0.0), V(0.06, 0.04, 0.04), cyan);
        }
        "PRROCK" => {
            m.rod(
                V(-0.20, 0.0, 0.0),
                V(0.16, 0.0, 0.0),
                0.055,
                mat(0.42, 0.40, 0.36),
            );
            m.cone(
                V(0.16, 0.0, 0.0),
                V(0.28, 0.0, 0.0),
                0.055,
                0.01,
                mat(0.75, 0.25, 0.12),
            );
            m.slab(V(-0.24, -0.11, -0.015), V(0.10, 0.22, 0.03), DARK);
            m.ball(
                V(-0.27, 0.0, 0.0),
                V(0.09, 0.05, 0.05),
                glow(1.0, 0.72, 0.18),
            );
        }
        "PRBOMB" => {
            m.ball(V(0.0, 0.0, 0.0), V(0.24, 0.12, 0.12), mat(0.28, 0.27, 0.26));
            m.slab(
                V(-0.30, -0.12, -0.02),
                V(0.12, 0.24, 0.04),
                mat(0.60, 0.30, 0.12),
            );
            m.slab(
                V(-0.30, -0.02, -0.12),
                V(0.12, 0.04, 0.24),
                mat(0.60, 0.30, 0.12),
            );
        }
        _ => {
            m.cone(
                V(-0.18, 0.0, 0.0),
                V(0.22, 0.0, 0.0),
                0.035,
                0.004,
                mat(0.80, 0.86, 0.52),
            );
            m.ball(
                V(-0.18, 0.0, 0.0),
                V(0.05, 0.04, 0.04),
                mat(0.35, 0.55, 0.22),
            );
        }
    }
    m
}

/// A ball of something, four frames.
fn blob(r: f32, ramp: Ramp, hot: Option<u8>, seed: i32) -> Vec<Picture> {
    let s = (r * 2.0) as i32 / 2 * 2 + 4;
    (0..4)
        .map(|f| {
            paint(s, s, |x, y| {
                let k = r * (0.85 + 0.15 * smooth(y.atan2(x) + 9.0, f as f32 * 2.0, seed));
                let d = (x * x + y * y).sqrt() / k;
                if d > 1.0 {
                    return None;
                }
                let light = 0.55 + 0.45 * (x * 0.5 - y) / k;
                Some(match hot {
                    Some(l) if d < 0.55 => Dot::Lamp(l),
                    Some(_) => Dot::Tone(ramp, 1.0 - 0.4 * d),
                    None => Dot::Tone(ramp, light),
                })
            })
        })
        .collect()
}

/// A gob of slime in four wobbles: a dark skin, a bright body and a wet
/// highlight.
fn slime(r: f32, seed: i32) -> Vec<Picture> {
    let s = (r * 2.6) as i32 / 2 * 2 + 4;
    (0..4)
        .map(|f| {
            let q = 0.16 * (f as f32 * TAU / 4.0).sin();
            paint(s, s, |x, y| {
                let (u, v) = (x / (1.0 + q), y / (1.0 - q));
                let k = r * (0.86 + 0.20 * smooth(v.atan2(u) + 9.0, f as f32 * 1.7, seed));
                let d = (u * u + v * v).sqrt() / k;
                let shine = ((u + 0.30 * r).powi(2) + (v + 0.35 * r).powi(2)).sqrt() / k;
                (d < 1.0).then_some(if shine < 0.26 {
                    Dot::Lamp(0)
                } else if shine < 0.42 {
                    Dot::Lamp(1)
                } else if d < 0.74 {
                    Dot::Lamp(6)
                } else {
                    Dot::Lamp(7)
                })
            })
        })
        .collect()
}

/// Drops that a gob of slime loses on its way.
fn drip(frames: usize) -> Vec<Picture> {
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            paint(20, 28, |x, y| {
                (0..4).find_map(|i| {
                    let n = |k: i32| noise(i, k, 71);
                    let (cx, cy) = ((n(1) - 0.5) * 9.0, (n(2) - 0.5) * 6.0 + 13.0 * t * t);
                    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                    (d < (1.0 - t) * (1.4 + 1.3 * n(3))).then_some(Dot::Lamp(if d < 0.9 {
                        6
                    } else {
                        7
                    }))
                })
            })
        })
        .collect()
}

/// The projectiles' sprites.
pub fn projectiles() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for (name, turns) in SHOTS {
        let v = if turns {
            // spec: S-0306 (the 32 pictures of a turning projectile, stored counter-clockwise)
            (0..32)
                .map(|f| {
                    let facing = (28 - f + 32) % 32;
                    // Facing 0 is up the screen, 8 to the right.
                    let a = facing as f32 / 32.0 * TAU - 0.75 * PI;
                    lump(&missile(name).yaw(a), 40, 40, 1.0)
                })
                .collect()
        } else {
            match name {
                "PRSHELL" => blob(2.6, Ramp::Fire, Some(1), 1),
                "PRFLAK" => blob(2.2, Ramp::Fire, Some(2), 2),
                "PRBALL" => blob(5.0, Ramp::Grey, None, 3),
                "PRSLAG" => blob(7.0, Ramp::Fire, Some(2), 4),
                "PRFIRE" => blob(8.0, Ramp::Fire, Some(1), 5),
                "PRSPIT" => slime(4.2, 6),
                "PRGLOB" => slime(7.0, 7),
                _ => blob(5.0, Ramp::Leaf, Some(6), 8),
            }
        };
        out.push((format!("{name}.SHP"), sprite::shp(&v)));
    }
    for (name, up) in [("PRFURN", 1.0f32), ("PRFURD", -1.0)] {
        let mut m = Model::new();
        let z = |v: f32| V(0.0, 0.0, v * up);
        m.rod(
            z(-0.9),
            z(0.7),
            0.20,
            mat(0.42, 0.40, 0.37).with(Pattern::Panels(0.3)),
        );
        m.cone(z(0.7), z(1.15), 0.20, 0.03, mat(0.72, 0.24, 0.10));
        m.rod(z(0.35), z(0.5), 0.21, HOUSE);
        for (x, y) in [(0.3, 0.0), (-0.3, 0.0), (0.0, 0.3), (0.0, -0.3)] {
            m.rod(
                V(x, y, -0.95 * up),
                V(x * 0.5, y * 0.5, -0.5 * up),
                0.05,
                DARK,
            );
        }
        m.cone(z(-0.9), z(-1.5), 0.17, 0.02, glow(1.0, 0.72, 0.18));
        out.push((
            format!("{name}.SHP"),
            sprite::shp(&[lump(&m, 72, 150, 1.3)]),
        ));
    }
    out
}
