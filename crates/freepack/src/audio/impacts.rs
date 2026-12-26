//! Hits should localise at the target, even under the firer's report.
//! Keep the attack short, give the material a recognisable decay, and
//! leave the lowest octave for the large explosions.

use super::{
    Dice, RATE, arc, band, bell, boom, crush, echo, fade, glide, hiss, mix, resonance, sine,
    squelch, sweep,
};

fn strike(seed: u32, hz: f32, decay: f32) -> Vec<f32> {
    let n = hiss(6.0 * decay, seed);
    let knock = glide(4.0 * decay, |t| hz * (1.0 + 1.8 * (-t * 160.0).exp()), sine);
    mix(vec![
        (
            1.6,
            0.0,
            fade(band(&n, 850.0, 7200.0), 0.0004, decay * 0.42),
        ),
        (0.85, 0.0, fade(knock, 0.001, decay)),
    ])
}

/// Separate the energy from the bass in a salvo and taper any remaining
/// reflections before the channel stops.
fn finish(mut b: Vec<f32>) -> Vec<f32> {
    crush(&mut b, 1.3);
    let mut b = band(&b, 56.0, 8200.0);
    let release = RATE * 0.024;
    for (i, v) in b.iter_mut().rev().take(release as usize).enumerate() {
        *v *= (i as f32 / release).powi(2);
    }
    b
}

pub(super) fn ping(s: u32) -> Vec<f32> {
    finish(mix(vec![
        (1.0, 0.0, strike(430 + s, 450.0, 0.016)),
        (0.7, 0.0, bell(1270.0 + 177.0 * s as f32, 0.036)),
    ]))
}

pub(super) fn steel(s: u32) -> Vec<f32> {
    let f = 325.0 + 54.0 * s as f32;
    let chip = resonance(&hiss(0.17, 688 + s), 7.5, |t| {
        f * (3.4 + 0.9 * (-34.0 * t).exp())
    });
    let plate = resonance(&hiss(0.35, 698 + s), 22.0, |_| f);
    finish(mix(vec![
        (1.35, 0.0, strike(677 + s, 108.0, 0.043)),
        (1.1, 0.002, fade(plate, 0.002, 0.072)),
        (0.35, 0.005, bell(f * 2.37, 0.051)),
        (0.23, 0.014, fade(chip, 0.003, 0.037)),
    ]))
}

/// The explosion plays at the same time. Leave its initial punch clear
/// and let falling metal or masonry identify what was destroyed.
pub(super) fn wreck(s: u32) -> Vec<f32> {
    let tear = resonance(&hiss(0.6, 1420 + s), 12.0, |t| {
        320.0 + 1280.0 * (-7.0 * t).exp()
    });
    let mut parts = vec![(0.65, 0.0, fade(tear, 0.044, 0.14))];
    let mut dice = Dice::new(1410 + s);
    for i in 0..8 {
        let at = 0.052 + 0.56 * dice.roll();
        let hz = 273.0 + 830.0 * dice.roll();
        parts.push((0.76 - at, at, strike(1430 + s * 8 + i, hz, 0.019)));
        parts.push((0.55 - 0.72 * at, at, bell(hz, 0.085)));
    }
    finish(mix(parts))
}

pub(super) fn collapse(s: u32) -> Vec<f32> {
    let stones = sweep(&hiss(1.8, 1460 + s), |t| 320.0 + 1290.0 * (-3.7 * t).exp());
    let mut parts = vec![(1.45, 0.0, fade(stones, 0.23, 0.48))];
    let mut dice = Dice::new(1480 + s);
    for i in 0..38 {
        let at = 0.086 + 1.05 * dice.roll().powi(2);
        let hz = 76.0 + 346.0 * dice.roll();
        parts.push((0.54 - 0.38 * at, at, strike(1490 + s * 38 + i, hz, 0.039)));
    }
    finish(mix(parts))
}

pub(super) fn pulse(s: u32) -> Vec<f32> {
    let snap = glide(
        0.14,
        |t| 560.0 + (1800.0 + s as f32 * 112.0) * (-t * 83.0).exp(),
        sine,
    );
    finish(mix(vec![
        (1.0, 0.0, strike(809 + s, 226.0, 0.017)),
        (0.7, 0.0, fade(snap, 0.0006, 0.019)),
    ]))
}

pub(super) fn zap(s: u32) -> Vec<f32> {
    finish(mix(vec![
        (1.0, 0.0, strike(s + 441, 147.0, 0.036)),
        (0.8, 0.001, arc(0.23, s + 453)),
    ]))
}

/// Airburst with a short, dispersed rattle of fragments.
pub(super) fn flak(s: u32) -> Vec<f32> {
    let mut dice = Dice::new(782 + s);
    let mut parts = vec![(1.35, 0.0, strike(s + 729, 94.0, 0.066))];
    for i in 0..15 {
        let at = 0.012 + dice.roll() * 0.19;
        let f = 510.0 + 1380.0 * dice.roll();
        parts.push((0.55 - 1.8 * at, at, strike(1601 + i + 21 * s, f, 0.01)));
    }
    let mut burst = mix(parts);
    echo(&mut burst, 0.032, 0.16, 0.26);
    finish(burst)
}

pub(super) fn quill(s: u32) -> Vec<f32> {
    // A hollow point catching, followed by the shaft breaking.
    finish(mix(vec![
        (0.9, 0.0, strike(801 + s, 305.0, 0.028)),
        (
            0.62,
            0.011 + s as f32 * 0.005,
            strike(850 + s, 913.0, 0.009),
        ),
        (0.5, 0.017, squelch(0.14, 1.4, 864 + s)),
    ]))
}

pub(super) fn bite(s: u32) -> Vec<f32> {
    finish(mix(vec![
        (1.0, 0.0, strike(891 + s, 123.0, 0.039)),
        (0.9, 0.0, squelch(0.2, 2.1, 909 + s)),
        (0.8, 0.035, strike(927 + s, 380.0, 0.019)),
    ]))
}

pub(super) fn acid(s: u32) -> Vec<f32> {
    let fizz = band(&hiss(0.53, s + 966), 2200.0, 7000.0);
    finish(mix(vec![
        (0.9, 0.0, strike(949 + s, 159.0, 0.026)),
        (1.0, 0.0, squelch(0.3, 1.0, s + 450)),
        (0.6, 0.031, fade(fizz, 0.033, 0.13)),
    ]))
}

pub(super) fn bile(s: u32) -> Vec<f32> {
    let splash = sweep(&hiss(0.92, 975 + s), |t| 480.0 + 5400.0 * (-5.0 * t).exp());
    finish(mix(vec![
        (1.5, 0.0, strike(991 + s, 81.0, 0.103)),
        (1.3, 0.0, fade(splash, 0.002, 0.21)),
        (0.9, 0.025, squelch(0.52, 2.7, 1000 + s)),
        (0.41, 0.18, squelch(0.45, 1.2, 1019 + s)),
    ]))
}

pub(super) fn slag(s: u32) -> Vec<f32> {
    let steam = band(&hiss(1.7, s + 1081), 1900.0, 7400.0);
    finish(mix(vec![
        (1.0, 0.0, boom(0.45, 1091 + s * 9)),
        (0.65, 0.04, fade(steam, 0.082, 0.49)),
        (0.6, 0.13, strike(1135 + s, 208.0, 0.065)),
    ]))
}

pub(super) fn chime(s: u32) -> Vec<f32> {
    let f = 642.0 + 46.0 * s as f32;
    let mut ring = mix(vec![
        (0.76, 0.0, strike(1211 + s, 248.0, 0.04)),
        (0.72, 0.0, bell(f, 0.28)),
        (0.48, 0.0, bell(f + 6.5, 0.21)),
    ]);
    echo(&mut ring, 0.047, 0.25, 0.32);
    finish(ring)
}

pub(super) fn howl(s: u32) -> Vec<f32> {
    let wave = glide(
        0.86,
        |t| 81.0 + (326.0 + 43.0 * s as f32) * (-5.7 * t).exp(),
        sine,
    );
    let wind = sweep(&hiss(0.9, 1271 + s), |t| 480.0 + 1800.0 * (-3.7 * t).exp());
    finish(mix(vec![
        (1.0, 0.0, strike(1283 + s, 107.0, 0.076)),
        (0.72, 0.0, fade(wave, 0.007, 0.17)),
        (1.7, 0.004, fade(wind, 0.06, 0.21)),
    ]))
}

pub(super) fn splash(s: u32) -> Vec<f32> {
    let spray = sweep(&hiss(0.8, s + 590), |t| 700.0 + 3000.0 * (-t * 5.0).exp());
    finish(mix(vec![
        (0.74, 0.0, strike(s + 1310, 124.0, 0.039)),
        (1.7, 0.0, fade(spray, 0.03, 0.2)),
        (0.46, 0.086, squelch(0.32, 1.33, s + 1350)),
    ]))
}

pub(super) fn flame(s: u32) -> Vec<f32> {
    let fire = sweep(&hiss(0.9, s + 180), |t| {
        900.0 + 500.0 * (t * 31.0).sin() + 300.0 * (t * 47.0).sin()
    });
    finish(mix(vec![
        (0.9, 0.0, strike(s + 1370, 93.0, 0.034)),
        (1.7, 0.0, fade(fire, 0.027, 0.3)),
    ]))
}
