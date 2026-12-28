//! Small, quick effects that have to read between successive rounds.

use super::{
    Dot, Heat, LAMPS, PI, Picture, Puff, Ramp, TAU, V, billow, index, noise, paint, screen, wisps,
};

/// A short, directed discharge. Project the barrel in the same isometric
/// view as the gun. The gas breaks into smaller knots beyond the muzzle,
/// followed by a few cooling flecks.
// spec: S-0301 claim 20 and F7 (the eight directions, 0 up the screen)
pub(super) fn muzzle(name: &str, facing: u8) -> Vec<Picture> {
    let (length, width, hot, lamp, frames, seed) = match name {
        "IONJET" => (18.0, 3.8, Ramp::Water, 8, 3, 104),
        "GUNJET" => (15.0, 3.5, Ramp::Fire, 1, 3, 88),
        "BIGJET" => (26.0, 7.3, Ramp::Fire, 2, 5, 151),
        "SAPJET" => (13.0, 4.2, Ramp::Grass, 6, 3, 77),
        _ => unreachable!("missing discharge for {name}"),
    };
    let a = f32::from(facing) * TAU / 8.0;
    let (dx, dy) = (a.sin(), -0.5 * a.cos());
    let size = 84;
    let mid = size as f32 * 0.5;
    (0..frames)
        .map(|f| {
            let t = f as f32 / frames as f32;
            let mut puffs = Vec::new();
            // A brief corona around the end of the lance or carbine
            // keeps the jet joined to the barrel between drawn facings.
            if f == 0 && matches!(name, "IONJET" | "SAPJET") {
                puffs.push(Puff {
                    at: V(0.0, 0.0, 0.0),
                    r: width * 1.8,
                    heat: 1.0,
                });
            }
            for i in 0..5 {
                let q = |k| noise(i, k, seed);
                let angle = if i == 0 {
                    0.0
                } else {
                    (i as f32 * 0.5 + q(2) * 0.32) * PI
                };
                let spread = if i == 0 { 0.0 } else { 0.44 + 0.40 * q(3) };
                let far = if i == 0 { 1.0 } else { 0.22 + 0.42 * q(1) };
                for k in 0..5 {
                    let u = k as f32 * 0.25;
                    let along = length * (far * u * (1.0 - 0.43 * t) + 0.42 * t);
                    let flare = width * spread * u * (1.6 + 1.1 * t);
                    let across = flare * angle.cos();
                    puffs.push(Puff {
                        at: V(
                            dx * along - 2.0 * dy * across,
                            dy * along + 0.5 * dx * across - flare * angle.sin() - 7.0 * t * t,
                            flare * angle.sin(),
                        ),
                        r: width * (1.0 - 0.69 * u) * (1.05 - 0.4 * spread) * (1.0 - 0.18 * t),
                        heat: 2.2 - 0.58 * u - 2.6 * t - 0.54 * spread,
                    });
                }
            }
            let mut p = billow(
                (size, size),
                &puffs,
                (Ramp::Steel, hot),
                0.08 + 0.96 * t,
                seed,
            );
            for i in 0..7 {
                let q = |k| noise(i, k, seed + 21);
                let flight = 0.24 + 0.86 * t;
                let x = length * (0.32 + q(0)) * flight;
                let y = width * (q(1) - 0.5) * 4.0 * flight;
                let rise = width * flight * (q(2) * 2.1 - t);
                let dot = if f == 0 { LAMPS } else { LAMPS + lamp };
                p.set(
                    (mid + dx * x - dy * 2.0 * y) as i32,
                    (mid + dy * x + dx * 0.5 * y - rise) as i32,
                    dot,
                );
            }
            p
        })
        .collect()
}

/// High-velocity fragments. A solid leading point leaves a fine trail.
/// In the air they open all around, on armour they skip up off the hit.
fn fragments(p: &mut Picture, t: f32, radius: f32, heat: Heat, seed: i32, air: bool) {
    for i in 0..17 {
        let q = |k| noise(i, k, seed);
        let life = 0.54 + 0.46 * q(2);
        let age = t / life;
        if age >= 1.0 {
            continue;
        }
        let a = (i as f32 + 0.86 * q(1)) * TAU / 17.0;
        let x = a.cos();
        let y = if air {
            a.sin()
        } else {
            0.40 * a.sin() - 0.25 - 0.60 * q(0)
        };
        let reach = radius * (0.40 + 0.59 * q(4));
        for j in (0..9).rev() {
            let u = (age - 0.016 * j as f32).max(0.0);
            let d = reach * (2.0 - u) * u;
            let drop = u * u * radius * (0.14 + 0.31 * q(3));
            let ink = match j {
                0 if age < 0.3 => LAMPS,
                0..=1 if age < 0.72 => LAMPS + heat.2,
                0 => heat.1.at(6),
                _ if age < 0.68 => {
                    index(Dot::Ray(heat.0, 0.78 - 0.07 * j as f32 - 0.5 * age), i, j)
                }
                _ => continue,
            };
            p.set(
                (p.w as f32 * 0.5 + x * d) as i32,
                (p.h as f32 * 0.5 + y * d + drop) as i32,
                ink,
            );
        }
    }
}

/// A compact, hard hit. A momentary hot core, then separated glowing
/// fragments and a little smoke. No ground dust or scorch in the sky.
pub(super) fn burst(radius: f32, frames: usize, heat: Heat, seed: i32, air: bool) -> Vec<Picture> {
    let size = 4 * (radius * 0.65).ceil() as i32 + 4;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.35) / frames as f32;
            let open = 1.0 - (1.0 - t).powi(4);
            let mut puffs = Vec::new();
            for i in 0..12 {
                let q = |k| noise(i, k, seed + 17);
                let a = (i as f32 + 0.9 * q(0)) * TAU / 12.0;
                let far = radius * open * (0.12 + 0.38 * q(1));
                let up = if air { 0.22 * t } else { 0.12 + t * 0.4 };
                puffs.push(Puff {
                    at: V(
                        far * a.cos(),
                        far * a.sin() * if air { 0.92 } else { 0.50 } - radius * up,
                        far * (q(4) - 0.5),
                    ),
                    r: radius * (0.09 + 0.12 * q(2)) * (0.7 + open),
                    heat: 1.7 + 0.5 * q(3) - 4.5 * t,
                });
            }
            let mut p = billow(
                (size, size),
                &puffs,
                (heat.1, heat.0),
                0.08 + 0.96 * t,
                seed,
            );
            if t < 0.36 {
                let flash = paint(size, size, |x, y| {
                    let d = (x * x + y * y).sqrt() / radius;
                    let a = y.atan2(x);
                    let spike = (a * 4.0 + 0.65).cos().abs().powf(14.0);
                    let ragged = 0.10 * wisps(x, y, 2.4, seed);
                    let v = 1.3 - d / (0.19 + spike * 0.36 + ragged) - 2.3 * t;
                    (v > 0.20).then_some(Dot::Ray(heat.0, v))
                });
                p.paste(&flash, 0, 0);
            }
            fragments(&mut p, t, radius, heat, seed, air);
            p
        })
        .collect()
}

/// A pressure front that races ahead of a heavy blast. A broken, bright
/// rim raises dust in its wake. In a psychic wave two thinner crests
/// follow the first and there is no dust.
pub(super) fn wave(radius: f32, frames: usize, psychic: bool) -> Vec<Picture> {
    let w = 2 * (radius.ceil() as i32 + 10);
    let h = w / 2 + 4;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.4) / frames as f32;
            let far = radius * (1.0 - (1.0 - t).powf(2.4));
            paint(w, h, |x, y| {
                let d = (x * x + 4.0 * y * y).sqrt();
                let gap = far - d;
                if !(-5.0..=34.0).contains(&gap) {
                    return None;
                }
                let grain = screen(x as i32 + w, y as i32 + h);
                let bend = 5.0 * (wisps(x, y, 9.0, 70) - 0.5);
                if psychic {
                    let crest = (gap + bend)
                        .abs()
                        .min((gap - 11.0 - bend).abs() + 0.55)
                        .min((gap - 22.0).abs() + 1.1);
                    let v = 1.1 - 0.28 * crest - 0.35 * t;
                    (v > 0.52 * grain + 0.12).then_some(Dot::Ray(Ramp::Grass, v))
                } else {
                    let lip = gap + 1.7 * bend;
                    let v = 1.0 - (lip - 2.0).abs() / 6.5 - 0.4 * t;
                    if v <= grain * 0.76 + 0.12 {
                        return None;
                    }
                    Some(if lip.abs() < 1.7 && t < 0.44 {
                        Dot::Ray(Ramp::Fire, 1.0 - 1.6 * t)
                    } else {
                        Dot::Tone(Ramp::Sand, 0.32 + 0.60 * v)
                    })
                }
            })
        })
        .collect()
}

/// The hound snaps its brass jaws shut. The marks cross, then separate
/// into a few hard slivers of green light.
pub(super) fn bite() -> Vec<Picture> {
    (0..6)
        .map(|f| {
            let t = (f as f32 + 0.4) / 6.0;
            let mut p = paint(48, 48, |x, y| {
                let y = y + 7.0;
                let u = (x * 0.75 - y * 0.66).abs();
                let v = x * 0.66 + y * 0.75;
                let edge = (v.abs() - u * 0.78 + 1.5).abs();
                let energy = 1.3 - edge * 0.57 - t * 0.64;
                (energy > 0.14 && u < 11.0 - 4.0 * t).then_some(Dot::Ray(Ramp::Grass, energy))
            });
            fragments(
                &mut p,
                t,
                17.0,
                Heat(Ramp::Grass, Ramp::Steel, 6),
                91,
                false,
            );
            p
        })
        .collect()
}

/// Traces of hot exhaust, steam, sparks and pollen. They are animated
/// independently at the positions the shot has already passed.
pub(super) fn trail(hot: Ramp, smoke: bool, seed: i32) -> Vec<Picture> {
    (0..6)
        .map(|f| {
            let t = f as f32 / 6.0;
            let mut p = paint(28, 36, |x, y| {
                let d = (x * x + (y + 5.0 * t).powi(2)).sqrt();
                let turbulence = wisps(x + 10.0, y + 3.0 * t, 2.7, seed);
                if smoke && d < (3.4 + 5.0 * t) * (0.5 + turbulence) {
                    Some(if t < 0.3 && d < 2.6 - 2.2 * t {
                        Dot::Ray(hot, 1.0 - 1.6 * t)
                    } else {
                        Dot::Tone(Ramp::Steel, 0.27 + 0.42 * turbulence + 0.21 * t)
                    })
                } else {
                    None
                }
            });
            for i in 0..5 {
                let q = |k| noise(i, k, seed);
                let fall = if smoke { -3.0 * t } else { 5.0 * t * t };
                let x = (p.w as f32 * 0.5 + (q(1) - 0.5) * (5.0 + 12.0 * t)) as i32;
                let y = (p.h as f32 * 0.5 + (q(2) - 0.5) * (6.0 + 8.0 * t) + fall) as i32;
                let ink = index(Dot::Ray(hot, 0.93 - 0.64 * t - 0.19 * q(3)), x, y);
                p.set(x, y, ink);
                if q(4) > t {
                    p.set(x - 1, y, ink);
                }
            }
            p
        })
        .collect()
}

/// The missile's nozzle is well behind the centre of its picture. A
/// vertical ribbon bridges the gap between successive positions at
/// terminal speed. It curls away from the flight path as it cools.
pub(super) fn exhaust(side: f32) -> Vec<Picture> {
    (0..13)
        .map(|f| {
            let t = f as f32 / 13.0;
            let puffs: Vec<_> = (0..13)
                .map(|i| {
                    let q = |k| noise(i, k, 99);
                    let u = i as f32 / 12.0;
                    Puff {
                        at: V(
                            (q(1) - 0.5) * (4.0 + 17.0 * t) + 10.0 * t * t,
                            side * (43.0 + 24.0 * u) - 8.0 * t,
                            (q(2) - 0.5) * 7.0,
                        ),
                        r: (3.4 + 8.5 * t.sqrt()) * (0.78 + 0.46 * q(3)),
                        heat: 1.4 - 0.75 * u - 5.2 * t,
                    }
                })
                .collect();
            billow(
                (72, 196),
                &puffs,
                (Ramp::Steel, Ramp::Fire),
                0.06 + 0.88 * t,
                89,
            )
        })
        .collect()
}

/// The Cantor's signature also appears above the captured unit. Two
/// arcs rise, rotate in opposite directions and close around it. The
/// area attack instead spreads out along the ground.
pub(super) fn chime(radius: f32, frames: usize, rise: f32) -> Vec<Picture> {
    let w = 2 * radius as i32 + 10;
    let h = w + 2 * rise as i32;
    (0..frames)
        .map(|f| {
            let t = (f as f32 + 0.5) / frames as f32;
            let turn = TAU * t;
            let lift = rise * t;
            let r = radius * (0.50 + 0.46 * (PI * t).sin());
            paint(w, h, |x, y| {
                let arc = |dy: f32, offset: f32| {
                    let v = 2.0 * (y + dy);
                    let a = v.atan2(x) + offset;
                    let edge = (x.hypot(v) - r).abs();
                    let pulse = (a * 3.0).cos();
                    1.08 - edge * 0.39 + 0.44 * pulse - 0.29 * t
                };
                let glow = arc(lift, turn).max(arc(lift * 0.45, -turn) - 0.24);
                (glow > 0.3).then_some(Dot::Ray(Ramp::Grass, glow))
            })
        })
        .collect()
}
