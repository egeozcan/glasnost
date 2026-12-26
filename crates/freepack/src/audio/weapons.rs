//! Weapon reports. The first few milliseconds carry the shot, then the
//! mechanism, exhaust or discharge tells you which weapon fired.

use super::{Dice, RATE, TAU, band, crush, fade, glide, hiss, low, mix, murmur, sine, sweep, tone};

/// Band output of a state-variable filter. Sweep the centre frequency
/// for a whistle or an opening valve. Higher Q gives a narrower ring.
fn resonance(input: &[f32], q: f32, hz: impl Fn(f32) -> f32) -> Vec<f32> {
    let (mut band, mut low) = (0.0, 0.0);
    input
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let g = (TAU * 0.5 * hz(i as f32 / RATE) / RATE).tan();
            let v = (band + g * (x - low)) / (1.0 + g * (g + 1.0 / q));
            let w = low + g * v;
            band = 2.0 * v - band;
            low = 2.0 * w - low;
            v
        })
        .collect()
}

fn reflect(out: &mut [f32], source: &[f32], time: f32, gain: f32) {
    let start = (time * RATE) as usize;
    for (v, echo) in out.iter_mut().skip(start).zip(source) {
        *v += echo * gain;
    }
}

/// Drive the close sound hard. Dark, scattered reflections put
/// the guns in the same open space without repeating the sharp transient.
fn report(mut dry: Vec<f32>, space: f32) -> Vec<f32> {
    crush(&mut dry, 1.32);
    let mut out = band(&dry, 48.0, 8100.0);
    let distant = band(&out, 145.0, 2900.0);
    let mut dice = Dice::new(723);
    for tap in 0..48 {
        let t = (tap as f32 + dice.roll()) / 48.0;
        let at = 0.024 + t * (0.21 + space * 0.18);
        let gain = (0.18 + 0.09 * space) * (-2.6 * t).exp() * (2.0 * dice.roll() - 1.0);
        reflect(&mut out, &distant, at, gain);
    }
    // Let even the shortest burst release its channel cleanly.
    let release = 0.022 * RATE;
    for (i, v) in out.iter_mut().rev().take(release as usize).enumerate() {
        *v *= i as f32 / release;
    }
    out
}

/// Muzzle pressure followed by turbulent gas. Larger bores speak lower
/// and vent longer. The pressure wave dies within a few cycles so that
/// the ringing barrel and the noise carry the tail.
fn blast(seed: u32, hz: f32, decay: f32) -> Vec<f32> {
    let hz = hz * (0.93 + 0.14 * Dice::new(seed).roll());
    let air = hiss(5.0 * decay, seed);
    let body = resonance(&air, 1.45, |t| hz * (1.0 + 1.15 * (-54.0 * t).exp()));
    let gas = sweep(&air, |t| hz * 2.7 + 5800.0 * (-3.8 * t / decay).exp());
    let pressure = glide(
        6.0 / hz,
        |t| hz * (0.76 + 1.6 * (-t * hz * 0.84).exp()),
        sine,
    );
    let mut b = mix(vec![
        (0.95, 0.0, fade(pressure, 0.0007, 1.45 / hz)),
        (2.9, 0.0, fade(gas, 0.0006, decay * 0.73)),
        (1.3, 0.003, fade(body, 0.005, decay)),
    ]);
    crush(&mut b, 1.45);
    b
}

/// A spring and a steel bolt hitting a stop.
fn action(seed: u32, hz: f32) -> Vec<f32> {
    let strike = band(&hiss(0.083, seed), 620.0, 7800.0);
    let mut parts = vec![(1.4, 0.0, fade(strike, 0.0004, 0.004))];
    for ratio in [1.0, 1.37, 2.63, 4.12] {
        let ring = glide(0.12, |_| hz * ratio, sine);
        parts.push((0.22, 0.0, fade(ring, 0.0007, 0.022 / ratio.sqrt())));
    }
    mix(parts)
}

/// A short automatic burst. Leave air between the shots, vary the
/// action and the strength of each round, then let the last bolt close.
fn burst(seed: u32, times: &[f32], hz: f32, decay: f32) -> Vec<f32> {
    let mut dice = Dice::new(seed);
    let mut parts = Vec::new();
    for (i, &time) in times.iter().enumerate() {
        let at = time * (0.975 + 0.05 * dice.roll());
        let pitch = hz * (0.94 + 0.12 * dice.roll());
        let gain = if i == 0 {
            1.0
        } else {
            0.68 + 0.24 * dice.roll()
        };
        let shot = seed + i as u32;
        let crack = resonance(&hiss(0.066, shot + 21), 1.7, |_| pitch * 7.4);
        parts.push((0.89 * gain, at, blast(shot, pitch, decay)));
        parts.push((0.97 * gain, at + 0.001, fade(crack, 0.0004, 0.009)));
        parts.push((0.24, at + 0.016, action(shot + 7, pitch * 4.1)));
        parts.push((0.16, at + 0.043, action(shot + 11, pitch * 2.7)));
    }
    let mut dry = mix(parts);
    // A quieter slapback from across the street, just audible between rounds.
    let slap = band(&dry, 310.0, 3100.0);
    dry.resize(dry.len() + (0.13 * RATE) as usize, 0.0);
    for (time, gain) in [(0.081, 0.23), (0.096, -0.15), (0.121, 0.12)] {
        reflect(&mut dry, &slap, time, gain);
    }
    report(dry, 0.36)
}

pub(super) fn stub(take: u32) -> Vec<f32> {
    burst(100 + take * 17, &[0.0, 0.079, 0.164], 274.0, 0.026)
}

pub(super) fn rattle(take: u32) -> Vec<f32> {
    burst(200 + take * 17, &[0.0, 0.051, 0.101, 0.153], 186.0, 0.025)
}

pub(super) fn flak(take: u32) -> Vec<f32> {
    burst(300 + take * 17, &[0.0, 0.112], 128.0, 0.063)
}

/// A single discharge. Twin guns already fire twice in the rules. Give
/// the returning breech its own much smaller pair of metal knocks.
fn cannon(seed: u32, hz: f32, decay: f32, recoil: f32) -> Vec<f32> {
    let air = hiss(5.0 * decay, seed + 3);
    let roll = resonance(&air, 1.4, |t| hz * (1.15 + 1.8 * (-16.0 * t).exp()));
    let bark = band(&hiss(0.19, seed + 4), 550.0, 4800.0);
    let slide = band(&air, 380.0, 2400.0);
    mix(vec![
        (1.2, 0.0, blast(seed, hz, decay * 0.65)),
        (1.3, 0.004, fade(bark, 0.001, 0.018)),
        (3.3, 0.012, fade(roll, 0.019, decay * 1.03)),
        (0.45, 0.026, fade(slide, 0.04, decay * 0.58)),
        (0.39, recoil, action(seed + 1, hz * 4.3)),
        (0.24, recoil + 0.042, action(seed + 2, hz * 6.7)),
    ])
}

pub(super) fn shell(take: u32) -> Vec<f32> {
    report(cannon(400 + 7 * take, 112.0, 0.123, 0.134), 0.78)
}

pub(super) fn heavy(take: u32) -> Vec<f32> {
    let seed = 500 + 7 * take;
    let mut dice = Dice::new(seed);
    let pitch = 48.0 + 9.0 * dice.roll();
    let concussion = glide(0.38, |t| pitch + 74.0 * (-37.0 * t).exp(), sine);
    let recoil = band(&hiss(0.34, seed + 5), 170.0, 1250.0);
    let dry = mix(vec![
        (
            1.0,
            0.0,
            cannon(seed, 71.0, 0.183, 0.196 + 0.04 * dice.roll()),
        ),
        (
            0.79,
            0.004 + 0.009 * dice.roll(),
            fade(concussion, 0.009, 0.083),
        ),
        (0.85, 0.145, fade(recoil, 0.045, 0.069)),
    ]);
    report(dry, 1.0)
}

pub(super) fn rivet(take: u32) -> Vec<f32> {
    let seed = 600 + 7 * take;
    let steel = resonance(&hiss(0.32, seed + 5), 19.0, |_| 780.0 + take as f32 * 33.0);
    let dry = mix(vec![
        (1.0, 0.0, cannon(seed, 165.0, 0.079, 0.092)),
        (0.8, 0.007, fade(steel, 0.002, 0.052)),
        (0.48, 0.012, action(seed + 6, 1250.0)),
    ]);
    report(dry, 0.55)
}

pub(super) fn mortar(take: u32) -> Vec<f32> {
    let seed = 700 + 5 * take;
    let pitch = 115.0 + 18.0 * Dice::new(seed).roll();
    let tube = glide(0.28, |t| pitch + 156.0 * (-19.0 * t).exp(), sine);
    let air = hiss(0.62, seed + 1);
    let flight = resonance(&air, 7.0, |t| 440.0 + 920.0 * (-4.2 * t).exp());
    let dry = mix(vec![
        (1.1, 0.0, low(&blast(seed, 98.0, 0.085), 2100.0)),
        (0.72, 0.0, fade(tube, 0.002, 0.061)),
        (0.32, 0.028, fade(flight, 0.053, 0.112)),
    ]);
    report(dry, 0.78)
}

/// The igniter pops, the motor opens up, then the jet recedes.
pub(super) fn missile(take: u32) -> Vec<f32> {
    let seed = 800 + take * 5;
    let air = hiss(0.78, seed);
    let jet = sweep(&air, |t| {
        540.0 + 7800.0 * (1.0 - (-28.0 * t).exp()) * (-4.2 * t).exp()
    });
    let whine = resonance(&air, 9.0, |t| {
        370.0 + 2230.0 * (1.0 - (-15.0 * t).exp()) * (-3.9 * t).exp()
    });
    let dry = mix(vec![
        (0.78, 0.0, blast(seed + 1, 142.0, 0.042)),
        (1.7, 0.008, fade(jet, 0.074, 0.17)),
        (0.4, 0.021, fade(whine, 0.093, 0.173)),
    ]);
    report(dry, 0.48)
}

pub(super) fn torch(take: u32) -> Vec<f32> {
    let seed = 850 + take * 5;
    let mut roar = sweep(&hiss(0.64, seed), |t| {
        970.0 + 440.0 * sine(7.7 * t) + 380.0 * sine(11.9 * t)
    });
    for (i, v) in roar.iter_mut().enumerate() {
        let t = i as f32 / RATE;
        *v *= 1.0 + 0.32 * sine(21.3 * t) + 0.19 * sine(36.8 * t);
    }
    let spray = band(&hiss(0.48, seed + 1), 1200.0, 6800.0);
    let dry = mix(vec![
        (0.64, 0.0, blast(seed + 2, 103.0, 0.047)),
        (2.9, 0.0, fade(roar, 0.058, 0.195)),
        (0.4, 0.014, fade(spray, 0.031, 0.154)),
    ]);
    report(dry, 0.34)
}

/// The bomb rack unlatches before the whistle falls away.
pub(super) fn bomb(take: u32) -> Vec<f32> {
    let seed = 900 + take * 5;
    let pitch = |t: f32| 370.0 + (1370.0 + take as f32 * 80.0) * (-2.4 * t).exp();
    let wind = hiss(0.87, seed);
    let whistle = resonance(&wind, 24.0, pitch);
    let fin = glide(0.87, |t| pitch(t) + 14.0 * sine(19.0 * t), sine);
    let dry = mix(vec![
        (0.85, 0.0, action(seed + 1, 445.0)),
        (0.47, 0.036, action(seed + 2, 840.0)),
        (0.24, 0.016, fade(whistle, 0.108, 0.21)),
        (0.17, 0.016, fade(fin, 0.11, 0.18)),
        (0.64, 0.0, fade(low(&wind, 1650.0), 0.071, 0.21)),
    ]);
    report(dry, 0.42)
}

/// A ragged electrical discharge. The current keeps its low buzz while
/// the arc breaks and strikes again at uneven intervals.
fn current(seed: u32, hz: f32, decay: f32) -> Vec<f32> {
    let mut dice = Dice::new(seed);
    let mut next = 0.0;
    let mut contact = 1.0;
    let mut phase = 0.0;
    let buzz = tone(decay * 4.4, |t| {
        if t >= next {
            next = t + 0.002 + 0.024 * dice.roll();
            contact = if dice.roll() < 0.32 { 0.07 } else { 1.0 };
        }
        phase += hz * (1.0 + 0.16 * sine(17.3 * t)) / RATE;
        let edge = sine(phase + 0.22 * sine(phase * 3.03));
        let spark = (dice.roll() - 0.5) * (0.36 + edge.abs());
        0.16 * sine(phase) + contact * (0.44 * edge + spark)
    });
    fade(buzz, 0.001, decay)
}

/// A ray has a bright, unstable leading edge that settles into a
/// narrower ringing band. Sweep the noisy and pitched parts together.
fn ray(seed: u32, from: f32, to: f32, decay: f32) -> Vec<f32> {
    let mut dice = Dice::new(seed);
    let detune = 0.975 + 0.05 * dice.roll();
    let hz = |t: f32| {
        (to + (from - to) * (-2.4 * t / decay).exp())
            * (detune + 0.023 * sine(33.0 * t) + 0.014 * sine(61.0 * t))
    };
    let mut phase = 0.0;
    let carrier = tone(decay * 4.5, |t| {
        phase += hz(t) / RATE;
        let grit = 0.06 + 0.31 * (-1.6 * t / decay).exp();
        sine(phase + grit * sine(1.47 * phase)) + 0.43 * sine(phase * 2.013)
    });
    let corona = resonance(&hiss(decay * 4.5, seed), 5.0, |t| 1.74 * hz(t));
    fade(
        mix(vec![(0.42, 0.0, carrier), (0.79, 0.0, corona)]),
        0.002,
        decay,
    )
}

pub(super) fn pulse(take: u32) -> Vec<f32> {
    let seed = 1000 + take * 5;
    let dry = mix(vec![
        (0.9, 0.0, blast(seed, 339.0, 0.027)),
        (1.0, 0.001, ray(seed + 1, 2370.0, 405.0, 0.056)),
        (0.23, 0.038, action(seed + 2, 960.0)),
    ]);
    report(dry, 0.25)
}

pub(super) fn bolt(take: u32) -> Vec<f32> {
    let seed = 1050 + take * 5;
    let dry = mix(vec![
        (1.0, 0.0, blast(seed, 127.0, 0.082)),
        (1.15, 0.004, ray(seed + 1, 1230.0, 164.0, 0.103)),
        (0.51, 0.022, current(seed + 2, 171.0, 0.084)),
    ]);
    report(dry, 0.62)
}

pub(super) fn arc(take: u32) -> Vec<f32> {
    let seed = 1100 + take * 5;
    let dry = mix(vec![
        (0.84, 0.0, blast(seed, 206.0, 0.044)),
        (0.86, 0.0, current(seed + 1, 163.0, 0.091)),
        (0.94, 0.003, ray(seed + 2, 290.0, 1450.0, 0.092)),
    ]);
    report(dry, 0.38)
}

/// Two rays converge in pitch.
pub(super) fn beam(take: u32) -> Vec<f32> {
    let seed = 1150 + take * 5;
    let dry = mix(vec![
        (0.82, 0.0, blast(seed, 190.0, 0.056)),
        (1.0, 0.0, ray(seed + 1, 1870.0, 692.0, 0.132)),
        (0.67, 0.007, ray(seed + 2, 320.0, 705.0, 0.118)),
    ]);
    report(dry, 0.44)
}

/// The hotter lance adds a high glassy ring.
pub(super) fn sun(take: u32) -> Vec<f32> {
    let seed = 1200 + take * 5;
    let glass = resonance(&hiss(0.73, seed), 35.0, |_| 1940.0);
    let dry = mix(vec![
        (0.97, 0.0, blast(seed + 1, 106.0, 0.092)),
        (0.84, 0.0, ray(seed + 2, 440.0, 982.0, 0.17)),
        (0.69, 0.003, ray(seed + 3, 2270.0, 487.0, 0.182)),
        (0.15, 0.017, fade(glass, 0.039, 0.129)),
    ]);
    report(dry, 0.64)
}

/// The siege lens snaps on, then splits into two rays an octave apart.
pub(super) fn lens(take: u32) -> Vec<f32> {
    let seed = 1250 + take * 5;
    let dry = mix(vec![
        (0.97, 0.0, current(seed, 213.0, 0.145)),
        (1.0, 0.0, ray(seed + 1, 470.0, 2040.0, 0.048)),
        (1.1, 0.046, blast(seed + 2, 89.0, 0.139)),
        (0.91, 0.046, ray(seed + 3, 2090.0, 302.0, 0.217)),
        (0.62, 0.059, ray(seed + 4, 1760.0, 604.0, 0.18)),
    ]);
    report(dry, 0.94)
}

pub(super) fn jolt(take: u32) -> Vec<f32> {
    let seed = 1300 + take * 5;
    let dry = mix(vec![
        (0.68, 0.0, blast(seed, 147.0, 0.038)),
        (1.32, 0.0, current(seed + 1, 108.0, 0.17)),
        (0.96, 0.033, current(seed + 2, 324.0, 0.128)),
        (0.76, 0.144, ray(seed + 3, 1750.0, 183.0, 0.055)),
    ]);
    report(dry, 0.65)
}

/// A thorn leaves a puff of compressed air and a short, thin zip.
pub(super) fn thorn(take: u32) -> Vec<f32> {
    let seed = 1400 + take * 5;
    let air = hiss(0.26, seed);
    let dart = resonance(&air, 14.0, |t| 650.0 + 2890.0 * (-24.0 * t).exp());
    let dry = mix(vec![
        (0.83, 0.0, blast(seed + 1, 382.0, 0.022)),
        (0.59, 0.0, action(seed + 2, 1390.0)),
        (0.46, 0.006, fade(dart, 0.008, 0.049)),
        (0.65, 0.0, fade(band(&air, 2100.0, 7100.0), 0.012, 0.043)),
    ]);
    report(dry, 0.19)
}

/// A throat opening under pressure. Irregular pulses of air through the
/// two resonances sound rougher than a pitched oscillator on its own.
fn throat(seed: u32, hz: f32, decay: f32) -> Vec<f32> {
    let mut air = hiss(decay * 4.7, seed);
    let mut phase = 0.0;
    for (i, v) in air.iter_mut().enumerate() {
        let t = i as f32 / RATE;
        phase += hz * (0.79 + 0.53 * (-t / decay).exp() + 0.21 * sine(16.0 * t)) / RATE;
        *v *= 0.23 + sine(phase).max(0.0);
    }
    let chest = resonance(&air, 2.4, |t| hz * (2.3 + 4.7 * (-3.0 * t / decay).exp()));
    let mouth = resonance(&air, 4.1, |t| hz * (6.2 + 5.3 * sine(7.7 * t)));
    fade(
        mix(vec![(2.8, 0.0, chest), (1.22, 0.0, mouth)]),
        0.003,
        decay,
    )
}

pub(super) fn spore(take: u32) -> Vec<f32> {
    let seed = 1500 + take * 5;
    let air = hiss(0.55, seed);
    let vent = resonance(&air, 3.5, |t| 2080.0 - 1610.0 * (-13.0 * t).exp());
    let dry = mix(vec![
        (1.24, 0.0, throat(seed + 1, 111.0, 0.071)),
        (0.46, 0.018, fade(vent, 0.048, 0.103)),
        (0.45, 0.0, fade(band(&air, 800.0, 6200.0), 0.012, 0.076)),
    ]);
    report(dry, 0.39)
}

/// The main slug tears free first. Smaller drops separate at different
/// times, each with a brief rising squeak and a splash of spray.
fn acid(seed: u32, hz: f32, decay: f32) -> Vec<f32> {
    let spray = band(&hiss(4.5 * decay, seed), 650.0, 4800.0);
    let mut parts = vec![
        (1.0, 0.0, blast(seed + 1, hz * 1.33, decay * 0.56)),
        (1.26, 0.004, throat(seed + 2, hz, decay)),
        (0.58, 0.009, fade(spray, 0.008, decay * 0.86)),
    ];
    let mut dice = Dice::new(seed);
    for _ in 0..14 {
        let at = dice.roll() * 2.1 * decay;
        let f = hz * (2.2 + 7.0 * dice.roll());
        let drop = glide(0.057, |t| f * (1.0 + 29.0 * t), sine);
        parts.push((0.31, at, fade(drop, 0.003, 0.011)));
    }
    report(mix(parts), 0.54)
}

pub(super) fn spit(take: u32) -> Vec<f32> {
    acid(1600 + take * 5, 116.0, 0.089)
}

pub(super) fn bile(take: u32) -> Vec<f32> {
    acid(1650 + take * 5, 63.0, 0.154)
}

pub(super) fn bite(take: u32) -> Vec<f32> {
    let seed = 1700 + take * 5;
    let snap = band(&hiss(0.15, seed), 320.0, 5200.0);
    let dry = mix(vec![
        (1.0, 0.0, throat(seed + 1, 79.0, 0.074)),
        (1.5, 0.04, fade(snap, 0.001, 0.024)),
        (0.7, 0.055, action(seed + 2, 490.0)),
        (0.41, 0.087, action(seed + 3, 370.0)),
    ]);
    report(dry, 0.17)
}

pub(super) fn chant(take: u32) -> Vec<f32> {
    let seed = 1800 + take * 5;
    let voices = murmur(0.53, &[164.8, 246.9, 329.6, 493.9], seed);
    let dry = mix(vec![
        (0.94, 0.0, throat(seed + 1, 93.0, 0.106)),
        (1.38, 0.0, fade(voices, 0.048, 0.205)),
    ]);
    report(dry, 0.64)
}

pub(super) fn shriek(take: u32) -> Vec<f32> {
    let seed = 1900 + take * 5;
    let air = hiss(0.73, seed);
    let pitch = |t: f32| 1390.0 - 970.0 * (-31.0 * t).exp() - 1150.0 * t + 93.0 * sine(32.0 * t);
    let cry = resonance(&air, 17.0, pitch);
    let rasp = glide(0.71, pitch, |p| sine(p + 0.21 * sine(3.0 * p)));
    let dry = mix(vec![
        (1.17, 0.0, throat(seed + 1, 137.0, 0.133)),
        (0.52, 0.0, fade(cry, 0.031, 0.154)),
        (0.36, 0.0, fade(rasp, 0.018, 0.136)),
    ]);
    report(dry, 0.7)
}
