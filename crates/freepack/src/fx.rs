//! Explosions, flashes, smoke, deaths, special effects and projectiles.
//!
//! An effect is painted from a function that gives each point of a frame a
//! ramp and a brightness, or nothing.

use std::f32::consts::{PI, TAU};

use crate::buildings::limb;
use crate::infantry;
use crate::palette::{self, LAMPS, Ramp};
use crate::rules::{self, SHOTS};

use crate::solid::{HOUSE, Lens, Mat, Model, Pattern, Picture, V, glow, mat, noise, smooth, soft};
use crate::sprite;
use crate::volume::{Puff, look, pick};

mod weapons;

/// A painted point: ramp and brightness from 0 to 1, or a lamp.
#[derive(Clone, Copy)]
enum Dot {
    Tone(Ramp, f32),
    Lamp(u8),
    /// Pure light in the hue of a ramp, from its last dark haze to white.
    Ray(Ramp, f32),
    /// Glowing acid, from a dark green rim to a white-green core.
    Juice(f32),
}

fn index(d: Dot, x: i32, y: i32) -> u8 {
    match d {
        // An ordered screen smooths the steps.
        Dot::Tone(r, v) => r.at((v.clamp(0.0, 1.0) * 15.0 + screen(x, y)) as i32),
        Dot::Lamp(k) => LAMPS + k,
        Dot::Ray(r, v) => {
            let l = |k: u8| LAMPS + k;
            let steps = match r {
                Ramp::Grass => [Ramp::Leaf.at(4), l(13), l(7), l(12), l(6), l(0)],
                Ramp::Fire => [r.at(3), r.at(6), l(3), l(2), l(1), l(0)],
                _ => [r.at(8), r.at(10), l(9), l(9), l(8), l(0)],
            };
            steps[(v * 5.0 + screen(x, y)).clamp(0.0, 5.0) as usize]
        }
        // Sap is a dull green liquid: only its crests are bright.
        Dot::Juice(v) => {
            let s = v * 15.0 + 1.1 * screen(x, y) - 0.4;
            if s > 13.6 {
                Ramp::Snow.at(14)
            } else if s > 11.8 {
                LAMPS + 6
            } else if s > 6.5 {
                Ramp::Grass.at((s + 1.0) as i32)
            } else {
                Ramp::Leaf.at((s + 1.6) as i32)
            }
        }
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

/// The threshold, from 0 to 1, of an ordered screen of four by four dots.
fn screen(x: i32, y: i32) -> f32 {
    const DOTS: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    // Shaken a little, so that it never shows as a grid.
    let dot = f32::from(DOTS[(y & 3) as usize][(x & 3) as usize]) / 16.0;
    (0.55 * dot + 0.45 * noise(x, y, 515)).clamp(0.0, 0.94)
}

/// Two layers of moving noise.
fn wisps(x: f32, y: f32, wave: f32, k: i32) -> f32 {
    0.62 * smooth(x / wave + 90.0, y / wave + 90.0, k)
        + 0.38 * smooth(x / wave * 2.3 + 40.0, y / wave * 2.3 + 40.0, k + 1)
}

/// The colours a blast runs through: its hot ramp and its smoke.
#[derive(Clone, Copy)]
struct Heat(Ramp, Ramp, u8);
const FLAME: Heat = Heat(Ramp::Fire, Ramp::Concrete, 1);
const ION: Heat = Heat(Ramp::Water, Ramp::Steel, 8);
const SAP: Heat = Heat(Ramp::Grass, Ramp::Grey, 6);

/// A blast of a radius in pixels: balls of fire that roll outward, cool from
/// the crown down and rise as smoke, with splinters ahead of them.
fn blast(r: f32, frames: usize, seed: i32, heat: Heat) -> Vec<Picture> {
    // Room for the smoke that rises out of it.
    let size = (r * 4.6) as i32 / 2 * 2 + 8;
    let n = 9 + (r / 4.5) as i32;
    let jets = 4 + (r / 16.0) as i32;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let mut puffs: Vec<Puff> = (0..n)
                .map(|i| {
                    let q = |k: i32| noise(i, k, seed);
                    let late = 0.16 * q(4);
                    let g = ((t - late) / (1.0 - late)).max(0.0);
                    let open = 1.0 - (1.0 - g).powf(5.0);
                    let a = (i as f32 + q(1)) / n as f32 * TAU;
                    // The first is the heart of the fire.
                    let d = if i == 0 { 0.0 } else { 0.22 + 0.55 * q(2) };
                    let (x, y) = (a.cos() * d, a.sin() * d);
                    let rise = (0.25 + 1.15 * q(5)) * g * g;
                    let r0 = if i == 0 { 0.52 } else { 0.24 + 0.20 * q(3) };
                    Puff {
                        at: V(
                            r * (1.15 * x * open + 0.16 * rise),
                            r * (0.62 * y * open + 0.22 - 0.30 * open - rise),
                            r * (0.55 * y * open + 0.2 * q(6)),
                        ),
                        r: r * r0 * (0.62 + 0.55 * open + 0.18 * g),
                        heat: 1.62 - 2.75 * g - 0.55 * rise + 0.20 * y + 0.60 * (q(7) - 0.5),
                    }
                })
                .collect();
            // Jets of fire break out of it and leave its edge ragged.
            for i in 0..jets {
                let q = |k: i32| noise(i, k, seed + 71);
                let a = (i as f32 + 0.8 * q(1)) / jets as f32 * TAU;
                let far = (0.95 + 0.55 * q(2)) * (1.0 - (1.0 - t).powf(4.0));
                for k in 0..4 {
                    let u = 0.45 + 0.18 * k as f32;
                    puffs.push(Puff {
                        at: V(
                            r * a.cos() * far * u,
                            r * (0.66 * a.sin() * far * u - 0.10 - 0.7 * t * t * q(3)),
                            r * 0.4 * a.sin() * far * u,
                        ),
                        r: r * (0.25 - 0.045 * k as f32) * (1.0 - 0.45 * t),
                        heat: 1.45 - 2.6 * t - 0.16 * k as f32,
                    });
                }
            }
            // A skirt of dust runs out over the ground from under it.
            let skirt = 22 + (r / 3.0) as i32;
            for i in 0..if t > 0.05 { skirt } else { 0 } {
                let q = |k: i32| noise(i, k, seed + 133);
                let a = (i as f32 + 0.9 * q(1)) / skirt as f32 * TAU;
                let far = (0.40 + 0.85 * q(2)) * (1.0 - (1.0 - t).powf(3.2));
                puffs.push(Puff {
                    at: V(
                        r * 1.18 * a.cos() * far,
                        r * (0.40 + 0.46 * a.sin() * far - 0.10 * q(3) - 0.22 * t * t),
                        r * 0.6 * a.sin() * far,
                    ),
                    r: r * (0.10 + 0.12 * q(4)) * (1.0 + 0.8 * t),
                    heat: 0.55 - 6.0 * t,
                });
            }
            // It is torn open early and gone before its last frame.
            let thin = 1.12 * ((t - 0.36) / 0.62).max(0.0).powf(1.25);
            let cloud = billow((size, size), &puffs, (heat.1, heat.0), thin, seed + 9);
            let mut p = cloud;
            // It begins as a glare that hides its heart: white in the
            // middle, torn by dust, and gone in a few frames.
            let flare = 1.0 - (f as f32) / (1.0 + 0.16 * frames as f32).min(3.6);
            if flare > 0.0 {
                let glare = paint(size, size, |x, y| {
                    let y = y - r * 0.12;
                    let (d, a) = ((x * x + 1.7 * y * y).sqrt() / r, y.atan2(x));
                    // Broad tongues, no two alike.
                    let c = (a.cos() * 1.7 + 9.0, a.sin() * 1.7 + 9.0);
                    let tongue = smooth(c.0 * 1.6, c.1 * 1.6, seed + 211) - 0.5;
                    let rag = wisps(x, y, 0.14 * r + 1.5, seed + 5) - 0.5;
                    let reach = (0.52 + 0.55 * tongue) * (0.35 + 0.65 * flare);
                    let v = 1.0 - d / reach.max(0.05) + 0.75 * rag;
                    let dot = screen(x.floor() as i32 + 512, y.floor() as i32 + 512);
                    (v > 0.02 + 0.38 * dot).then_some(if v > 0.62 {
                        Dot::Lamp(0)
                    } else {
                        Dot::Tone(heat.0, 0.42 + 0.85 * v)
                    })
                });
                p.paste(&glare, 0, 0);
            }
            // Splinters burn at the tip and trail smoke, and drop as they
            // slow.
            let mid = size as f32 / 2.0;
            for i in 0..if t < 0.70 { 6 + (r / 7.0) as i32 } else { 0 } {
                let q = |k: i32| noise(i, seed, 20 + k);
                let a = (0.04 + 0.92 * q(0)) * PI;
                let at = |u: f32| {
                    let far = r * (0.95 + 0.75 * q(1)) * (1.0 - (1.0 - u).powf(2.2));
                    (
                        mid + a.cos() * far,
                        mid + r * 0.2 - a.sin() * far * 0.85 + r * 1.1 * u * u * q(2),
                    )
                };
                for k in 0..10 {
                    let u = t - 0.012 * k as f32;
                    let (x, y) = at(u.max(0.0));
                    let c = match k {
                        _ if u < 0.04 => continue,
                        0 | 1 => LAMPS + heat.2,
                        2..=4 if t < 0.5 => index(Dot::Tone(heat.0, 0.75), 0, 0),
                        _ => continue,
                    };
                    p.set(x.floor() as i32, y.floor() as i32, c);
                    if k < 2 && r > 24.0 {
                        p.set(x.floor() as i32 + 1, y.floor() as i32, c);
                    }
                }
            }
            // Torn plate tumbles out of it, black against the fire.
            for i in 0..if (0.30..0.80).contains(&t) {
                3 + (r / 14.0) as i32
            } else {
                0
            } {
                let q = |k: i32| noise(i, seed, 50 + k);
                let a = (0.06 + 0.88 * (i as f32 + q(0)) / (3.0 + (r / 14.0).floor())) * PI;
                let far = r * (0.75 + 0.70 * q(1)) * (1.0 - (1.0 - t).powf(1.8));
                let x = mid + a.cos() * far;
                let y = mid - a.sin() * far * 1.15 + r * 1.9 * t * t * (0.6 + 0.5 * q(2));
                let turn = 14.0 * t * (0.6 + q(3)) + 6.0 * q(4);
                let big = 1.0 + r / 34.0 * (0.6 + 0.7 * q(5));
                let (c, z) = (turn.cos(), turn.sin());
                let reach = (big * 1.6) as i32 + 1;
                for j in -reach..=reach {
                    for i in -reach..=reach {
                        let (u, v) = (i as f32 * c + j as f32 * z, j as f32 * c - i as f32 * z);
                        if u.abs() < big * 1.4 && v.abs() < big * (0.35 + 0.5 * turn.sin().abs()) {
                            let tone = if u > big * 0.8 { 9 } else { 2 };
                            p.set(x as i32 + i, y as i32 + j, Ramp::Grey.at(tone));
                        }
                    }
                }
            }

            p
        })
        .collect()
}

/// A muzzle or hit flash: a white heart in a burst of light that thins into
/// loose grains, with sparks ahead of it.
fn flash(r: f32, frames: usize, ramp: Ramp, lamp: u8, seed: i32) -> Vec<Picture> {
    let s = (r * 3.0) as i32 / 2 * 2 + 4;
    let cold = if ramp == Ramp::Water {
        Ramp::Steel
    } else {
        Ramp::Concrete
    };
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            // It leaps out at once, then hollows and tears apart.
            let out = [0.72, 1.0, 1.08, 1.12, 1.16][f.min(4)];
            let mut puffs = vec![Puff {
                at: V(0.0, 0.0, 0.0),
                r: r * (0.44 - 0.32 * t),
                heat: 1.50 - 0.7 * t,
            }];
            for i in 0..8 {
                // Long tongues of fire between short ones.
                let q = |k: i32| noise(i, k, seed + 5);
                let a = (i as f32 + 0.9 * q(1)) / 8.0 * TAU;
                let far = out * (0.42 + 0.62 * q(2) * q(2));
                for k in 0..4 {
                    let u = 0.30 + 0.25 * k as f32;
                    puffs.push(Puff {
                        at: V(
                            r * a.cos() * far * u,
                            r * 0.85 * a.sin() * far * u,
                            r * 0.3 * a.sin() * far * u,
                        ),
                        r: r * (0.24 - 0.045 * k as f32) * (1.0 - 0.72 * t),
                        heat: 1.24 - 0.55 * t - 0.10 * k as f32,
                    });
                }
            }
            let mut p = billow((s, s), &puffs, (cold, ramp), 0.08 + 0.50 * t, seed + 3);
            let mid = s as f32 / 2.0;
            for i in 0..5 {
                let a = (i as f32 + noise(i, seed, 11)) / 5.0 * TAU;
                let far = r * (0.75 + 0.45 * noise(i, seed, 12)) * (0.7 + 0.5 * t);
                for j in 0..3 {
                    let q = far - 1.2 * j as f32;
                    p.set(
                        (mid + a.cos() * q) as i32,
                        (mid + a.sin() * q * 0.8) as i32,
                        LAMPS + if j == 0 { 0 } else { lamp },
                    );
                }
            }
            p
        })
        .collect()
}

/// Dust and chips where a shot strikes.
fn chips((ramp, base, lamp): (Ramp, f32, u8), n: i32, frames: usize, seed: i32) -> Vec<Picture> {
    let frames = frames + 3;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.6) / frames as f32;
            let out = 1.0 - (1.0 - t).powi(3);
            // Dust spurts up in a fan and hangs a moment.
            let heap: Vec<Puff> = (0..13)
                .map(|i| {
                    let q = |k: i32| noise(i, k, seed + 2);
                    let a = (i as f32 + q(4)) / 13.0 * PI;
                    let far = 19.0 * out * (0.15 + 0.85 * q(1));
                    // Tall jets in the middle, a low skirt at the sides.
                    let up = a.sin() * far * (0.9 + 0.7 * q(5));
                    Puff {
                        at: V(a.cos() * far, -1.0 - up + 5.0 * t * t, 6.0 * (q(6) - 0.5)),
                        r: (3.0 + 5.4 * out) * (0.62 + 0.62 * q(3)),
                        // Lit from within while the strike is fresh.
                        heat: 1.45 - 3.6 * t - 0.42 * q(7),
                    }
                })
                .collect();
            let hot = match lamp {
                1 => Ramp::Fire,
                6 => Ramp::Grass,
                _ => Ramp::Water,
            };
            let thin = 0.62 * ((t - 0.50) / 0.50).max(0.0);
            let mut p = glowing((60, 60), &heap, (ramp, hot), base, thin, seed);
            // The strike itself flares for a moment: a ragged jet, thrown up
            // and to one side, white only in its heart.
            let lean = noise(seed, 3, 8) - 0.5;
            let spark = paint(60, 60, |x, y| {
                let up = (-5.0 - y) / 17.0;
                let side = (x - lean * 12.0 * up) / (6.5 + 3.0 * up);
                let curl = wisps(x + 50.0, y + 50.0 + 22.0 * t, 2.8, seed + 15);
                let grain = noise(
                    x.floor() as i32 + 90,
                    y.floor() as i32 + 90,
                    seed + f as i32,
                );
                // Keep a hot centre for the first two frames. The same
                // colour as the chips is easily lost against armour.
                let v =
                    1.52 - side * side - (1.5 * up - 0.35).powi(2) + 1.35 * (curl - 0.5) - 3.0 * t;
                (v > 0.18 + 0.42 * grain).then_some(Dot::Ray(hot, v))
            });
            p.paste(&spark, 0, 0);
            // Sparks fly off in streaks and cool.
            for i in 0..if t < 0.45 { n / 2 } else { 0 } {
                let a = (0.12 + 0.76 * (i as f32 + noise(i, seed, 6)) / (n / 2) as f32) * PI;
                let far = 31.0 * out * (0.55 + 0.45 * noise(i, seed, 7));
                for k in 0..5 {
                    let q = far - k as f32;
                    p.set(
                        (30.0 + a.cos() * q) as i32,
                        (22.0 - a.sin() * q * 0.85 + 10.0 * t * t) as i32,
                        match k {
                            0 => LAMPS,
                            1 | 2 => LAMPS + lamp,
                            _ => index(Dot::Tone(ramp, 0.8), 0, 0),
                        },
                    );
                }
            }
            for i in 0..if t < 0.12 { 0 } else { n } {
                let (a, s) = (noise(i, seed, 1) * PI, 14.0 + 16.0 * noise(i, seed, 2));
                let (x, y) = (
                    30.0 + a.cos() * s * t,
                    29.0 - a.sin() * s * t * 1.7 + 20.0 * t * t,
                );
                if t > 0.85 {
                    continue;
                }
                let lit = index(Dot::Tone(ramp, 1.0 - 0.4 * t), 0, 0);
                let dark = index(Dot::Tone(ramp, 0.35), 0, 0);
                let (x, y) = (x.floor() as i32, y.floor() as i32);
                p.set(x, y, lit);
                p.set(x + 1, y, lit);
                p.set(x, y + 1, dark);
                p.set(x + 1, y + 1, dark);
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
        let (x, y) = (x.floor() as i32, y.floor() as i32);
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

/// Sap that bursts, spreads in a seething pool and eats away in vapour.
fn acid(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let (w, h) = ((r * 2.8) as i32 / 2 * 2 + 4, (r * 3.0) as i32 / 2 * 2 + 4);
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let wide = r * (0.30 + 0.70 * (1.0 - (1.0 - t).powi(4)));
            let dry = ((t - 0.55) / 0.45).max(0.0);
            // Beads of it: middle, radius, and how far they are drawn out.
            let mut beads: Vec<((f32, f32), f32)> = Vec::new();
            // A crown is thrown up and out, each arm a string of beads.
            let arms = 6 + (r / 9.0) as i32;
            for i in 0..arms {
                let q = |k: i32| noise(i, k, seed + 9);
                let a = (i as f32 + 0.7 * q(1)) / arms as f32 * TAU;
                let far = r * (0.60 + 0.50 * q(2));
                let life = 0.42 + 0.26 * q(3);
                for tail in 0..4 {
                    let u = t / life - tail as f32 * 0.075;
                    if !(0.0..1.0).contains(&u) {
                        continue;
                    }
                    let up = r * (1.5 + 1.7 * q(4)) * u * (1.0 - u);
                    beads.push((
                        (a.cos() * far * u, a.sin() * far * 0.5 * u - up),
                        (1.0 + r * (0.046 + 0.050 * q(5))) * (1.0 - 0.20 * tail as f32),
                    ));
                }
            }
            // The first gush stands up in the middle and falls back.
            let gush = 1.0 - t / 0.34;
            if gush > 0.0 {
                let tall = r * 1.05 * (PI * (0.10 + 0.90 * t / 0.34)).sin();
                for k in 0..7 {
                    let u = k as f32 / 6.0;
                    let sway = 0.34 * r * (noise(k, 3, seed) - 0.5) * u;
                    beads.push((
                        (sway, -tall * u),
                        r * (0.20 - 0.11 * u + 0.05 * noise(k, 7, seed)) * (0.45 + 0.55 * gush),
                    ));
                }
            }
            // How high the liquid stands at each point.
            let mut tall = vec![0.0f32; (w * h) as usize];
            let mut wet = vec![0.0f32; (w * h) as usize];
            for (at, high) in tall.iter_mut().enumerate() {
                let x = (at as i32 % w) as f32 + 0.5 - hw;
                let y = (at as i32 / w) as f32 + 0.5 - hh;
                let ragged = wisps(x, y * 2.0, 3.0 + r * 0.16, seed);
                let d = (x * x + 4.0 * y * y).sqrt() / wide;
                let pool = 1.0 - d - 0.70 * (1.0 - ragged) - dry * (0.35 + 0.9 * ragged) + 0.20;
                if pool > 0.0 {
                    // Slow swells run through it, and its rim stands proud.
                    let swell = wisps(x + 7.0 * t, y * 2.0 + 90.0, 4.0 + r * 0.10, seed + 5);
                    let roll = (d * 9.0 - 11.0 * t).sin() * (1.0 - t).max(0.0);
                    *high = (pool * 7.0).min(1.0).sqrt() * (1.0 + r * 0.035)
                        + r * (0.11 * swell + 0.028 * roll);
                    wet[at] = pool;
                }
                // Beads near one another run together.
                let mut sum = 0.0f32;
                for ((bx, by), b) in &beads {
                    let q = ((x - bx).powi(2) + (y - by).powi(2)) / (b * b * 1.9);
                    if q < 1.0 {
                        sum += (1.0 - q).powi(2);
                    }
                }
                if sum > 0.28 {
                    let b = (sum - 0.28).min(1.3).sqrt() * (1.6 + r * 0.10);
                    *high = high.max(b + 1.0);
                    wet[at] = 1.0;
                }
            }
            // Vapour rises off it, thin enough to see through.
            let mut p = paint(w, h, |x, y| {
                let up = -y / (r * 1.25);
                let spread = 1.0 - (x / (wide * (0.75 + 0.35 * up))).powi(2);
                let mist = wisps(x + 6.0 * up, y + r * 1.3 * t, 3.4 + r * 0.10, seed + 6);
                let k = mist + 0.30 * spread - 0.55 * up - 0.45 * (t - 0.55).abs();
                ((0.0..1.0).contains(&up)
                    && spread > 0.0
                    && k > 0.50 + 0.16 * screen(x.floor() as i32 + 512, y.floor() as i32 + 512))
                .then_some(Dot::Tone(Ramp::Grey, 0.26 + 0.45 * k))
            });
            let sun = V(0.50, -0.62, 0.60).unit();
            let mut inks: Vec<u8> = (0..16).map(|k| Ramp::Grass.at(k)).collect();
            inks.extend((0..16).map(|k| Ramp::Leaf.at(k)));
            inks.extend([6, 7, 12, 13].map(|k| LAMPS + k));
            inks.push(Ramp::Snow.at(14));
            for y in 0..h {
                for x in 0..w {
                    let get = |i: i32, j: i32| {
                        let inside = (0..w).contains(&i) && (0..h).contains(&j);
                        if inside {
                            tall[(j * w + i) as usize]
                        } else {
                            0.0
                        }
                    };
                    let (high, deep) = (get(x, y), wet[(y * w + x) as usize]);
                    // It soaks away into the ground at its rim.
                    // and where it is thin one sees through it.
                    if high <= 0.0 || deep < 0.02 + 0.10 * screen(x + 512, y + 512) {
                        continue;
                    }
                    let n = V(
                        get(x - 1, y) - get(x + 1, y),
                        get(x, y - 1) - get(x, y + 1),
                        1.5,
                    )
                    .unit();
                    let lit = n.dot(sun).max(0.0);
                    let glint = ((n.dot(sun) - 0.90) / 0.10).clamp(0.0, 1.0);
                    // It glows from within where it is deep.
                    let v = 0.24 + 0.44 * lit + 0.12 * deep.min(1.0) + 0.36 * glint - 0.12 * dry;
                    let v = (v + 0.05 * (screen(x, y) - 0.5)).clamp(0.0, 1.0);
                    let c = if v < 0.80 {
                        let k = v / 0.80;
                        [0.08 + 0.32 * k, 0.13 + 0.52 * k, 0.03 + 0.08 * k]
                    } else {
                        let k = (v - 0.80) / 0.20;
                        [0.47 + 0.43 * k, 0.74 + 0.22 * k, 0.15 + 0.62 * k]
                    };
                    p.set(x, y, pick(&inks, c));
                }
            }
            p
        })
        .collect()
}

/// Drops of water thrown out.
fn splat(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    let s = (r * 2.8) as i32 / 2 * 2 + 4;
    let n = 22 + (r * 1.2) as i32;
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
                    let rad = (r * (0.05 + 0.10 * noise(i, seed, 4)) * (1.0 - 0.6 * t)).max(0.7);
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
            let p = &flames[f];
            on.paste(
                p,
                x.floor() as i32 - p.w / 2,
                y.floor() as i32 + 4 - p.h / 2,
            );
        }
    }
    out
}

/// The smoke over [`blaze`], in one of the two layers of [`plume`].
pub fn reek(
    (w, h): (i32, i32),
    at: &[(f32, f32)],
    frames: usize,
    seed: i32,
    veil: bool,
) -> Vec<Picture> {
    (0..frames)
        .map(|f| {
            let mut on = Picture::new(w, h);
            for (k, &(x, y)) in at.iter().enumerate() {
                let big = 1.0 - 0.25 * (k % 3) as f32;
                let t = f as f32 / frames as f32;
                let top = (x, y - 10.0 * big);
                plume(&mut on, top, 0.98 * big, t, seed + k as i32, "FIRE", veil);
            }
            on
        })
        .collect()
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
                // Several tongues, each with a will of its own.
                let one = |s: f32| wisps(x, 0.55 * (y + s * h), 3.0 + w * 0.10, seed);
                let n = one(t) * (1.0 - t) + one(t - 1.0) * t;
                let sway = (up * 4.0 + t * TAU).sin() * 0.10 * up;
                let side = (x / w - sway).abs() / (1.0 - 0.75 * up.max(0.0)).max(0.1);
                // The foot is round, as on uneven ground.
                let foot = ((0.14 - up) / 0.19).max(0.0).powi(2) * (0.35 + 1.4 * side);
                let v = 1.15 - side * 1.30 - up * 0.90 + (n - 0.5) * 2.4 - foot;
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
    let size = (r * 3.0) as i32 / 2 * 2 + 4;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            // Breaths that rise one after the other, widen and tear.
            let puffs: Vec<Puff> = (0..14)
                .filter_map(|i| {
                    let q = |k: i32| noise(i, k, seed + 3);
                    let late = 0.45 * i as f32 / 14.0;
                    let g = (t - late) / (1.0 - late);
                    (g >= 0.0).then(|| Puff {
                        at: V(
                            r * ((0.35 + 1.05 * g) * (q(1) - 0.5) + 0.55 * g * g),
                            r * (0.95 + 0.2 * (q(2) - 0.5) - 1.95 * g * (0.55 + 0.45 * q(4))),
                            r * 0.5 * (q(5) - 0.5),
                        ),
                        r: r * (0.17 + 0.30 * g.sqrt()) * (0.7 + 0.6 * q(3)),
                        // Each breath is born in fire and cools at once.
                        heat: 0.95 - 5.5 * g,
                    })
                })
                .collect();
            let thin = 0.75 * ((t - 0.50) / 0.50).max(0.0);
            veil((size, size + 8), &puffs, ramp, base, thin, seed)
        })
        .collect()
}

/// Puffs of smoke or dust whose middle tone is `base`.
fn veil(size: (i32, i32), puffs: &[Puff], ramp: Ramp, base: f32, thin: f32, seed: i32) -> Picture {
    glowing(size, puffs, (ramp, Ramp::Fire), base, thin, seed)
}

/// The same, burning in the second of the ramps where the puffs are hot.
fn glowing(
    size: (i32, i32),
    puffs: &[Puff],
    (ramp, hot): (Ramp, Ramp),
    base: f32,
    thin: f32,
    seed: i32,
) -> Picture {
    let mut p = billow(size, puffs, (ramp, hot), thin, seed);
    let first = ramp.at(0);
    for c in &mut p.px {
        if hot != ramp && (first..first + 16).contains(c) {
            let v = f32::from(*c - first) - 6.5;
            *c = ramp.at((base * 15.0 + 1.25 * v) as i32);
        }
    }
    p
}

/// Draws what rises from a building's vent at time `t` of an endless loop
/// from 0 to 1: smoke for the Combine, steam for the Compact, green vapour
/// for the Choir.
///
/// The game draws it in two layers that the ground shows through: a dense
/// core, and a wide thin `veil` about it.
pub fn plume(
    on: &mut Picture,
    (x, y): (f32, f32),
    strength: f32,
    t: f32,
    seed: i32,
    side: &str,
    veil: bool,
) {
    let (ramp, base, rise) = if side == "KI" {
        (Ramp::Grey, 0.40, 66.0)
    } else if side == "FIRE" {
        (Ramp::Grey, 0.30, 50.0)
    } else if side == "VC" {
        (Ramp::Grass, 0.54, 56.0)
    } else {
        // The Compact's works give off clean, cold vapour.
        (Ramp::Snow, 0.60, 56.0)
    };
    // Puffs that melt into one trail, widening and thinning as it drifts off.
    const PUFFS: i32 = 13;
    let puffs: Vec<(f32, f32, f32, f32)> = (0..PUFFS)
        .map(|i| {
            let a = (t + i as f32 / PUFFS as f32).fract();
            let side = (noise(i, 7, seed) - 0.5) * (2.0 + 9.0 * a);
            (
                x + strength * (24.0 * a * a + side),
                y - rise * strength * a,
                strength
                    * (3.0 + 15.0 * a.powf(0.8))
                    * (0.75 + 0.5 * noise(i, 8, seed))
                    * if veil { 1.25 } else { 0.95 },
                a,
            )
        })
        .collect();
    let reach = ((rise + 32.0) * strength) as i32 + 8;
    let wide = (34.0 * strength) as i32 + 8;
    for py in y.floor() as i32 - reach..=y.floor() as i32 + 12 {
        for px in x.floor() as i32 - wide..=x.floor() as i32 + 2 * wide + 12 {
            let (mut all, mut lit, mut age) = (0.0f32, 0.0f32, 0.0f32);
            // The trail winds more the higher it is.
            let climb = (py as f32 - y) / (rise * strength) + t;
            let high = ((y - py as f32) / (rise * strength)).clamp(0.0, 1.2);
            let sway = 26.0 * strength * high * (noise_loop(40.0, climb * 4.0, 4, seed + 2) - 0.5);
            for &(cx, cy, r, a) in &puffs {
                let (dx, dy) = (px as f32 + 0.5 - cx - sway, py as f32 + 0.5 - cy);
                let d = 1.0 - (dx * dx + dy * dy) / (r * r);
                if d > 0.0 {
                    // The youngest are dense, the oldest a haze.
                    let k = d * (1.10 - a).powf(1.3);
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
            let ragged = 0.6 * noise_loop((px as f32 - x) / 5.0 + 30.0, climb * 9.0, 9, seed)
                + 0.4 * noise_loop((px as f32 - x) / 2.4 + 30.0, climb * 18.0, 18, seed + 1);
            // It thins in an even screen toward its rim and its end.
            let grain =
                0.35 * noise(px + 300, py + 300, seed + 9) + 0.65 * screen(px + 512, py + 512);
            // Whole billows part from it near its end.
            let billow = noise_loop((px as f32 - x) / 9.0 + 30.0, climb * 6.0, 6, seed + 3);
            let torn = 0.9 * age * age * (billow - 0.30).max(0.0);
            let least = if veil {
                torn + 0.05 + (0.10 + 0.45 * age) * (0.75 * ragged + 0.25 * grain)
            } else {
                torn + 0.12 + (0.28 + 1.0 * age) * (0.80 * ragged + 0.30 * grain)
            };
            if all < least {
                continue;
            }
            let light =
                base + 0.12 * age + 0.42 * lit + 0.34 * (ragged - 0.5) + 0.05 * (grain - 0.5);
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

/// A discharge: a knot of glowing gas that swells, tears open and leaves
/// thin smoke, with sparks thrown out of it and arcs over the ground.
fn plasma(r: f32, frames: usize, (hot, cold, lamp): (Ramp, Ramp, u8), seed: i32) -> Vec<Picture> {
    let size = (r * 3.6) as i32 / 2 * 2 + 8;
    let n = 7 + (r / 6.0) as i32;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.4) / frames as f32;
            let open = 1.0 - (1.0 - t).powf(4.0);
            let mut puffs = vec![Puff {
                at: V(0.0, 0.0, 0.0),
                r: r * (0.36 + 0.20 * open) * (1.0 - 0.72 * t),
                heat: 2.3 - 0.9 * t,
            }];
            // Tongues of it lash out to all sides.
            for i in 0..n {
                let q = |k: i32| noise(i, k, seed);
                let a = (i as f32 + 0.9 * q(1)) / n as f32 * TAU;
                let far = (0.50 + 0.85 * q(2)) * open;
                for k in 0..3 {
                    let u = 0.42 + 0.29 * k as f32;
                    puffs.push(Puff {
                        at: V(
                            r * a.cos() * far * u,
                            r * (0.66 * a.sin() * far * u - 0.42 * t * t),
                            r * 0.6 * a.sin() * far * u,
                        ),
                        r: r * (0.24 - 0.068 * k as f32) * (1.0 - 0.62 * t),
                        heat: 1.55 - 1.30 * t - 0.20 * k as f32 + 0.30 * (q(3) - 0.5),
                    });
                }
            }
            // Smoke that is only lit by it hangs about the whole.
            for i in 0..5 {
                let q = |k: i32| noise(i, k, seed + 9);
                let a = (i as f32 + q(1)) / 5.0 * TAU;
                let far = r * (0.40 + 0.40 * q(2)) * open;
                puffs.push(Puff {
                    at: V(a.cos() * far, 0.66 * a.sin() * far - 0.3 * r * t, -0.2 * r),
                    r: r * (0.16 + 0.12 * q(3)) * (0.6 + 0.6 * t),
                    heat: 0.46 - 0.9 * t,
                });
            }
            let thin = 0.08 + 0.80 * t * t;
            let mut p = billow((size, size), &puffs, (cold, hot), thin, seed + 5);
            let mid = size as f32 / 2.0;
            for i in 0..n {
                // Sparks fly out and fall.
                let q = |k: i32| noise(i, k, seed + 40);
                if t > 0.45 + 0.4 * q(4) {
                    continue;
                }
                let a = (i as f32 + 0.8 * q(1)) / n as f32 * TAU;
                for k in 0..3 {
                    let u = t - 0.022 * k as f32;
                    if u < 0.10 {
                        continue;
                    }
                    let far = r * (0.6 + 0.7 * q(2)) * (1.0 - (1.0 - u).powi(2));
                    let drop = r * 0.8 * u * u * (0.5 + q(3));
                    if far < 0.55 * r {
                        continue;
                    }

                    let c = [LAMPS, LAMPS + lamp, hot.at(8)][k];
                    p.set(
                        (mid + a.cos() * far) as i32,
                        (mid + a.sin() * 0.7 * far + drop) as i32,
                        c,
                    );
                }
            }
            for i in 0..(4.0 * (1.0 - 1.5 * t)).ceil().max(0.0) as i32 {
                let a = noise(i, f as i32, seed + 3) * TAU;
                let far = r * (0.70 + 0.55 * noise(i, f as i32, seed + 4));
                crook(
                    &mut p,
                    (mid + a.cos() * 0.3 * r, mid + a.sin() * 0.2 * r),
                    (mid + a.cos() * far, mid + a.sin() * far * 0.65),
                    r * 0.4,
                    seed + i + f as i32 * 7,
                    lamp,
                    None,
                );
            }
            p
        })
        .collect()
}

/// A ship leaves one of these at each of a series of points along its
/// course. The overlapping crests form a wake along either side. Each
/// crest spreads out into quiet water as the froth at its centre sinks.
fn foam(r: f32, frames: usize) -> Vec<Picture> {
    let (w, h) = ((r * 2.6) as i32 / 2 * 2, (r * 1.4) as i32 / 2 * 2);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let k = r * (0.39 + 0.72 * t.sqrt());
            paint(w, h, |x, y| {
                // In the map projection a circle is twice as wide as high.
                let d = (x * x + 4.0 * y * y).sqrt();
                let swell = smooth(x / 7.5 + 60.0, y / 3.8 + 60.0, 17);
                let chop = smooth(x / 3.1 + 20.0 + t, y / 1.6 + 30.0, 18);
                let fold = d - k + 3.2 * (swell - 0.5) + 1.4 * (chop - 0.5);
                // Only fragments of the ripple catch the sky. A full ring
                // would leave a chain of circles behind a fast launch.
                let crest = (1.0 - fold.abs() / 1.91).max(0.0);
                let breaks = (5.0 * (0.67 * swell + 0.33 * chop - 0.36 - 0.08 * t)).clamp(0.0, 1.0);
                let lip = crest * breaks * (0.64 + 0.32 * swell - 0.18 * t);
                let froth = (0.48 * swell + 0.52 * chop - 0.27 - 0.29 * t - 0.35 * (d / k).powi(2))
                    .max(0.0);
                let light = lip.max(froth * 1.48);
                (light > 0.10 + 0.10 * t)
                    .then_some(Dot::Tone(Ramp::Water, 0.43 + 0.53 * light - 0.09 * t))
            })
        })
        .collect()
}

/// Water thrown up.
fn splash(r: f32, frames: usize, seed: i32) -> Vec<Picture> {
    // The column of foam reaches higher than the surrounding ripples.
    let w = (r * 3.0) as i32 / 2 * 2;
    let h = (r * 2.0).ceil() as i32 * 2;
    let drops = splat(r, frames, seed);
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            // The column stands up in lumps of foam and falls back.
            let tall = r * 1.75 * (t * PI).sin().max(0.05);
            let heap: Vec<Puff> = (0..16)
                .map(|i| {
                    let q = |k: i32| noise(i, k, seed + 5);
                    let k = (i as f32 + q(1)) / 16.0;
                    let out = r * (0.14 + 0.34 * t) * (1.0 - 0.75 * k);
                    let a = i as f32 * 2.4;
                    let at = stand(a.cos() * out, a.sin() * out, k * tall);
                    Puff {
                        at,
                        r: (r * (0.36 - 0.18 * k) * (0.8 + 0.4 * q(2))).max(1.8),
                        heat: -1.0,
                    }
                })
                .collect();
            let foam = billow(
                (w, h),
                &heap,
                (Ramp::Snow, Ramp::Snow),
                ((t - 0.5) * 2.0).max(0.0),
                seed,
            );
            let mut p = paint(w, h, |x, y| {
                let d = (x * x + 4.0 * y * y).sqrt();
                let e = 1.0 - (d - r * (0.4 + 0.9 * t)).abs() / (2.6 * (1.0 - t) + 0.4);
                let grain = noise(
                    x.floor() as i32 + 300,
                    y.floor() as i32 + 300,
                    seed + f as i32,
                );
                (e > (0.25 + 0.6 * t) * grain)
                    .then_some(Dot::Tone(Ramp::Water, 0.72 + 0.26 * e - 0.3 * t))
            });
            p.paste(&foam, 0, 0);
            let o = &drops[f];
            for y in 0..o.h {
                for x in 0..o.w {
                    let c = o.get(x, y);
                    if c != 0 {
                        p.set(
                            x + (w - o.w) / 2,
                            y + (h - o.h) / 2,
                            c.max(Ramp::Water.at(10)),
                        );
                    }
                }
            }
            p
        })
        .collect()
}

/// A shield closing over the ground: half a ball of flat facets. Each takes
/// the light its own way and lets the ground through accordingly; the
/// Compact's are cut like glass, the Combine's are riveted plates.
fn dome(r: f32, frames: usize, ramp: Ramp, lamp: u8) -> Vec<Picture> {
    let (w, h) = ((r * 2.0) as i32 / 2 * 2 + 8, (r * 2.0) as i32 / 2 * 2 + 8);
    let sun = V(-0.45, 0.35, 0.82).unit();
    let facets: Vec<V> = (0..150)
        .map(|i| {
            let z = 1.0 - 2.0 * (i as f32 + 0.5) / 150.0;
            let a = i as f32 * 2.399_963;
            let q = (1.0 - z * z).sqrt();
            V(q * a.cos(), q * a.sin(), z)
        })
        .collect();
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let (grow, thin) = ((t * 2.2).min(1.0), ((t - 0.6) * 2.5).max(0.0));
            let k = (r * (1.0 - (1.0 - grow).powi(2))).max(1.0);
            paint(w, h, |x, y| {
                let (a, b) = (x / k, -y / k);
                let near = 1.0 - a * a - b * b;
                if near < 0.0 {
                    return None;
                }
                // The point of the ball that the viewer sees here.
                let deep = near.sqrt();
                let p = V(a, 0.87 * deep - 0.5 * b, 0.5 * deep + 0.87 * b);
                if p.2 < 0.0 {
                    return None;
                }
                let (n, seam) = if ramp == Ramp::Rust {
                    let row = p.2.asin() / (0.5 * PI) * 5.0;
                    let round = (row.floor() + 0.5) / 5.0 * 0.5 * PI;
                    let count = (16.0 * round.cos()).round().max(3.0);
                    let col = (p.1.atan2(p.0) / TAU + 0.5) * count + 0.5 * (row.floor() % 2.0);
                    let turn =
                        ((col.floor() + 0.5 - 0.5 * (row.floor() % 2.0)) / count - 0.5) * TAU;
                    let n = V(
                        round.cos() * turn.cos(),
                        round.cos() * turn.sin(),
                        round.sin(),
                    );
                    let side = (col.fract() - 0.5).abs() * round.cos() * TAU / count;
                    let edge = (0.5 * round.cos() * TAU / count - side)
                        .min((0.5 - (row.fract() - 0.5).abs()) * 0.1 * PI);
                    (n, edge)
                } else {
                    let (mut one, mut two) = ((f32::MIN, V(0.0, 0.0, 1.0)), f32::MIN);
                    for &q in &facets {
                        let d = q.dot(p);
                        if d > one.0 {
                            two = one.0;
                            one = (d, q);
                        } else if d > two {
                            two = d;
                        }
                    }
                    (one.1, 3.2 * (one.0 - two))
                };
                let rim = (1.0 - deep).powi(2);
                // A wave of light climbs the shield as it closes and sinks.
                let wave = (-((p.2 - 1.6 * t) / 0.20).powi(2)).exp();
                let foot = (-(p.2 / 0.07).powi(2)).exp();
                let pulse = noise((n.0 * 50.0) as i32, (n.1 * 50.0) as i32, 5 + (f / 3) as i32);
                let light = n.dot(sun).max(0.0);
                let gleam = light.powi(10);
                // It is torn into rags, not worn into dots.
                let haze = wisps(x, y - 3.0 * f as f32, 0.16 * r, 61);
                if thin > 0.0 && haze < 0.12 + 0.80 * thin {
                    return None;
                }
                // The joints glow unevenly, brightest where the wave passes.
                let lines = (1.0 - seam * k / 1.9).max(0.0) * (0.25 + 0.9 * haze) * (0.35 + wave);
                let slag = ramp == Ramp::Rust;
                let v = 0.10
                    + 0.26 * light
                    + 0.50 * gleam
                    + 0.62 * rim
                    + 0.30 * wave
                    + 0.35 * foot
                    + 0.10 * (pulse - 0.5)
                    + 0.55 * (haze - 0.5);
                let hot = lines + 0.45 * wave * haze + 0.3 * foot;
                // One sees through it but for its rim, its joints and where
                // the light lies: every other dot, or one in four, is glass.
                let body = (1.5 * rim)
                    .max(1.3 * lines)
                    .max(0.8 * wave)
                    .max(0.9 * foot)
                    .max(1.2 * gleam);
                let (i, j) = ((x + 4096.0) as i32, (y + 4096.0) as i32);
                let shown = match body {
                    b if b > 0.62 => true,
                    b if b > 0.26 => (i + j) % 2 == 0,
                    _ => i % 2 == 0 && j % 2 == 0,
                };
                if !shown {
                    return None;
                }
                if slag && hot > 0.42 {
                    return Some(Dot::Ray(Ramp::Fire, 0.9 * hot - 0.10));
                }
                let over = v + lines - 1.08;
                if over > 0.0 {
                    return Some(if over > 0.50 {
                        Dot::Lamp(lamp)
                    } else if slag {
                        Dot::Tone(Ramp::Fire, 0.70 + 0.6 * over)
                    } else {
                        // Bright glass, not yet pure light.
                        Dot::Tone(Ramp::Steel, 0.80 + 0.5 * over)
                    });
                }
                Some(Dot::Tone(ramp, v + 0.55 * lines))
            })
        })
        .collect()
}

/// Renders heaped puffs as one body of gas in the colours of its smoke and
/// its fire. `thin` runs from 0, whole, to 1, gone.
fn billow(
    (w, h): (i32, i32),
    puffs: &[Puff],
    (cold, hot): (Ramp, Ramp),
    thin: f32,
    seed: i32,
) -> Picture {
    let lamp = match hot {
        Ramp::Fire => 1,
        Ramp::Grass => 6,
        _ => 8,
    };
    let mut inks: Vec<u8> = (0..16).map(|k| hot.at(k)).collect();
    inks.extend((3..15).map(|k| cold.at(k)));
    if hot == Ramp::Fire {
        inks.extend((2..14).map(|k| Ramp::Rust.at(k)));
        inks.extend([LAMPS + 2, LAMPS + 3]);
    }
    if hot == Ramp::Grass {
        inks.extend([LAMPS + 7, LAMPS + 12, LAMPS + 13]);
    }
    if hot == Ramp::Water {
        inks.push(LAMPS + 9);
    }
    inks.extend([LAMPS, LAMPS + lamp]);
    let mut p = Picture::new(w, h);
    let sights = look((w, h), puffs, thin, seed);
    for (i, s) in sights.iter().enumerate() {
        let (x, y) = (i as i32 % w, i as i32 / w);
        let dot = screen(x, y) - 0.47;
        // Its rim is ragged but whole: no loose dots about it.
        if s.cover < 0.46 + 0.50 * dot {
            continue;
        }
        let tone = (0.02 + 0.74 * s.light.powf(1.25)).clamp(0.0, 1.0);
        let c = if s.fire < 0.06 {
            cold.at((tone * 15.0 + 0.5 + 0.7 * dot) as i32)
        } else {
            // From dull red through the ramp to white heat.
            // Glowing gas is thin at its rim, and so dimmer there.
            let rim = match hot {
                Ramp::Fire => 1.0,
                _ => 0.45 + 0.55 * ((s.cover - 0.45) / 0.50).clamp(0.0, 1.0),
            };
            // Each lobe of fire is a body: white hot above, dull red below.
            // A charge glows through and through, with no shaded side.
            let body = match hot {
                Ramp::Fire => (0.62 + 0.60 * s.form).min(1.06),
                _ => (0.86 + 0.22 * s.form).min(1.06),
            };
            let t = s.heat * rim * body + 0.05 * dot;
            let bright = match hot {
                Ramp::Grass => {
                    let k = (1.3 * t).clamp(0.0, 1.0);
                    [0.08 + 0.47 * k * k, 0.24 + 0.72 * k, 0.07 + 0.23 * k]
                }
                Ramp::Water => {
                    let k = (1.3 * t).clamp(0.0, 1.0);
                    // Deep blue for most of the way, cyan only near the heart.
                    let deep = palette::shade(Ramp::Water, 0.42 + 0.62 * k);
                    let cyan = [0.10 + 0.40 * k, 0.86, 0.95];
                    let near = ((k - 0.40) / 0.45).clamp(0.0, 1.0);
                    [0, 1, 2].map(|i| deep[i] + (cyan[i] - deep[i]) * near)
                }
                _ => palette::shade(hot, 0.06 + 1.20 * t),
            };
            let white = ((t - 0.80) / 0.20).clamp(0.0, 1.0);
            let smoke = palette::shade(cold, tone);
            let rough = 0.10;
            let c = [0, 1, 2].map(|k| {
                let f = bright[k] + (1.0 - bright[k]) * white;
                (smoke[k] + (f - smoke[k]) * s.fire) * (1.0 + rough * dot)
            });
            pick(&inks, c)
        };
        p.set(x, y, c);
    }
    p
}

/// Where a point in space stands on the canvas: x to the right, y toward
/// the viewer, z up.
fn stand(x: f32, y: f32, z: f32) -> V {
    V(x, 0.5 * y - 0.87 * z, 0.87 * y + 0.5 * z)
}

/// The cloud of the greatest blast: a rolling cap on a boiling stem over a
/// skirt of dust.
fn mushroom(frames: usize) -> Vec<Picture> {
    (0..frames)
        .map(|f| {
            let t = f as f32 / (frames - 1) as f32;
            let up = 1.0 - (1.0 - t).powf(2.2);
            // Keep the foot at the actual point of detonation throughout
            // the transition from the fireball to the rising cloud.
            let (w, h) = (304, 512);
            let tall = 34.0 + 150.0 * up;
            let wide = 26.0 + 58.0 * up;
            let cool = (t * 1.55).min(1.0);
            let mut puffs = Vec::new();
            let mut add = |x: f32, y: f32, z: f32, r: f32, heat: f32| {
                puffs.push(Puff {
                    at: stand(x, y, z),
                    r,
                    heat,
                });
            };
            // The cap turns inside out: up through the middle, out over the
            // crown and down around the rim.
            for ring in 0..3 {
                for i in 0..13 {
                    let q = |k: i32| noise(i + 20 * ring, k, 90);
                    let a = (i as f32 + 0.7 * q(1)) / 13.0 * TAU;
                    let b = (ring as f32 + 0.6 * q(2)) / 3.0 * TAU - 5.0 * t;
                    let tube = 0.46 * wide;
                    let out = 0.62 * wide + tube * b.cos();
                    let z = tall + tube * 0.80 * b.sin();
                    let r = wide * (0.24 + 0.14 * q(3));
                    // Its under side is still alight.
                    let heat = 1.16 - 0.92 * cool - 0.34 * b.sin() + 0.25 * (q(4) - 0.5);
                    add(a.cos() * out, a.sin() * out, z, r, heat);
                }
            }
            for i in 0..7 {
                let q = |k: i32| noise(i, k, 91);
                let a = i as f32 / 7.0 * TAU;
                let out = wide * 0.36 * q(1);
                add(
                    a.cos() * out,
                    a.sin() * out,
                    tall + wide * (0.34 + 0.12 * q(2)),
                    wide * (0.34 + 0.10 * q(3)),
                    1.05 - 1.15 * cool,
                );
            }
            // The stem is drawn up in twisting lumps.
            for i in 0..34 {
                let q = |k: i32| noise(i, k, 92);
                let k = ((i as f32 + q(1)) / 34.0 + 0.9 * t).fract();
                let a = i as f32 * 2.4 + 3.0 * t;
                let neck = 1.15 + 1.5 * (1.0 - k).powi(3) + 0.7 * k.powi(4);
                let out = (6.0 + 8.0 * up) * neck * 0.8;
                add(
                    a.cos() * out,
                    a.sin() * out,
                    k * tall,
                    (9.0 + 11.0 * up) * (0.80 + 0.45 * q(2)) * neck.sqrt(),
                    1.12 - 0.85 * cool - 0.10 * (1.0 - k) + 0.25 * (q(3) - 0.5),
                );
            }
            // Dust runs out along the ground.
            for i in 0..60 {
                let q = |k: i32| noise(i, k, 93);
                let a = i as f32 * 2.4 + 0.5 * q(1);
                let out = (18.0 + 92.0 * up) * ((i as f32 + 0.5) / 60.0).powf(0.62);
                add(
                    a.cos() * out,
                    a.sin() * out,
                    2.0 + 5.0 * up * q(3) + 16.0 * up * (1.0 - out / 110.0).max(0.0),
                    (12.0 + 13.0 * up) * (0.65 + 0.5 * q(4)),
                    0.80 - 1.6 * cool,
                );
            }
            let thin = 1.1 * ((t - 0.61) / 0.39).max(0.0).powi(2);
            let mut p = billow((w, h), &puffs, (Ramp::Concrete, Ramp::Fire), thin, 71);
            if t < 0.09 {
                // The first light shines past everything.
                let glare = paint(w, h, |x, y| {
                    let d = (x * x + 2.6 * (y + 6.0).powi(2)).sqrt();
                    let a = (y + 6.0).atan2(x);
                    let ray = 0.35 * smooth(a * 5.0 + 40.0, 3.0, 5);
                    let v = 1.0 - d / (97.0 + 66.0 * ray + 200.0 * t);
                    let (i, j) = (x.floor() as i32 + 400, y.floor() as i32 + 400);
                    let grain = 0.35 + 0.15 * screen(i, j);
                    if v > 0.62 - 1.5 * t {
                        (t < 0.10).then_some(Dot::Lamp(0))
                    } else {
                        (v > 0.5 * grain).then_some(Dot::Tone(Ramp::Fire, 0.45 + 0.9 * v))
                    }
                });
                let mut both = glare;
                if t > 0.08 {
                    both.paste(&p, 0, 0);
                }
                p = both;
            }
            p
        })
        .collect()
}

/// A storm cloud lit from within.
fn cloud(seed: i32) -> Vec<Picture> {
    let frames = 24;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let on = (t * 4.0).min(1.0) * ((1.0 - t) * 4.0).min(1.0);
            let spark = noise(f, seed, 8) > 0.62;
            let from = (60.0 * (noise(f, seed, 9) - 0.5), 4.0);
            // A towering heap over a flat base, slowly turning over.
            let mut puffs: Vec<Puff> = (0..46)
                .map(|i| {
                    let q = |k: i32| noise(i, k, seed + 3);
                    let a = i as f32 * 2.4;
                    let out = ((i as f32 + 0.5) / 46.0).sqrt();
                    let x = 88.0 * out * a.cos() + 5.0 * (TAU * t + q(1) * TAU).sin();
                    let y = 60.0 * out * a.sin();
                    let heap = (1.0 - out * out) * (0.45 + 0.55 * q(2));
                    let z = 4.0 + 62.0 * heap;
                    let r = 11.0 + 17.0 * q(3) + 6.0 * (1.0 - out);
                    let at = stand(x, y, z);
                    let d = ((at.0 - from.0).powi(2) + (at.1 - from.1).powi(2)).sqrt();
                    Puff {
                        at: V(at.0, at.1 + 18.0, at.2),
                        r: r * (0.85 + 0.15 * on),
                        // Lit from within: brightest at the heart, fading out.
                        heat: if spark { 1.02 - d / 62.0 } else { -1.0 },
                    }
                })
                .collect();
            // Rags of scud trail about it, lower and thinner.
            for i in 0..26 {
                let q = |k: i32| noise(i, k, seed + 4);
                let a = i as f32 * 2.4 + 0.5 * (TAU * t + q(1) * TAU).sin();
                let out = 0.92 + 0.30 * q(2);
                let at = stand(92.0 * out * a.cos(), 62.0 * out * a.sin(), 2.0 + 8.0 * q(3));
                puffs.push(Puff {
                    at: V(at.0, at.1 + 18.0, at.2),
                    r: 6.0 + 9.0 * q(4),
                    heat: -1.0,
                });
            }
            let thin = 0.26 + (1.0 - on).max(0.0) * 0.75;
            billow((250, 190), &puffs, (Ramp::Steel, Ramp::Water), thin, seed)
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
                    let n = noise(x.floor() as i32, y.floor() as i32, seed);
                    (v > 0.28 + 0.30 * n).then_some(Dot::Tone(Ramp::Water, 0.18 + 0.75 * v))
                }
            })
        })
        .collect()
}

/// The great chorus: braided strands of light and sap spores gather
/// into a pillar, then it bursts over the ground.
fn chorus(second: bool) -> Vec<Picture> {
    let frames = if second { 16 } else { 24 };
    // Light of a strength, from a deep green haze to white.
    let light = |v: f32, x: f32, y: f32| {
        let dot = screen(x.floor() as i32 + 512, y.floor() as i32 + 512);
        // Dust drifts through the light and breaks it up.
        let dust = 0.6 * smooth(x / 13.0 + 40.0, y / 8.0 + 40.0, 81)
            + 0.4 * smooth(x / 4.5 + 40.0, y / 3.0 + 40.0, 82);
        let v = if v > 0.80 {
            v
        } else {
            v * (0.52 + 0.85 * dust)
        };
        (v > 0.05 + 0.24 * dot).then_some(Dot::Ray(Ramp::Grass, 0.82 * v))
    };
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let (w, h) = (340, 420);
            let front = 128.0 * (1.0 - (1.0 - t).powi(2));
            // How strongly the pillar shines, and how wide.
            let (power, girth) = if second {
                ((1.0 - t).powf(0.6), 26.0 * (1.0 - t).powf(0.8))
            } else {
                ((t * 2.0).min(1.0), 3.0 + 23.0 * t * t)
            };
            let glow = |x: f32, y: f32| {
                // The pillar: a white core in a soft sheath, cut round at
                // its foot, with rings of light climbing it.
                let flat = (1.0 - (x / (girth * 3.2).max(0.5)).powi(2)).max(0.0).sqrt();
                let mut v = 0.0f32;
                if y < 0.42 * girth * flat {
                    // Strands wind about one another in it, never twice alike.
                    let bend = |k: f32| {
                        let step = (y / 9.0 + 60.0, 3.1 * k + 26.0 * t + 9.0);
                        let kink = (y / 3.5 + 60.0, 2.3 * k + 40.0 * t + 9.0);
                        3.2 * (smooth(step.0, step.1, 72) - 0.5)
                            + 0.8 * (smooth(kink.0, kink.1, 71) - 0.5)
                    };
                    let wide = 1.0 + 0.45 * (smooth(y / 15.0 + 60.0, 9.0 * t + 9.0, 77) - 0.5);
                    let d = (x / (girth * wide).max(0.5)).abs();
                    let strand = (0..4)
                        .map(|i| {
                            let mid = 0.62 * girth * bend(1.9 * i as f32);
                            let w = 0.7 + 0.04 * girth;
                            (-((x - mid) / w).powi(2)).exp()
                        })
                        .fold(0.0f32, f32::max);
                    let pulse = 0.5 + 0.5 * ((y + 0.35 * girth * flat) / 11.0 + 14.0 * t).sin();
                    let core = (-(d / 0.42).powi(2)).exp();
                    let sheath = (-(d / 0.95).powi(2)).exp() + 0.35 * (-d / 1.1).exp();
                    let torn = 0.45 + 0.9 * smooth(x / 5.0 + 60.0, y / 17.0 + 14.0 * t + 60.0, 78);
                    v = power
                        * (0.62 * core * (0.5 + 0.6 * torn)
                            + sheath * torn * (0.32 + 0.24 * pulse.powi(3))
                            + 0.60 * strand);
                }
                // Light lies on the ground about its foot.
                let d = (x * x + 4.0 * y * y).sqrt();
                let pool = (-(d / (14.0 + 2.1 * girth)).powi(2)).exp();
                v = v.max(power * 0.85 * pool);
                if second {
                    // The wave: a sharp ring that runs out over the ground.
                    let k = (d - front) / (5.0 + 5.0 * t);
                    let ring = if k > 0.0 {
                        (-6.0 * k * k).exp()
                    } else {
                        (-0.22 * k * k).exp()
                    };
                    let a = (2.0 * y).atan2(x);
                    let clot = smooth(11.0 * a.cos() + 40.0, 11.0 * a.sin() + 40.0, 75);
                    v = v.max((0.75 - 0.75 * t) * ring * (1.7 * clot - 0.35).max(0.0));
                    // A curtain of light stands on it, torn into streamers.
                    let tall = 46.0 * (t * 6.0).min(1.0) * (1.0 - t).powf(0.7);
                    for i in 1..24 {
                        let up = i as f32 / 24.0;
                        let foot = y + up * tall;
                        let d = (x * x + 4.0 * foot * foot).sqrt();
                        if (d - front).abs() < 3.0 {
                            let a = (2.0 * foot).atan2(x);
                            let band = smooth(9.0 * a + 60.0, 6.0 * t + 0.8 * up + 9.0, 79);
                            let k = (1.0 - up).powf(1.4) * (1.1 * band - 0.35).max(0.0);
                            v = v.max((1.0 - t).sqrt() * k);
                        }
                    }
                } else {
                    // Rings run inward and feed the pillar.
                    for i in 0..3 {
                        let u = (2.0 * t + i as f32 / 3.0).fract();
                        let k = (d - 124.0 * (1.0 - u)) / (4.0 + 6.0 * (1.0 - u));
                        let on = (u * 5.0).min(1.0) * (t * 8.0).min(1.0);
                        // Not rings but driven dust, thick here and thin there.
                        let a = (2.0 * y).atan2(x);
                        let own = 9.0 * a.sin() + 40.0 + 30.0 * i as f32;
                        let clot = smooth(9.0 * a.cos() + 40.0, own, 76);
                        let clot = 0.7 * (1.9 * clot - 0.30).clamp(0.0, 1.0);
                        v = v.max(on * clot * (0.35 + 0.45 * u) * (-k * k).exp());
                    }
                }
                v
            };
            let shine = paint(w, h, |x, y| {
                // Sparks of sap hang in the light and climb.
                let cell = ((x + 300.0) / 11.0, (y + 300.0 + 90.0 * t) / 11.0);
                let own = (cell.0.floor() as i32, cell.1.floor() as i32);
                let at = |k| 0.25 + 0.5 * noise(own.0, own.1, k);
                let speck = (cell.0.fract() - at(1)).abs() < 0.10
                    && (cell.1.fract() - at(2)).abs() < 0.10
                    && noise(own.0, own.1, 3) > 0.84;
                if speck && y < 0.0 && y > -185.0 && x.abs() < 64.0 * power {
                    return Some(Dot::Lamp(6));
                }
                // Feather the crown into strands before the top of
                // the canvas, even when the entire column is on screen.
                let crown =
                    ((y + 193.0 + 14.0 * (x * 0.34 + 4.0 * t).sin()) / 45.0).clamp(0.0, 1.0);
                light(glow(x, y) * crown, x, y)
            });
            // Earth is torn loose about its foot and thrown outward.
            let mut puffs = Vec::new();
            for i in 0..if second { 84 } else { 44 } {
                let q = |k: i32| noise(i, k, 74);
                let a = i as f32 * 2.4 + 0.6 * q(1);
                let (out, high, r, heat) = if second {
                    let run = front * (0.86 + 0.18 * q(2));
                    let high = 30.0 * q(3) * (t * 5.0).min(1.0) * (1.0 - t);
                    let r = (7.0 + 10.0 * q(4)) * (0.5 + 0.9 * t);
                    (run, high, r, 0.95 - 1.2 * t + 0.3 * (q(5) - 0.5))
                } else {
                    let u = (q(2) + 1.6 * t).fract();
                    let r = (5.0 + 8.0 * q(4)) * (t * 1.4).min(1.0) * (1.0 - u * u);
                    (
                        (20.0 + 52.0 * u) * t.sqrt(),
                        30.0 * u,
                        1.3 * r,
                        0.80 - 0.7 * u,
                    )
                };
                puffs.push(Puff {
                    at: stand(a.cos() * out, a.sin() * out, high),
                    r,
                    heat,
                });
            }
            let thin = if second { 0.18 + 0.95 * t } else { 0.30 };
            let dust = billow((w, h), &puffs, (Ramp::Earth, Ramp::Grass), thin, 73);
            let mut p = Picture::new(w, h);
            p.paste(&dust, 0, 0);
            p.paste(&shine, 0, 0);
            p
        })
        .collect()
}

/// A picture of a small model turned about.
fn lump(m: &Model, w: i32, h: i32, zoom: f32) -> Picture {
    let mut l = Lens::centred(w, h);
    l.zoom = zoom;
    // The lens clips a model at ground level. Lift a flying model
    // clear of that plane and move the camera up by the same amount.
    // Otherwise an ascending rocket loses its tail, a falling one its nose.
    if let Some((V(_, _, bottom), _)) = m.bounds()
        && bottom < 0.0
    {
        let lift = V(0.0, 0.0, 0.25 - bottom);
        l.oy += l.oy - l.spot(lift).1;
        return l.body(&m.at(lift));
    }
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
    // Leave room for the outstretched gun as the figure turns.
    let lens = Lens::centred(96, 112);
    // Effects follow the figure, whose feet are at the canvas centre.
    let on_body = |height| lens.spot(V(0.0, 0.0, height));
    let one = |t: f32, facing: usize, seed: i32| {
        let p = lens.body(&infantry::victim(kind, t, facing));
        let melt_line = on_body(0.96 * (1.0 - t)).1;
        let (w, h) = (p.w, p.h);
        let mut out = Picture::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let c = p.get(x, y);
                let n = 0.35 * noise(x, y, seed)
                    + 0.65 * smooth(x as f32 / 3.0 + 20.0, y as f32 / 3.0 + 20.0, seed);
                // The body keeps its own light and shade while it goes.
                let lit = if c == 0 { 0.0 } else { palette::light(c) };
                let (fx, fy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                let d = match kind {
                    "SHOCKED" if c != 0 => Some(if (t * 14.0) as i32 % 2 == 0 && t < 0.75 {
                        // The current lights it blue from within.
                        Dot::Tone(Ramp::Water, 0.36 + 0.70 * lit + 0.42 * (n - 0.4))
                    } else {
                        Dot::Tone(Ramp::Grey, 0.30 + 0.70 * lit)
                    }),
                    "ASHMAN" if c != 0 => (n > t * 1.2 - 0.15).then_some(if n < t * 1.2 {
                        Dot::Lamp(2)
                    } else {
                        Dot::Tone(Ramp::Grey, 0.28 + 0.75 * lit)
                    }),
                    "MELTMAN" if c != 0 => (y as f32 >= melt_line).then_some(Dot::Tone(
                        if n < t * 1.6 { Ramp::Grass } else { Ramp::Leaf },
                        0.46 + 0.90 * lit,
                    )),
                    "PSYMAN" if c != 0 => (n > (t - 0.6) * 3.0).then_some(if n < t {
                        Dot::Ray(Ramp::Grass, 0.25 + 0.70 * lit)
                    } else {
                        Dot::Tone(Ramp::Grey, 0.32 + 0.75 * lit)
                    }),
                    "BURNMAN" if c != 0 => Some(Dot::Tone(
                        if n < 0.35 { Ramp::Fire } else { Ramp::Earth },
                        0.32 + 0.30 * n + 0.70 * lit,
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
        let flames = fire(8.5, 30.0, 6, 31);
        let (cx, cy) = on_body(0.36);
        let mut v = Vec::new();
        for cycle in 0..8 {
            for (f, o) in flames.iter().enumerate() {
                let mut p = one(f as f32 / 6.0, cycle, f as i32);
                for y in 0..o.h {
                    for x in 0..o.w {
                        if o.get(x, y) != 0 && noise(x / 3, (y + f as i32 * 5) / 3, 3) < 0.62 {
                            p.set(
                                x + cx as i32 - o.w / 2,
                                y + cy as i32 - o.h / 2,
                                o.get(x, y),
                            );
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
        let (x, y) = on_body(0.52);
        for (f, p) in v.iter_mut().enumerate().take(13) {
            for k in 0..3 {
                let a = noise(f as i32, k, 5) * TAU;
                crook(
                    p,
                    (x, y),
                    (x + a.cos() * 20.0, y + a.sin() * 18.0),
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
            let t = f as f32 / (n - 1) as f32;
            let (x, y) = on_body(0.53 + infantry::victim_lift(t));
            for i in 0..24 {
                let a = i as f32 / 24.0 * TAU + f as f32 * 0.4;
                p.set(
                    (x + a.cos() * r) as i32,
                    (y + a.sin() * r * 0.4) as i32,
                    LAMPS + 6,
                );
            }
        }
    }
    v
}

/// What a crate held, as a small model.
fn prize(kind: &str) -> Model {
    let mut m = Model::new();
    let steel = mat(0.50, 0.54, 0.58).metal(0.9);
    let brass = mat(0.70, 0.52, 0.22).metal(0.8);
    let olive = mat(0.30, 0.33, 0.20);
    match kind {
        // Bars of gold, stacked.
        "PWMONEY" => {
            let gold = mat(0.86, 0.62, 0.16).metal(0.9);
            for (x, y, z) in [
                (-0.30, -0.24, 0.0),
                (-0.30, 0.02, 0.0),
                (-0.30, -0.11, 0.13),
            ] {
                m.taper(V(x, y, z), V(0.60, 0.24, 0.12), [0.05; 4], gold);
            }
        }
        // A medic's tin with a green cross on lid and flanks.
        "PWHEAL" => {
            let (tin, green) = (mat(0.80, 0.80, 0.74), mat(0.12, 0.56, 0.24));
            m.slab(V(-0.28, -0.22, 0.0), V(0.56, 0.44, 0.32), tin);
            m.slab(V(-0.29, -0.23, 0.20), V(0.58, 0.46, 0.03), steel);
            m.slab(V(-0.17, -0.05, 0.32), V(0.34, 0.10, 0.02), green);
            m.slab(V(-0.05, -0.17, 0.32), V(0.10, 0.34, 0.02), green);
            for s in [-1.0, 1.0] {
                m.slab(V(-0.11, 0.225 * s - 0.01, 0.10), V(0.22, 0.02, 0.07), green);
                m.slab(V(0.285 * s - 0.01, -0.11, 0.10), V(0.02, 0.22, 0.07), green);
            }
            m.rod(V(-0.10, 0.0, 0.40), V(0.10, 0.0, 0.40), 0.030, DARK);
        }
        // A slab of riveted armour on its edge.
        "PWARMOR" => {
            m.taper(V(-0.32, -0.06, 0.12), V(0.64, 0.12, 0.42), [0.03; 4], steel);
            m.cone(V(0.0, 0.0, 0.16), V(0.0, 0.0, -0.12), 0.24, 0.06, steel);
            m.slab(V(-0.34, -0.08, 0.44), V(0.68, 0.16, 0.07), DARK);
            for s in [-1.0, 1.0] {
                for (x, z) in [(-0.22, 0.38), (0.22, 0.38), (-0.20, 0.20), (0.20, 0.20)] {
                    m.ball(V(x, 0.065 * s, z), V(0.035, 0.03, 0.035), brass);
                }
                m.slab(V(-0.05, 0.062 * s - 0.01, 0.14), V(0.10, 0.02, 0.28), brass);
            }
        }
        // Three shells, standing.
        "PWPOWER" => {
            for (x, y) in [(-0.17, -0.08), (0.17, -0.08), (0.0, 0.16)] {
                m.rod(V(x, y, 0.0), V(x, y, 0.32), 0.125, brass);
                m.rod(V(x, y, 0.30), V(x, y, 0.36), 0.115, DARK);
                m.cone(
                    V(x, y, 0.36),
                    V(x, y, 0.64),
                    0.115,
                    0.015,
                    mat(0.74, 0.20, 0.10),
                );
            }
        }
        // A scout's field glasses.
        "PWEYE" => {
            for s in [-1.0, 1.0] {
                m.cone(
                    V(-0.20, 0.15 * s, 0.24),
                    V(0.18, 0.15 * s, 0.24),
                    0.085,
                    0.145,
                    olive,
                );
                m.rod(
                    V(0.17, 0.15 * s, 0.24),
                    V(0.23, 0.15 * s, 0.24),
                    0.150,
                    DARK,
                );
                m.rod(
                    V(0.22, 0.15 * s, 0.24),
                    V(0.24, 0.15 * s, 0.24),
                    0.115,
                    glow(0.30, 0.70, 1.0),
                );
                m.rod(
                    V(-0.28, 0.15 * s, 0.24),
                    V(-0.18, 0.15 * s, 0.24),
                    0.09,
                    DARK,
                );
            }
            m.rod(V(-0.06, -0.15, 0.26), V(-0.06, 0.15, 0.26), 0.05, steel);
        }
        // An engine: a finned radial with a screw.
        "PWSPEED" => {
            m.rod(V(-0.14, 0.0, 0.28), V(0.12, 0.0, 0.28), 0.15, steel);
            for i in 0..7 {
                let d = V(0.0, 0.30, 0.0);
                let a = i as f32 / 7.0 * TAU;
                let d = V(0.0, d.1 * a.cos(), d.1 * a.sin());
                m.rod(V(0.0, 0.0, 0.28), V(0.0, 0.0, 0.28) + d, 0.060, DARK);
                m.ball(V(0.0, 0.0, 0.28) + d, V(0.07, 0.05, 0.05), steel);
            }
            m.rod(V(0.10, 0.0, 0.28), V(0.24, 0.0, 0.28), 0.05, brass);
            m.rod(V(0.20, -0.30, 0.10), V(0.20, 0.30, 0.46), 0.035, brass);
        }
        // A medal on its ribbon.
        _ => {
            let gold = mat(0.86, 0.62, 0.16).metal(0.9);
            m.taper(
                V(-0.12, -0.02, 0.36),
                V(0.24, 0.04, 0.30),
                [0.0, 0.0, 0.0, 0.0],
                mat(0.62, 0.12, 0.10),
            );
            m.slab(
                V(-0.04, -0.025, 0.36),
                V(0.08, 0.05, 0.30),
                mat(0.86, 0.82, 0.70),
            );
            for i in 0..5 {
                let a = i as f32 / 5.0 * TAU;
                let c = V(0.0, 0.0, 0.18);
                m.cone(
                    c,
                    c + V(a.sin() * 0.26, 0.0, a.cos() * 0.26),
                    0.10,
                    0.012,
                    gold,
                );
            }
            m.ball(V(0.0, 0.0, 0.18), V(0.10, 0.06, 0.10), gold);
        }
    }
    m
}

/// A crate's gift, turning as it rises out of the light.
fn gift(kind: &str) -> Vec<Picture> {
    let frames = 18;
    let m = prize(kind);
    // spec: S-0520 claim 11 (the prize appears 200 leptons above
    // the crate), S-0101 F2 (project back down to the ground).
    let ground = glasnost_render::projection::height_lift(200) as f32;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let lift = 26.0 * t;
            // A ring of light runs out over the ground under it.
            let mut out = paint(56, 100, |x, y| {
                let d = ((x / 20.0).powi(2) + ((y - ground) / 9.0).powi(2)).sqrt();
                let wide = 0.25 + 0.75 * (1.0 - (1.0 - t).powi(3));
                let v = 1.0 - (d - wide).abs() * 7.0;
                let v = v * (1.0 - t / 0.7) + 0.5 * (noise(x as i32 + 60, y as i32 + 60, 77) - 0.5);
                (v > 0.18 && t < 0.7).then_some(Dot::Ray(Ramp::Fire, 0.15 + 0.6 * v))
            });
            let small = 1.0 - ((t - 0.75) * 3.6).max(0.0);
            let p = lump(&m.yaw(TAU * t + 0.6).scale(small), 40, 40, 1.0);
            out.paste(&p, (out.w - p.w) / 2, (out.h - p.h) / 2 - 3 - lift as i32);
            out
        })
        .collect()
}

/// Lays one animation over the middle of another; the shorter ends early.
fn over(under: Vec<Picture>, top: &[Picture]) -> Vec<Picture> {
    under
        .into_iter()
        .enumerate()
        .map(|(f, u)| {
            let Some(o) = top.get(f) else { return u };
            let (w, h) = (u.w.max(o.w), u.h.max(o.h));
            let mut p = Picture::new(w, h);
            p.paste(&u, (w - u.w) / 2, (h - u.h) / 2);
            p.paste(o, (w - o.w) / 2, (h - o.h) / 2);
            p
        })
        .collect()
}

/// The frames of an animation.
pub fn frames(name: &str) -> Vec<Picture> {
    if let Some((kind, direction)) = rules::discharge(name) {
        return weapons::muzzle(kind, direction);
    }
    let mut frames = match name {
        "BOOMS" => blast(23.0, 13, 3, FLAME),
        "BOOMM" => blast(36.0, 18, 12, FLAME),
        "BOOML" => over(blast(57.0, 24, 25, FLAME), &weapons::wave(82.0, 12, false)),
        // The Compact's craft go up in cold light, the Choir's in sap.
        "BURSTME" => {
            let heat = Heat(Ramp::Water, Ramp::Steel, 8);
            over(
                blast(42.0, 21, 31, heat),
                &plasma(42.0, 15, (Ramp::Water, Ramp::Steel, 8), 33),
            )
        }
        "BURSTVC" => {
            let heat = Heat(Ramp::Grass, Ramp::Grey, 6);
            over(acid(42.0, 21, 45), &blast(38.0, 21, 44, heat))
        }
        "BOOMAIR" => weapons::burst(37.0, 10, FLAME, 37, true),
        "IONAIR" => weapons::burst(35.0, 10, ION, 68, true),
        "SAPAIR" => weapons::burst(34.0, 10, SAP, 72, true),
        "PIERCES" => weapons::burst(27.0, 10, FLAME, 17, false),
        "PIERCEM" => weapons::burst(35.0, 11, FLAME, 29, false),
        "PIERCEL" => over(
            blast(25.0, 14, 53, FLAME),
            &weapons::burst(40.0, 9, FLAME, 15, false),
        ),
        "BURNPOP" => over(blast(33.0, 18, 36, FLAME), &fire(21.0, 33.0, 12, 86)),
        "SLAGHIT" => over(blast(46.0, 21, 33, FLAME), &weapons::wave(58.0, 10, false)),
        "SUNHIT" => plasma(35.0, 14, (Ramp::Fire, Ramp::Sand, 1), 81),
        "COILHIT" => plasma(42.0, 15, (Ramp::Grass, Ramp::Steel, 6), 13),
        "QUILLHIT" => weapons::burst(18.0, 7, SAP, 93, false),
        "FANGS" => weapons::bite(),
        "HOWL" => over(
            weapons::wave(106.0, 14, true),
            &plasma(22.0, 9, (Ramp::Grass, Ramp::Steel, 6), 117),
        ),
        "GUSH" => over(
            acid(55.0, 23, 28),
            &weapons::burst(41.0, 10, SAP, 73, false),
        ),
        "BLAZE" => {
            let mut v = fire(13.0, 24.0, 10, 4);
            v.extend(smoke(14.0, 6, Ramp::Grey, 0.28, 6));
            v
        }
        "PIFF" => chips((Ramp::Sand, 0.54, 1), 9, 5, 1),
        "PIFF2" => chips((Ramp::Concrete, 0.66, 1), 12, 6, 9),
        "PIFFC" => weapons::burst(16.0, 7, ION, 5, false),
        "PIFFG" => chips((Ramp::Leaf, 0.60, 6), 9, 5, 6),
        "ZAPS" => plasma(15.0, 9, (Ramp::Water, Ramp::Steel, 8), 41),
        "ZAPM" => plasma(23.0, 12, (Ramp::Water, Ramp::Steel, 8), 47),
        "ZAPL" => plasma(41.0, 17, (Ramp::Water, Ramp::Steel, 8), 53),
        "ZAPG" => plasma(24.0, 11, (Ramp::Grass, Ramp::Concrete, 6), 8),
        "SPLATS" => over(acid(23.0, 12, 3), &weapons::burst(14.0, 6, SAP, 53, false)),
        "SPLATL" => over(
            acid(38.0, 19, 14),
            &weapons::burst(28.0, 9, SAP, 112, false),
        ),
        "FLASHO" => flash(13.0, 3, Ramp::Fire, 1, 1),
        "FLASHB" => flash(23.0, 4, Ramp::Fire, 2, 2),
        "FLASHC" => flash(12.0, 3, Ramp::Water, 8, 41),
        "FLASHX" => plasma(14.0, 5, (Ramp::Water, Ramp::Steel, 8), 1),
        "FLASHG" => flash(12.0, 3, Ramp::Grass, 6, 1),
        "COIL" => plasma(13.0, 6, (Ramp::Grass, Ramp::Concrete, 6), 37),
        "VENT" => over(flash(17.0, 4, Ramp::Grass, 6, 43), &drip(4)),
        "CHOMP" => over(drip(4), &flash(8.0, 2, Ramp::Grass, 6, 71)),
        "CHIME" => weapons::chime(17.0, 5, 6.0),
        "RELEASE" => smoke(7.0, 4, Ramp::Steel, 0.65, 20),
        "DRIP" => drip(6),
        "EMBERS" => weapons::trail(Ramp::Fire, false, 33),
        "FUMES" => weapons::trail(Ramp::Fire, true, 11),
        "VAPOUR" => weapons::trail(Ramp::Water, true, 17),
        "SPORES" => weapons::trail(Ramp::Grass, false, 22),
        "FIRE1" => fire(7.0, 17.0, 12, 1),
        "FIRE2" => fire(12.0, 28.0, 14, 2),
        "FIRE3" => fire(18.0, 40.0, 16, 3),
        "SMOKE1" => smoke(17.0, 14, Ramp::Grey, 0.38, 2),
        "SGRYSMK1" => smoke(14.0, 12, Ramp::Grey, 0.50, 3),
        "TRAIL" => smoke(10.0, 9, Ramp::Concrete, 0.55, 4),
        "PLUMEUP" => weapons::exhaust(1.0),
        "PLUMEDN" => weapons::exhaust(-1.0),
        "SPLASH1" => splash(17.0, 11, 1),
        "SPLASH2" => splash(25.0, 14, 2),
        "WAKE" => foam(31.0, 13),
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
                .map(|p| crate::panel::emboss(&p))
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
                let sail = [soft(0.40, 0.38, 0.27), soft(0.33, 0.32, 0.24)];
                // Clear raised hands and helmets. The two sets of lines
                // meet the harness at the shoulders.
                let crown = V(a, -a, 0.80);
                // Sixteen gores of drab silk, bellied between the cords, and the
                // owner's mark on two of them.
                for i in 0..16 {
                    let d = |k: f32, r: f32, z: f32| {
                        V(r, 0.0, z).yaw((i as f32 + k) * TAU / 16.0) + crown
                    };
                    let line = [
                        d(0.5, 0.05, 1.42),
                        d(0.5, 0.26, 1.38),
                        d(0.5, 0.44, 1.25),
                        d(0.5, 0.53, 1.06),
                    ];
                    limb(
                        &mut m,
                        &line,
                        0.040,
                        0.104,
                        if i / 2 == 0 || i / 2 == 4 {
                            HOUSE
                        } else {
                            sail[i / 2 % 2]
                        },
                    );
                    if i % 2 == 0 {
                        let rim = d(0.0, 0.54, 0.99);
                        let side = if rim.0 > rim.1 { 0.09 } else { -0.09 };
                        let load = V(side, -side, 0.50);
                        m.rod(rim, load, 0.013, soft(0.60, 0.58, 0.50));
                    }
                }
                m.rod(
                    crown + V(0.0, 0.0, 1.43),
                    crown + V(0.0, 0.0, 1.47),
                    0.07,
                    DARK,
                );
                lump(&m, 72, 192, 1.0)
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
                            Dot::Lamp(6)
                        } else {
                            Dot::Tone(Ramp::Grass, 0.55)
                        }
                    })
                })
            })
            .collect(),
        "PSYRING" => weapons::chime(37.0, 15, 42.0),
        "BURNMAN" | "POPMAN" | "PSYMAN" | "ASHMAN" | "MELTMAN" | "SHOCKED" => death(name),
        "DEBRIS1" => debris(1),
        "DEBRIS2" => debris(2),
        "DEBRIS3" => debris(3),
        "SLAGUP" => dome(74.0, 18, Ramp::Rust, 2),
        "DOMEUP" => dome(108.0, 20, Ramp::Water, 8),
        "LIFTOFF" => {
            let mut v = blast(44.0, 14, 61, FLAME);
            v.extend(smoke(48.0, 14, Ramp::Concrete, 0.45, 9));
            v
        }
        "NUKEBALL" => (0..10)
            .map(|f| {
                let r = 14.0 + 9.0 * f as f32;
                let puffs: Vec<Puff> = (0..22)
                    .map(|i| {
                        let q = |k: i32| noise(i, k, 57);
                        // It boils: every lobe swells, turns and cools in its
                        // own time.
                        let at = f as f32;
                        let a = i as f32 * 2.4 + 0.22 * at * (q(3) - 0.5);
                        let b = (2.0 * q(1) - 1.0).asin() + 0.16 * at * (q(4) - 0.5);
                        let beat = (at * (0.7 + 0.7 * q(5)) + TAU * q(6)).sin();
                        let d = if i == 0 {
                            0.0
                        } else {
                            (0.50 + 0.10 * beat) * r
                        };
                        Puff {
                            at: V(d * a.cos() * b.cos(), d * b.sin(), d * a.sin() * b.cos()),
                            r: r * if i == 0 {
                                0.76
                            } else {
                                0.38 + 0.14 * q(2) + 0.06 * beat
                            },
                            heat: if i == 0 {
                                1.6
                            } else {
                                1.38 - (0.02 + 0.07 * q(7)) * at
                            },
                        }
                    })
                    .collect();
                billow((260, 260), &puffs, (Ramp::Concrete, Ramp::Fire), 0.0, 58)
            })
            .collect(),
        // The dust front crosses the eight-cell damage radius.
        "NUKECLD" => over(mushroom(34), &weapons::wave(338.0, 14, false)),
        "PSIWARN" => (0..16)
            .map(|f| {
                let t = f as f32 / 16.0;
                paint(84, 60, |x, y| {
                    let d = (x * x + 4.0 * y * y).sqrt();
                    let a = (2.0 * y).atan2(x) + t * TAU / 3.0;
                    let on = ((d - 34.0).abs() < 2.2 && (a * 3.0).sin() > -0.4)
                        || (d - 34.0 * ((t * 2.0).fract())).abs() < 1.5;
                    let cross = d < 11.0 && (x.abs() < 1.2 || y.abs() < 0.8);
                    (on || cross).then_some(Dot::Lamp(6))
                })
            })
            .collect(),
        "CLOUD1" => cloud(81),
        "CLOUD2" => cloud(95),
        "BOLT1" => bolt(7),
        "BOLT2" => bolt(19),
        "BOLTHIT" => plasma(34.0, 12, (Ramp::Water, Ramp::Steel, 8), 33),
        "CHORUS1" => chorus(false),
        "CHORUS2" => chorus(true),
        _ => gift(name),
    };
    // Fire and its rising smoke can be painted at different sizes.
    // SHP gives every frame a single canvas. Keep their centres fixed.
    let w = frames.iter().map(|p| p.w).max().unwrap_or_default();
    let h = frames.iter().map(|p| p.h).max().unwrap_or_default();
    for frame in &mut frames {
        if (w, h) != (frame.w, frame.h) {
            let mut canvas = Picture::new(w, h);
            canvas.paste(frame, (w - frame.w) / 2, (h - frame.h) / 2);
            *frame = canvas;
        }
    }
    frames
}

/// Every animation's sprite.
pub fn animations() -> Vec<(String, Vec<u8>)> {
    rules::animations()
        .map(|(n, _)| (format!("{n}.SHP"), sprite::shp(&frames(&n))))
        .collect()
}

/// A projectile seen flying toward +x.
fn missile(name: &str) -> Model {
    let mut m = Model::new();
    let cyan = glow(0.35, 1.0, 0.95);
    match name {
        "PRSHELL" => {
            // Heated copper jacket, bright nose and a short tracer.
            let axis = |x| V(x, 0.0, 0.0);
            m.cone(
                axis(-0.31),
                axis(-0.06),
                0.012,
                0.052,
                glow(0.96, 0.24, 0.02),
            );
            m.rod(
                axis(-0.09),
                axis(0.085),
                0.067,
                mat(0.78, 0.39, 0.1).metal(0.9),
            );
            m.rod(axis(-0.11), axis(-0.058), 0.066, glow(1.0, 0.66, 0.16));
            m.cone(axis(0.06), axis(0.18), 0.067, 0.016, glow(1.0, 0.92, 0.52));
        }
        "PRPULSE" | "PRBOLT" | "PRTRAC" => {
            // A pointed tail, bright nose and hotter pin of light. The
            // rifle rounds stay narrow even when seen from the side.
            let small = matches!(name, "PRPULSE" | "PRTRAC");
            let cold = matches!(name, "PRPULSE" | "PRBOLT");
            let r = if small { 0.038 } else { 0.058 };
            let tail = if small { -0.28 } else { -0.35 };
            let hot = if cold { cyan } else { glow(1.0, 0.55, 0.10) };
            let end = if cold {
                glow(0.06, 0.49, 0.94)
            } else {
                glow(0.90, 0.21, 0.04)
            };
            m.cone(V(tail, 0.0, 0.0), V(0.02, 0.0, 0.0), 0.010, r, end);
            m.cone(V(tail * 0.52, 0.0, 0.0), V(0.115, 0.0, 0.0), 0.016, r, hot);
            m.ball(V(0.115, 0.0, 0.0), V(1.42 * r, r, r), glow(1.0, 1.0, 0.95));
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
            // spec: S-0306 claim 29 (only yaw selects a sprite frame).
            // Give the deployed wings and fins the same nose-down trim
            // as the fuselage, so the glide reads as a descent.
            let forward = V(0.74, 0.0, -0.67).unit();
            let span = V(0.0, 1.0, 0.0);
            let up = forward.cross(span);
            let at = |d| forward.times(d);
            let iron = mat(0.29, 0.28, 0.27).metal(0.7);
            let fin = mat(0.72, 0.29, 0.10);
            m.block(
                (at(-0.09), at(0.055)),
                (span, up),
                (0.25, 0.017),
                (0.20, 0.012),
                mat(0.64, 0.60, 0.51),
            );
            m.cone(at(-0.25), at(-0.095), 0.05, 0.11, iron);
            m.rod(at(-0.096), at(0.09), 0.11, iron);
            m.cone(at(0.088), at(0.227), 0.11, 0.042, iron);
            m.rod(at(0.073), at(0.101), 0.114, mat(0.96, 0.72, 0.14));
            m.ball(at(0.22), V(0.044, 0.044, 0.044), glow(1.0, 0.69, 0.17));
            for axes in [(span, up), (up, span)] {
                m.block(
                    (at(-0.30), at(-0.16)),
                    axes,
                    (0.137, 0.018),
                    (0.055, 0.015),
                    fin,
                );
            }
        }
        "PRTHRN" | "PRQUIL" => {
            let big = name == "PRQUIL";
            let k = if big { 1.28 } else { 1.0 };
            m.cone(
                V(-0.15 * k, 0.0, 0.0),
                V(0.24 * k, 0.0, 0.0),
                0.054 * k,
                0.010,
                mat(0.94, 0.96, 0.72),
            );
            m.cone(
                V(-0.29 * k, 0.0, 0.0),
                V(-0.10 * k, 0.0, 0.0),
                0.014,
                0.053 * k,
                mat(0.14, 0.28, 0.10),
            );
            m.rod(
                V(-0.16 * k, 0.0, 0.0),
                V(-0.05 * k, 0.0, 0.0),
                0.060 * k,
                glow(0.59, 1.0, 0.12),
            );
            if big {
                for s in [-1.0, 1.0] {
                    m.cone(
                        V(-0.12, 0.0, 0.0),
                        V(-0.30, 0.09 * s, 0.0),
                        0.04,
                        0.009,
                        mat(0.46, 0.65, 0.23),
                    );
                }
            }
        }
        _ => unreachable!("missing projectile {name}"),
    }
    m
}

/// A burning gob, four frames, ragged at its rim, with a white heart and
/// tongues that lick upward.
fn blob(r: f32, ramp: Ramp, lamp: u8, seed: i32) -> Vec<Picture> {
    let s = (r * 3.2) as i32 / 2 * 2 + 4;
    (0..4)
        .map(|f| {
            paint(s, s, |x, y| {
                let up = (-y / r).max(0.0);
                let d = (x * x * (1.0 + 0.9 * up) + y * y * (1.0 - 0.28 * up.min(1.4))).sqrt() / r;
                let lick = wisps(x + 40.0, y + 3.0 * f as f32 + 40.0, 1.6 + 0.35 * r, seed) - 0.5;
                let v = 1.12 - d + 1.1 * lick;
                let gap = 0.22 * screen(x.floor() as i32 + s, y.floor() as i32 + s);
                (v > 0.06 + gap).then_some(if v > 0.92 {
                    Dot::Lamp(0)
                } else if v > 0.70 {
                    Dot::Lamp(lamp)
                } else {
                    Dot::Tone(ramp, 0.34 + 0.85 * v)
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
                let glint = (1.0 - shine / 0.5).max(0.0);
                (d < 1.0).then_some(if shine < 0.16 {
                    Dot::Lamp(0)
                } else {
                    Dot::Juice(0.93 - 0.77 * d * d + 0.40 * glint)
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
                    (d < (1.0 - t) * (1.4 + 1.3 * n(3))).then_some(Dot::Juice(0.75 - 0.22 * d))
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
            // spec: S-0306 claim 29 (frame 0 points up the screen,
            // then counter-clockwise). The drawer already converts
            // from the projectile's map facing to this frame index.
            (0..32)
                .map(|f| {
                    let a = -0.75 * PI - f as f32 * TAU / 32.0;
                    lump(&missile(name).yaw(a), 44, 44, 1.0)
                })
                .collect()
        } else {
            match name {
                "PRFLAK" => blob(3.2, Ramp::Fire, 2, 2),
                "PRBALL" => (0..4)
                    .map(|f| {
                        // An iron bomb tumbles, its fuse alight.
                        let a = f as f32 / 4.0 * TAU;
                        let d = V(0.0, a.cos(), a.sin());
                        let mut m = Model::new();
                        let iron = mat(0.20, 0.19, 0.19).metal(0.9);
                        m.ball(V(0.0, 0.0, 0.0), V(0.15, 0.15, 0.15), iron);
                        m.rod(
                            V(0.0, 0.0, 0.0),
                            d.times(0.19),
                            0.055,
                            mat(0.60, 0.44, 0.16).metal(0.8),
                        );
                        m.ball(d.times(0.21), V(0.050, 0.050, 0.050), glow(1.0, 0.72, 0.18));
                        lump(&m, 32, 32, 1.0)
                    })
                    .collect(),
                "PRSLAG" => blob(7.0, Ramp::Fire, 2, 4),
                "PRFIRE" => blob(8.0, Ramp::Fire, 1, 5),
                "PRSPIT" => slime(4.2, 6),
                "PRGLOB" => slime(7.0, 7),
                "PRSPOR" => blob(5.4, Ramp::Grass, 6, 8),
                _ => unreachable!("missing projectile {name}"),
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
