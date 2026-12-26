//! The band. Each sound is made once per pitch, articulation and take,
//! then played like a sample. The drums use different takes for rolls.

use super::super::{
    Dice, RATE, TAU, band, crush, fade, glide, hiss, level, mix, saw, sine, sweep, tone,
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Voice {
    Kick,
    Snare,
    Field,
    Tom,
    Hat,
    Open,
    Crash,
    Iron,
    Piston,
    Rise,
    Bass,
    Chug,
    Power,
    Solo,
    Twang,
    Horn,
    Strings,
    Choir,
    Acid,
    Keys,
    Pulse,
}

use Voice::*;

/// A two-pole filter for the guitar cabinet and the drum heads.
fn filter(b: &mut [f32], rate: f32, hz: f32, q: f32, high: bool) {
    let (sin, cos) = (TAU * hz / rate).sin_cos();
    let a = sin / (2.0 * q);
    let sign = if high { -1.0 } else { 1.0 };
    let k = (1.0 - sign * cos) / (2.0 * (1.0 + a));
    let (p, r) = (2.0 * cos / (1.0 + a), (a - 1.0) / (a + 1.0));
    let (mut x, mut y) = (0.0, 0.0);
    for v in b {
        let w = k * *v;
        *v = w + x;
        x = 2.0 * sign * w + p * *v + y;
        y = w + r * *v;
    }
}

/// Different shells, tunings and damping for the rock, breakbeat and
/// slower industrial tracks.
#[derive(Clone, Copy)]
pub(super) enum Kit {
    Live,
    Breaks,
    Heavy,
    Dry,
}

fn drums(voice: Voice, kit: Kit, f: f32, seed: u32) -> Vec<f32> {
    let (kick, snare, decay, drive) = match kit {
        Kit::Live => (56.0, 172.0, 0.072, 1.65),
        Kit::Breaks => (63.0, 204.0, 0.045, 2.4),
        Kit::Heavy => (49.0, 147.0, 0.093, 1.9),
        Kit::Dry => (52.0, 222.0, 0.041, 1.3),
    };
    let grit = |secs: f32, lo, hi| band(&hiss(secs, seed), lo, hi);
    let thud = |pitch, drop, tail: f32| {
        let body = glide(tail * 6.0, |t| pitch + drop * (-66.0 * t).exp(), sine);
        fade(body, 0.001, tail)
    };
    let mut dice = Dice::new(seed);
    match voice {
        Kick => {
            let mut k = mix(vec![
                (1.0, 0.0, thud(kick, 136.0, decay * 0.67 + 0.037)),
                (0.53, 0.0, thud(kick * 1.77, 104.0, 0.029)),
                (0.74, 0.002, fade(grit(0.1, 120.0, 970.0), 0.002, 0.021)),
                (1.2, 0.0, fade(grit(0.05, 1650.0, 5300.0), 0.0004, 0.007)),
            ]);
            crush(&mut k, drive);
            k
        }
        Snare | Field => {
            let tight = voice == Field;
            let pitch = if tight { 255.0 } else { snare } * (0.96 + 0.08 * dice.roll());
            let ring = if tight { 0.033 } else { decay };
            // Stick, head, rattling wires and a second bounce on the field drum.
            let mut wires = grit(0.51, 1150.0, if tight { 8400.0 } else { 6200.0 });
            for (i, v) in wires.iter_mut().enumerate() {
                let t = i as f32 / RATE;
                *v *= 1.0 + 0.48 * sine(t * pitch * 1.83) + 0.24 * sine(t * pitch * 3.08);
            }
            let mut s = mix(vec![
                (1.15, 0.0, thud(pitch, 131.0, ring)),
                (0.55, 0.0, thud(pitch * 1.59, 105.0, ring * 0.69)),
                (0.39, 0.002, thud(pitch * 2.16, 59.0, ring * 0.62)),
                (1.3, 0.0, fade(grit(0.065, 710.0, 6500.0), 0.0004, 0.012)),
                (0.83, 0.013, fade(grit(0.3, 370.0, 2400.0), 0.005, ring)),
                (1.13, 0.003, fade(wires, 0.005, ring * 1.09)),
            ]);
            if tight {
                let bounce = (0.026 * RATE) as usize;
                for i in (bounce..s.len()).rev() {
                    s[i] += s[i - bounce] * 0.48;
                }
            }
            crush(&mut s, drive);
            s
        }
        Tom => mix(vec![
            (1.0, 0.0, thud(f, 80.0, 0.115)),
            (0.45, 0.001, thud(f * 1.57, 55.0, 0.076)),
            (1.15, 0.0, fade(grit(0.16, 300.0, 5100.0), 0.001, 0.023)),
        ]),
        Hat | Open | Crash | Rise => {
            let (ring, edge) = match voice {
                Hat => (0.017 + decay * 0.09, 5400.0),
                Open => (0.088 + decay * 0.34, 4580.0),
                _ => (0.42, 3030.0),
            };
            let mut metal = hiss(5.0 * ring, seed);
            // Inharmonic pairs beating against the noise of the cymbal.
            for hz in [2710.0, 3407.0, 4176.0, 5162.0, 6731.0] {
                let offset = dice.roll() * 32.0;
                for (i, v) in metal.iter_mut().enumerate() {
                    let t = i as f32 / RATE;
                    *v += 0.12 * sine((hz + offset) * t + 0.43 * sine(t * hz * 0.29));
                }
            }
            filter(&mut metal, RATE, edge, 0.9, true);
            let mut sound = fade(metal, if voice == Crash { 0.009 } else { 0.001 }, ring);
            if voice == Rise {
                sound.reverse();
            }
            sound
        }
        Iron => {
            // Strike a hollow length of steel. The shorter modes die first.
            let mut parts = vec![(1.45, 0.0, fade(grit(0.19, 840.0, 7600.0), 0.001, 0.024))];
            for ratio in [1.0, 1.27, 2.73, 4.12, 6.55, 9.18, 12.57, 16.3, 19.2] {
                let hz = f * ratio;
                let v = glide(0.62, |_| hz, sine);
                let rattle = glide(0.52, |_| hz * 1.017, sine);
                let ring = 0.18 / ratio.sqrt();
                parts.push((0.21, 0.0, fade(v, 0.001, ring)));
                parts.push((0.17, 0.016, fade(rattle, 0.002, ring * 0.8)));
            }
            let mut sound = mix(parts);
            filter(&mut sound, RATE, 575.0, 0.73, true);
            crush(&mut sound, 2.1);
            sound
        }
        Piston => {
            let vent = sweep(&grit(0.48, 690.0, 8500.0), |t| {
                560.0 + 5400.0 * (-5.0 * t).exp()
            });
            mix(vec![
                (0.8, 0.0, thud(112.0, 102.0, 0.033)),
                (1.15, 0.0, fade(grit(0.1, 630.0, 3400.0), 0.0005, 0.016)),
                (1.26, 0.056, fade(vent, 0.027, 0.12)),
            ])
        }
        _ => unreachable!(),
    }
}

/// A pluck at a fraction of the string length, heard through a pickup
/// near the bridge. The stiff string's high partials run slightly sharp
/// and decay faster. A palm mute damps them within a few cycles.
fn string(out: &mut [f32], pitch: f32, pick: f32, mute: bool) {
    let rate = RATE * 2.0;
    for h in 1..=44 {
        let n = h as f32;
        let hz = pitch * n * (1.0 + 0.000038 * n * n);
        if hz >= rate * 0.43 {
            break;
        }
        let gain = sine(n * pick * 0.5) * sine(n * 0.064) / n;
        let decay = if mute {
            16.0 + n * 1.68
        } else {
            1.65 + n * 0.34
        };
        let loss = (-decay / rate).exp();
        let (s, c) = (TAU * hz / rate).sin_cos();
        // Damped oscillator, rotating once per period.
        let (a, b) = (n * n * pick * 0.056).sin_cos();
        let (mut x, mut y) = (gain * b, gain * a);
        for v in &mut *out {
            *v += y;
            (x, y) = (loss * (c * x - s * y), loss * (s * x + c * y));
        }
    }
}

/// Two separate performances of each power chord. Run the amp at twice
/// the output rate, then roll off the top before downsampling.
fn guitar(voice: Voice, f: f32, gate: f32, take: u32) -> Vec<f32> {
    let rate = RATE * 2.0;
    let muted = voice == Chug;
    let solo = voice == Solo;
    let mut d = Dice::new(take);
    let length = if muted { gate.min(0.19) } else { gate };
    let mut amp = vec![0.0; ((length + 0.05) * rate) as usize];
    let pick = 0.095 + 0.15 * d.roll();
    let pitch = f * (0.995 + 0.01 * d.roll());
    string(&mut amp, pitch, pick, muted);
    if !solo && voice != Twang {
        let strum = (rate * (0.0015 + d.roll() * 0.0025)) as usize;
        string(&mut amp[strum..], pitch * 1.506, pick + 0.05, muted);
        if !muted {
            string(&mut amp[2 * strum..], pitch * 1.993, pick + 0.03, false);
        }
    }
    // A hard attack pulls the string briefly sharp. The lead instead
    // bends up into the note and adds vibrato once the attack has passed.
    let strings = amp;
    let mut pos = 0.0f32;
    let mut amp = Vec::with_capacity(strings.len());
    for i in 0..strings.len() {
        let t = i as f32 / rate;
        let j = pos as usize;
        let value = match strings.get(j..j + 2) {
            Some(pair) => pair[0] + (pair[1] - pair[0]) * pos.fract(),
            None => 0.0,
        };
        let scrape = if t < 0.045 {
            (d.roll() - 0.5) * 0.29 * (-t * 93.0).exp()
        } else {
            0.0
        };
        amp.push(value + scrape);
        pos += if solo {
            1.0 - 0.14 * (-t * 22.0).exp() + 0.014 * sine(t * 5.5) * (t * 3.1).min(1.0)
        } else {
            1.0 + 0.041 * (-26.0 * t).exp()
        };
    }
    if voice == Twang {
        filter(&mut amp, rate, 162.0, 0.79, true);
        filter(&mut amp, rate, 1650.0, 0.87, false);
        crush(&mut amp, 1.62);
        let clean = amp
            .into_iter()
            .step_by(2)
            .enumerate()
            .map(|(i, a)| a * (-(i as f32 / RATE) * 3.8).exp())
            .collect();
        return envelope(clean, 0.002, length);
    }
    // Tighten the bass before the preamp, then drive the second stage
    // with an emphasis on the scrape of the pick.
    filter(&mut amp, rate, 123.0, 0.76, true);
    crush(&mut amp, if solo { 4.0 } else { 14.0 });
    filter(&mut amp, rate, 165.0, 0.68, true);
    crush(&mut amp, if solo { 2.1 } else { 7.55 });
    filter(&mut amp, rate, 90.0, 0.91, true);
    filter(&mut amp, rate, 3990.0, 1.2, false);
    filter(&mut amp, rate, 5040.0, 0.77, false);
    let mut sound: Vec<_> = amp.into_iter().step_by(2).collect();
    // A cabinet's low thump and midrange dip.
    let mut bite = sound.clone();
    let mut body = sound.clone();
    filter(&mut bite, RATE, 1040.0, 0.70, true);
    filter(&mut bite, RATE, 3140.0, 0.86, false);
    filter(&mut body, RATE, 218.0, 1.07, false);
    for ((v, high), low) in sound.iter_mut().zip(bite).zip(body) {
        *v = (*v * 0.59 + high * 0.85 + low * 0.8).tanh();
    }
    envelope(sound, 0.001, length)
}

fn envelope(mut sound: Vec<f32>, attack: f32, gate: f32) -> Vec<f32> {
    let n = sound.len() as f32;
    for (i, v) in sound.iter_mut().enumerate() {
        let t = i as f32 / RATE;
        let release = ((n - i as f32) / (n - gate * RATE)).min(1.0);
        *v *= (t / attack).min(1.0) * release * release;
    }
    sound
}

fn synth(voice: Voice, f: f32, gate: f32, take: u32) -> Vec<f32> {
    match voice {
        Bass => {
            let mut low_end = glide(
                gate + 0.04,
                |t| f * (1.0 + 0.03 * (-55.0 * t).exp()),
                |p| {
                    0.79 * sine(p)
                        + 0.64 * sine(2.0 * p)
                        + 0.34 * sine(3.0 * p)
                        + 0.15 * sine(5.0 * p)
                },
            );
            let edge = glide(gate + 0.04, |_| f, saw);
            let edge = sweep(&edge, |t| 490.0 + 2040.0 * (-t * 23.0).exp());
            for (v, a) in low_end.iter_mut().zip(edge) {
                *v = (*v * 1.69 - a * 0.83).tanh();
            }
            envelope(low_end, 0.002, gate)
        }
        Horn | Strings | Choir => {
            let horn = voice == Horn;
            let length = gate + if horn { 0.14 } else { 0.4 };
            let mut d = Dice::new(take);
            let mut brass = vec![0.0; (length * RATE) as usize];
            for ratio in [0.992, 1.0, 1.006, 2.002] {
                let phase = d.roll();
                let osc = glide(
                    length,
                    |t| {
                        let scoop = if horn { 0.048 * (-t * 43.0).exp() } else { 0.0 };
                        f * ratio * (1.0 - scoop + 0.004 * sine(4.7 * t + phase))
                    },
                    |p| saw((p + phase).fract()),
                );
                for (v, a) in brass.iter_mut().zip(osc) {
                    *v += if ratio > 1.5 { a * 0.45 } else { a };
                }
            }
            if voice == Choir {
                // Three vowel resonances over the same bank of oscillators.
                let mut vowel = vec![0.0; brass.len()];
                for (hz, gain) in [(640.0, 1.0), (1110.0, 0.61), (2520.0, 0.23)] {
                    let mut formant = brass.clone();
                    filter(&mut formant, RATE, hz, 3.2, true);
                    filter(&mut formant, RATE, hz, 3.2, false);
                    for (v, a) in vowel.iter_mut().zip(formant) {
                        *v += a * gain;
                    }
                }
                return envelope(vowel, 0.24, gate);
            }
            let raw = sweep(&brass, |t| {
                if horn {
                    840.0 + 2360.0 * (t * 28.0).min(1.0) * (-t * 3.8).exp()
                } else {
                    1150.0 + 450.0 * sine(0.4 * t)
                }
            });
            envelope(raw, if horn { 0.029 } else { 0.19 }, gate)
        }
        Acid => {
            // Two detuned oscillators through a resonant, closing low pass.
            let mut a = glide(gate + 0.05, |_| f, saw);
            let b = glide(gate + 0.05, |_| f * 1.009, saw);
            let (mut lp, mut bp) = (0.0, 0.0);
            for (i, (v, b)) in a.iter_mut().zip(b).enumerate() {
                let t = i as f32 / RATE;
                let k = TAU / RATE * (240.0 + 2850.0 * (-t * 18.0).exp());
                lp += k * bp;
                bp += k * (*v + b * 0.62 - lp - 0.38 * bp);
                *v = (1.4 * lp).tanh();
            }
            envelope(a, 0.002, gate)
        }
        Keys | Pulse => {
            let keys = voice == Keys;
            let ratio = if keys { 3.0 } else { 2.005 };
            let tail = if keys { 0.45 } else { 0.095 };
            let raw = tone(gate + tail, |t| {
                let p = f * t;
                let modulator = sine(p * ratio) * (-t * 10.0).exp();
                let bell = sine(p + modulator * if keys { 0.13 } else { 0.34 });
                (bell + 0.26 * sine(p * 2.01)) * (-t / tail).exp()
            });
            envelope(raw, 0.003, gate)
        }
        _ => unreachable!(),
    }
}

pub(super) fn sample(voice: Voice, kit: Kit, key: i32, gate: f32, take: u32) -> Vec<f32> {
    let f = 440.0 * 2.0f32.powf((key - 69) as f32 / 12.0);
    let mut sound = match voice {
        Power | Chug | Solo | Twang => guitar(voice, f, gate, take),
        Bass | Horn | Strings | Choir | Acid | Keys | Pulse => synth(voice, f, gate, take),
        _ => drums(voice, kit, f, take),
    };
    level(&mut sound, 1.0);
    sound
}
