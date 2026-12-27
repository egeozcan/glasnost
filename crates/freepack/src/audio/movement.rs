//! Short movement loops. The mixer plays out the current loop when the
//! unit stops, so keep even a slow engine to a fraction of a second.

use super::{
    Dice, Pcm, RATE, balanced, band, bell, fade, glide, hiss, low, mix, resonance, seamless, sine,
    sweep, tone,
};

/// A continuous sound has a little extra material for the crossfade.
const RUN: f32 = 0.75;

pub(super) fn finish(b: Vec<f32>) -> Pcm {
    // Ease both sides of the splice through zero, including the first
    // start and the last stop. The bank encoder may pad by one sample.
    let mut b = band(&b, 45.0, 6200.0);
    let n = b.len();
    for (i, v) in b.iter_mut().enumerate() {
        let edge = i.min(n - 1 - i) as f32 / (0.003 * RATE);
        *v *= edge.min(1.0).powi(2);
    }
    balanced(b, 0.16, 0.76)
}

/// Each foot rolls from the heel onto the sole. Grit shifts a little
/// later, and a loose buckle taps against the boot on the way up.
fn stride(seed: u32, hz: f32, period: f32, scuff: f32, metal: f32) -> Vec<f32> {
    let mut dice = Dice::new(seed);
    let mut parts = Vec::new();
    for i in 0..2 {
        let at = 0.007 + i as f32 * period * (0.46 + 0.07 * dice.roll());
        let f = hz * (0.89 + 0.19 * dice.roll());
        let toe = at + 0.035 + 0.022 * dice.roll();
        let k = seed + i * 7;
        let heel = glide(0.080, |t| f * (0.84 + 0.82 * (-105.0 * t).exp()), sine);
        let sole = resonance(&hiss(0.090, k), 2.1, |_| 1.65 * f);
        let tap = band(&hiss(0.044, k + 1), 490.0, 1640.0);
        parts.push((0.55, at, fade(heel, 0.004, 0.016)));
        parts.push((0.46, at, fade(tap, 0.002, 0.009)));
        parts.push((2.3, toe, fade(sole, 0.006, 0.022)));
        // A run of grains under the toe and a layer of brushing cloth.
        let grains = tone(0.11, |t| {
            if dice.roll() < 0.16 * (-19.0 * t).exp() {
                2.0 * dice.roll() - 1.0
            } else {
                0.0
            }
        });
        let cloth = band(&hiss(0.158, k + 2), 750.0, 3500.0);
        parts.push((scuff, toe, fade(band(&grains, 810.0, 4600.0), 0.007, 0.058)));
        parts.push((0.38 * scuff, toe, fade(cloth, 0.045, 0.043)));
        parts.push((metal, toe + 0.016, bell(7.7 * f, 0.021)));
        parts.push((metal * 0.57, toe + 0.046, bell(10.3 * f, 0.013)));
    }
    let mut b = mix(parts);
    b.resize((period * RATE) as usize, 0.0);
    b
}

pub(super) fn boots(s: u32) -> Vec<f32> {
    stride(100 + s, 144.0, 0.58, 0.47, 0.069)
}

pub(super) fn march(s: u32) -> Vec<f32> {
    stride(120 + s, 102.0, 0.63, 0.29, 0.32)
}

pub(super) fn brush(s: u32) -> Vec<f32> {
    stride(140 + s, 179.0, 0.53, 1.24, 0.0)
}

pub(super) fn paws(s: u32) -> Vec<f32> {
    mix(vec![
        (1.0, 0.0, stride(160 + s, 208.0, 0.44, 0.40, 0.0)),
        (0.65, 0.071, stride(180 + s, 259.0, 0.44, 0.31, 0.0)),
    ])
}

/// Brass feet plant in staggered pairs. A piston vents on the upstroke.
pub(super) fn legs(s: u32) -> Vec<f32> {
    let mut parts = Vec::new();
    for (i, at) in [0.004, 0.086, 0.305, 0.397].into_iter().enumerate() {
        let seed = 210 + s * 10 + i as u32;
        let f = 92.0 + 48.0 * Dice::new(seed).roll();
        let knock = glide(0.134, |t| f * (0.72 + 1.6 * (-75.0 * t).exp()), sine);
        let vent = sweep(&hiss(0.17, seed), |t| 450.0 + 16000.0 * t);
        let weight = if i % 2 == 0 { 1.0 } else { 0.61 };
        parts.push((weight, at, fade(knock, 0.002, 0.024)));
        parts.push((0.38 * weight, at, bell(5.3 * f, 0.019)));
        parts.push((1.1 * weight, at + 0.009, fade(vent, 0.037, 0.038)));
    }
    mix(parts)
}

/// A cylinder fires into a resonant exhaust. The same pulses break up
/// the low growl and the higher mechanical chatter.
fn engine(seed: u32, rpm: f32, brightness: f32) -> Vec<f32> {
    let hz = rpm / 60.0 * (0.96 + 0.08 * Dice::new(seed).roll());
    let cam = glide(RUN, |t| hz + 0.6 * sine(t * 3.0), |p| (1.0 - p).powi(4));
    let growl = resonance(&cam, 2.4, |_| 2.8 * hz);
    let noise = band(&hiss(RUN, seed), 210.0, brightness);
    cam.iter()
        .zip(growl)
        .zip(noise)
        .map(|((&p, g), n)| 1.25 * g + (0.31 + 1.5 * p) * n)
        .collect()
}

pub(super) fn tracks(s: u32) -> Vec<f32> {
    let mut parts = vec![(1.0, 0.0, engine(240 + s, 1860.0, 970.0))];
    let mut dice = Dice::new(250 + s);
    for i in 0..10 {
        let at = 0.075 * i as f32 + 0.006 * dice.roll();
        let link = band(&hiss(0.052, 260 + 10 * s + i), 770.0, 3900.0);
        parts.push((0.61, at, fade(link, 0.001, 0.012)));
        parts.push((0.26, at + 0.005, bell(480.0 + 160.0 * dice.roll(), 0.017)));
    }
    seamless(mix(parts))
}

pub(super) fn car(s: u32) -> Vec<f32> {
    seamless(engine(290 + s, 3410.0, 1600.0))
}

/// The Rivet's small boiler runs fast over three smooth tyres. Each
/// exhaust stroke vents a little steam through the stack behind the rider.
pub(super) fn trike(s: u32) -> Vec<f32> {
    let hiss = band(&hiss(RUN, 280 + s), 810.0, 3700.0);
    let valve = glide(RUN, |t| 21.0 + 1.4 * sine(3.3 * t), |p| (1.0 - p).powi(5));
    let steam = valve.iter().zip(hiss).map(|(p, n)| p * n).collect();
    seamless(mix(vec![
        (1.0, 0.0, engine(285 + s, 2790.0, 1260.0)),
        (0.82, 0.0, steam),
    ]))
}

/// The Compact's lift rings, just out of tune with one another, under a
/// cushion of rushing air.
fn lift(s: u32) -> Vec<f32> {
    let f = 118.0 + s as f32 * 7.0;
    mix(vec![
        (0.21, 0.0, glide(RUN, |_| f, sine)),
        (
            0.084,
            0.0,
            glide(RUN, |t| 2.04 * f + 2.0 * sine(3.0 * t), sine),
        ),
        (0.48, 0.0, band(&hiss(RUN, 300 + s), 190.0, 1400.0)),
    ])
}

pub(super) fn hover(s: u32) -> Vec<f32> {
    seamless(lift(s))
}

/// Water breaks at the bow and runs back along the hull.
fn bow(s: u32) -> Vec<f32> {
    let churning = sweep(&hiss(RUN, 310 + s), |t| 1350.0 + 820.0 * sine(1.67 * t));
    let spray = band(&hiss(RUN, 320 + s), 1100.0, 3600.0);
    mix(vec![(1.0, 0.0, churning), (0.34, 0.0, spray)])
}

pub(super) fn ship(s: u32) -> Vec<f32> {
    seamless(mix(vec![
        (1.0, 0.0, bow(s)),
        (1.2, 0.0, engine(330 + s, 1370.0, 640.0)),
    ]))
}

pub(super) fn wake(s: u32) -> Vec<f32> {
    seamless(mix(vec![(1.0, 0.0, bow(s)), (0.58, 0.0, lift(s))]))
}

pub(super) fn swim(s: u32) -> Vec<f32> {
    let mut dice = Dice::new(340 + s);
    let mut parts = vec![(1.0, 0.0, bow(s))];
    for _ in 0..22 {
        let f = 144.0 + 510.0 * dice.roll();
        let bubble = glide(0.062, |t| f * (1.0 + 16.0 * t), sine);
        parts.push((0.23, dice.roll() * 0.68, fade(bubble, 0.003, 0.012)));
    }
    seamless(mix(parts))
}

pub(super) fn jet(s: u32) -> Vec<f32> {
    let roar = resonance(&hiss(RUN, 360 + s), 1.8, |t| 210.0 + 37.0 * sine(3.3 * t));
    let whine = glide(
        RUN,
        |t| 895.0 + 45.0 * s as f32 + 13.0 * sine(1.67 * t),
        sine,
    );
    seamless(mix(vec![
        (2.3, 0.0, roar),
        (0.52, 0.0, band(&hiss(RUN, 370 + s), 440.0, 3200.0)),
        (0.068, 0.0, whine),
    ]))
}

/// Air pulses across a blade. The gyro chops, the propellers beat
/// against one another and the Choir's wings flex on the return stroke.
fn blades(seed: u32, hz: f32, width: f32) -> Vec<f32> {
    let air = low(&hiss(RUN, seed), width);
    let pulse = tone(RUN, |t| (0.5 + 0.5 * sine(hz * t)).powi(4));
    air.iter().zip(pulse).map(|(n, p)| n * (0.15 + p)).collect()
}

/// The Compact's ducted fans beat against one another above the lift hum.
pub(super) fn fans(s: u32) -> Vec<f32> {
    seamless(mix(vec![
        (0.63, 0.0, lift(s)),
        (1.0, 0.0, blades(450 + s, 46.0, 1750.0)),
        (0.84, 0.0, blades(460 + s, 49.0, 2300.0)),
    ]))
}

pub(super) fn rotor(s: u32) -> Vec<f32> {
    seamless(mix(vec![
        (1.9, 0.0, blades(380 + s, 16.67, 1170.0)),
        (0.4, 0.0, engine(390 + s, 2420.0, 2300.0)),
    ]))
}

pub(super) fn propellers(s: u32) -> Vec<f32> {
    seamless(mix(vec![
        (1.0, 0.0, engine(400 + s, 2820.0, 1240.0)),
        (0.9, 0.0, engine(410 + s, 2990.0, 1240.0)),
        (1.22, 0.0, blades(420 + s, 71.0, 1850.0)),
    ]))
}

pub(super) fn wings(s: u32) -> Vec<f32> {
    let buzz = glide(
        RUN,
        |t| 176.0 + 12.0 * sine(10.0 * t),
        |p| sine(p) + 0.52 * sine(3.0 * p),
    );
    seamless(mix(vec![
        (0.13, 0.0, buzz),
        (1.0, 0.0, blades(430 + s, 10.0, 2650.0)),
    ]))
}

/// A quiet geared motor. Turns can be brief, with no grace period.
pub(super) fn turret(s: u32) -> Vec<f32> {
    let motor = glide(
        0.27,
        |t| 236.0 + 19.0 * s as f32 + 3.0 * sine(9.3 * t),
        |p| sine(p) + 0.39 * sine(3.0 * p),
    );
    let gears = band(&hiss(0.27, 445 + s), 490.0, 2020.0);
    seamless(mix(vec![(0.17, 0.0, motor), (0.71, 0.0, gears)]))
}
