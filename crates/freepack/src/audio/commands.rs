//! The command set and the little switch heard as a unit opens its radio.

use super::{band, crush, fade, glide, hiss, low, mix, sine, soft_square};

/// A sprung contact, a short chirp through the receiver and a softer
/// mechanical return. The pitch can scoop up or down into place.
pub(crate) fn contact(hz: f32, bend: f32, seed: u32) -> Vec<f32> {
    let snap = band(&hiss(0.030, seed), 1300.0, 6700.0);
    let case = glide(0.048, |t| 285.0 + 630.0 * (-200.0 * t).exp(), sine);
    let chirp = glide(
        0.084,
        |t| hz * (1.0 + bend * (-95.0 * t).exp()),
        |p| sine(p) + 0.18 * sine(p * 2.0),
    );
    mix(vec![
        (0.74, 0.0, fade(snap, 0.0006, 0.003)),
        (0.51, 0.0, fade(case, 0.001, 0.009)),
        (0.42, 0.002, fade(chirp, 0.002, 0.019)),
        (
            0.19,
            0.015,
            fade(
                low(&hiss(0.034, seed.wrapping_add(1)), 2300.0),
                0.001,
                0.006,
            ),
        ),
    ])
}

/// Guard sets a two-position latch.
pub(super) fn guard(s: u32) -> Vec<f32> {
    mix(vec![
        (0.84, 0.0, contact(635.0, -0.18, s + 10)),
        (1.0, 0.082, contact(935.0, -0.12, s + 14)),
    ])
}

/// Stop lands on a single, damped clunk.
pub(super) fn stop(s: u32) -> Vec<f32> {
    let brake = glide(0.145, |t| 153.0 + 220.0 * (-89.0 * t).exp(), sine);
    mix(vec![
        (1.0, 0.0, contact(437.0, 0.78, s + 20)),
        (0.63, 0.003, fade(brake, 0.001, 0.026)),
    ])
}

/// Scatter breaks away in three quick, increasingly spaced ticks.
pub(super) fn scatter(s: u32) -> Vec<f32> {
    mix(vec![
        (1.0, 0.0, contact(780.0, -0.31, s + 30)),
        (0.88, 0.039, contact(1170.0, -0.32, s + 34)),
        (0.72, 0.097, contact(1560.0, -0.33, s + 38)),
    ])
}

/// A refused order buzzes twice, well below the confirmation tones.
pub(super) fn refused(s: u32) -> Vec<f32> {
    let buzz = |hz| {
        let b = glide(0.12, |t| hz + 38.0 * (-49.0 * t).exp(), soft_square);
        fade(low(&b, 1250.0), 0.004, 0.036)
    };
    let mut b = mix(vec![
        (1.0, 0.0, contact(375.0, 0.4, s + 40)),
        (0.48, 0.002, buzz(218.0)),
        (0.39, 0.084, buzz(162.0)),
    ]);
    crush(&mut b, 1.16);
    b
}

/// Hydraulic rams lift the yard and its feet lock, or the locks release
/// and the frame folds down. These play at the yard, after the order.
fn hydraulics(opening: bool, seed: u32) -> Vec<f32> {
    let motor = glide(
        0.39,
        |t| {
            if opening {
                175.0 + 490.0 * t
            } else {
                368.0 - 490.0 * t
            }
        },
        |p| sine(p) + 0.33 * sine(3.0 * p),
    );
    let air = band(&hiss(0.39, seed), 450.0, 3250.0);
    let at = if opening { 0.30 } else { 0.0 };
    let ram = if opening { 0.0 } else { 0.06 };
    let mut parts = vec![
        (0.25, ram, fade(motor, 0.095, 0.105)),
        (0.84, ram, fade(air, 0.073, 0.12)),
    ];
    for (i, hz) in [122.0, 99.0].into_iter().enumerate() {
        let foot = glide(0.14, |t| hz + 310.0 * (-94.0 * t).exp(), sine);
        let hit = at + 0.064 * i as f32;
        parts.push((0.94, hit, contact(4.0 * hz, 0.55, seed + 2 * i as u32)));
        parts.push((0.78, hit, fade(foot, 0.002, 0.031)));
    }
    mix(parts)
}

pub(super) fn deploy(s: u32) -> Vec<f32> {
    hydraulics(true, 51 + s)
}

pub(super) fn pack_up(s: u32) -> Vec<f32> {
    hydraulics(false, 61 + s)
}
