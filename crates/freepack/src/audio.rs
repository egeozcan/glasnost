//! The sound effects and music, made from noise and simple waves.

use glasnost_fmt::pcm::Pcm;

/// Samples per second.
pub const RATE: f32 = 22050.0;
const TAU: f32 = std::f32::consts::TAU;

/// A small random source.
#[derive(Clone, Debug)]
pub struct Dice(u32);

impl Dice {
    /// A source from a seed.
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(2_654_435_761) | 1)
    }
    /// A number from 0 to 1.
    pub fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / 16_777_216.0
    }
}

/// Scales a sound to a peak.
pub fn level(b: &mut [f32], peak: f32) {
    let top = b.iter().fold(1e-6f32, |a, v| a.max(v.abs()));
    b.iter_mut().for_each(|v| *v *= peak / top);
}

/// Overdrives a sound.
pub fn crush(b: &mut [f32], k: f32) {
    b.iter_mut().for_each(|v| *v = (*v * k).tanh());
}

/// Keeps what lies below a frequency.
pub fn low(b: &[f32], f: f32) -> Vec<f32> {
    sweep(b, |_| f)
}

/// A low pass whose edge moves with time in seconds.
fn sweep(b: &[f32], f: impl Fn(f32) -> f32) -> Vec<f32> {
    let (mut a, mut c) = (0.0, 0.0);
    b.iter()
        .enumerate()
        .map(|(i, v)| {
            let k = 1.0 - (-TAU * f(i as f32 / RATE).max(5.0) / RATE).exp();
            a += (v - a) * k;
            c += (a - c) * k;
            c
        })
        .collect()
}

/// Keeps what lies between two frequencies.
pub fn band(b: &[f32], lo: f32, hi: f32) -> Vec<f32> {
    let h = low(b, hi);
    let l = low(&h, lo);
    h.iter().zip(l).map(|(a, b)| a - b).collect()
}

/// Adds a tail of echoes: spacing in seconds, share, and how much of each
/// echo comes back.
pub fn echo(b: &mut Vec<f32>, gap: f32, share: f32, back: f32) {
    let dry = b.clone();
    let tail = (gap * 5.0 * RATE) as usize;
    b.resize(dry.len() + tail, 0.0);
    for (k, g) in [1.0f32, 1.31, 1.73].into_iter().enumerate() {
        let d = ((gap * g * RATE) as usize).max(1);
        let mut line = vec![0.0f32; b.len()];
        for i in d..b.len() {
            line[i] = dry.get(i - d).copied().unwrap_or(0.0) + line[i - d] * back;
        }
        let line = low(&line, 3800.0 - 700.0 * k as f32);
        for (o, w) in b.iter_mut().zip(line) {
            *o += w * share * 0.6;
        }
    }
}

/// A sound of a length made from a function of the time.
fn tone(secs: f32, mut f: impl FnMut(f32) -> f32) -> Vec<f32> {
    (0..(secs * RATE) as usize)
        .map(|i| f(i as f32 / RATE))
        .collect()
}

/// White noise.
fn hiss(secs: f32, seed: u32) -> Vec<f32> {
    let mut d = Dice::new(seed);
    tone(secs, |_| d.roll() * 2.0 - 1.0)
}

/// A wave whose frequency moves; `shape` maps the phase to a value.
fn glide(secs: f32, f: impl Fn(f32) -> f32, shape: impl Fn(f32) -> f32) -> Vec<f32> {
    let mut p = 0.0f32;
    tone(secs, |t| {
        p = (p + f(t) / RATE).fract();
        shape(p)
    })
}

fn sine(p: f32) -> f32 {
    (p * TAU).sin()
}
fn saw(p: f32) -> f32 {
    2.0 * p - 1.0
}
fn soft_square(p: f32) -> f32 {
    ((p * TAU).sin() * 3.0).tanh()
}

/// Multiplies by a rise and an exponential fall.
fn fade(mut b: Vec<f32>, rise: f32, fall: f32) -> Vec<f32> {
    let n = b.len();
    for (i, v) in b.iter_mut().enumerate() {
        let t = i as f32 / RATE;
        let end = ((n - i) as f32 / (0.008 * RATE)).min(1.0);
        *v *= (t / rise.max(1e-4)).min(1.0) * (-(t - rise).max(0.0) / fall).exp() * end;
    }
    b
}

/// Adds sounds: gain, start in seconds, sound.
fn mix(parts: Vec<(f32, f32, Vec<f32>)>) -> Vec<f32> {
    let n = parts
        .iter()
        .map(|p| (p.1 * RATE) as usize + p.2.len())
        .max()
        .unwrap_or(0);
    let mut out = vec![0.0; n];
    for (g, at, b) in parts {
        let o = (at * RATE) as usize;
        for (i, v) in b.iter().enumerate() {
            out[o + i] += g * v;
        }
    }
    out
}

/// Makes a sound loop without a seam.
fn seamless(b: Vec<f32>) -> Vec<f32> {
    let k = b.len() / 5;
    let n = b.len() - k;
    (0..n)
        .map(|i| {
            if i < k {
                let w = i as f32 / k as f32;
                b[i] * w.sqrt() + b[n + i] * (1.0 - w).sqrt()
            } else {
                b[i]
            }
        })
        .collect()
}

/// An explosion of a size from 0 to 1.
fn boom(size: f32, seed: u32) -> Vec<f32> {
    let secs = 0.7 + 1.9 * size;
    let body = sweep(&hiss(secs, seed), |t| {
        250.0 + 3600.0 * (-t * (9.0 - 5.0 * size)).exp()
    });
    let crack = fade(band(&hiss(0.12, seed + 1), 900.0, 7000.0), 0.001, 0.025);
    let thump = fade(
        glide(
            secs,
            |t| 34.0 + (95.0 - 30.0 * size) * (-t * 9.0).exp(),
            sine,
        ),
        0.004,
        0.16 + 0.30 * size,
    );
    let mut d = Dice::new(seed + 2);
    let bits = tone(secs, |t| {
        if d.roll() < 0.0016 * (1.0 - t / secs) {
            d.roll() * 2.0 - 1.0
        } else {
            0.0
        }
    });
    let bits = fade(band(&bits, 700.0, 5000.0), 0.15, 0.5 + size);
    let mut b = mix(vec![
        (2.4, 0.0, fade(body, 0.003, 0.14 + 0.42 * size)),
        (0.7, 0.0, crack),
        (1.3, 0.0, thump),
        (3.0, 0.0, bits),
    ]);
    crush(&mut b, 1.8);
    echo(&mut b, 0.07 + 0.05 * size, 0.22, 0.45);
    b
}

/// A gun's report: brightness and weight from 0 to 1.
fn bang(bright: f32, weight: f32, seed: u32) -> Vec<f32> {
    let secs = 0.18 + 0.55 * weight;
    let crack = fade(
        band(&hiss(0.05, seed), 1500.0 + 1500.0 * bright, 9000.0),
        0.0005,
        0.010,
    );
    let body = fade(
        sweep(&hiss(secs, seed + 3), |t| {
            500.0 + (1500.0 + 2500.0 * bright) * (-t * 30.0).exp()
        }),
        0.001,
        0.03 + 0.10 * weight,
    );
    let thump = fade(
        glide(secs, |t| 48.0 + 130.0 * (-t * 30.0).exp(), sine),
        0.001,
        0.03 + 0.11 * weight,
    );
    let mut b = mix(vec![
        (0.8, 0.0, crack),
        (2.2, 0.0, body),
        (0.4 + 1.2 * weight, 0.0, thump),
    ]);
    crush(&mut b, 2.2);
    echo(&mut b, 0.055, 0.12 + 0.10 * weight, 0.35);
    b
}

/// A beam: a chord that slides, for the Compact.
fn beam(secs: f32, from: f32, to: f32, seed: u32) -> Vec<f32> {
    let f = move |t: f32| to + (from - to) * (-t * 7.0 / secs).exp();
    let a = glide(secs, f, saw);
    let b = glide(secs, move |t| f(t) * 1.503, sine);
    let c = glide(secs, move |t| f(t) * 2.007 + 30.0 * (t * 160.0).sin(), sine);
    let h = band(&hiss(secs, seed), 3000.0, 8000.0);
    let mut o = fade(
        mix(vec![
            (0.45, 0.0, low(&a, 4200.0)),
            (0.5, 0.0, b),
            (0.4, 0.0, c),
            (0.35, 0.0, h),
        ]),
        0.004,
        secs * 0.32,
    );
    echo(&mut o, 0.06, 0.25, 0.4);
    o
}

/// A wet spit, for the Choir.
fn squelch(secs: f32, deep: f32, seed: u32) -> Vec<f32> {
    let mut d = Dice::new(seed);
    let mut parts = vec![(
        1.2,
        0.0,
        fade(
            sweep(&hiss(secs, seed + 9), |t| {
                300.0 + 2600.0 * (-t * 14.0).exp()
            }),
            0.004,
            secs * 0.2,
        ),
    )];
    for _ in 0..7 {
        let (at, f) = (d.roll() * secs * 0.6, (240.0 + 700.0 * d.roll()) / deep);
        let up = 1.0 + 2.2 * d.roll();
        parts.push((
            0.7,
            at,
            fade(
                glide(0.10, move |t| f * (1.0 + up * t * 10.0), sine),
                0.006,
                0.025,
            ),
        ));
    }
    let mut o = low(&mix(parts), 4200.0);
    crush(&mut o, 1.4);
    o
}

/// An electric crackle.
fn arc(secs: f32, seed: u32) -> Vec<f32> {
    let mut d = Dice::new(seed);
    let mut hold = 0.0;
    let gate = tone(secs, |_| {
        if d.roll() < 0.012 {
            hold = if d.roll() < 0.55 { 1.0 } else { 0.08 };
        }
        hold
    });
    let hum = glide(secs, |t| 118.0 + 40.0 * (t * 23.0).sin(), saw);
    let n = band(&hiss(secs, seed + 4), 1200.0, 8000.0);
    let o: Vec<f32> = gate
        .iter()
        .zip(hum)
        .zip(n)
        .map(|((g, h), n)| g * (0.6 * h + 1.3 * n))
        .collect();
    fade(o, 0.002, secs * 0.45)
}

/// A struck bar, for bells and clicks: frequency, ring in seconds.
fn bell(f: f32, ring: f32) -> Vec<f32> {
    let one = |k: f32, r: f32| fade(glide(ring * 3.0, move |_| f * k, sine), 0.001, ring * r);
    mix(vec![
        (0.6, 0.0, one(1.0, 1.0)),
        (0.35, 0.0, one(2.76, 0.5)),
        (0.2, 0.0, one(5.4, 0.25)),
    ])
}

/// A motor loop: firing rate, brightness, roughness.
fn motor(rate: f32, bright: f32, rough: f32, seed: u32) -> Vec<f32> {
    let secs = 1.6;
    // Whole turns make the loop fit.
    let rate = (rate * secs).round() / secs;
    let a = glide(secs, move |_| rate, move |p| (1.0 - p).powi(6) * 2.0 - 0.4);
    let b = glide(secs, move |_| rate * 0.5, soft_square);
    let n = band(&hiss(secs, seed), 200.0, 900.0 + 3000.0 * bright);
    let chug: Vec<f32> = n
        .iter()
        .zip(&a)
        .map(|(n, a)| n * (0.3 + a.max(0.0)))
        .collect();
    seamless(low(
        &mix(vec![(0.8, 0.0, a), (0.3, 0.0, b), (rough * 1.4, 0.0, chug)]),
        700.0 + 2600.0 * bright,
    ))
}

/// A sound of the pack.
#[derive(Clone, Copy, Debug)]
pub struct Sound {
    /// Its name.
    pub name: &'static str,
    /// How many variants it has.
    pub takes: usize,
    /// Its settings, separated by semicolons.
    pub keys: &'static str,
    make: fn(u32) -> Vec<f32>,
}

const fn snd(
    name: &'static str,
    takes: usize,
    keys: &'static str,
    make: fn(u32) -> Vec<f32>,
) -> Sound {
    Sound {
        name,
        takes,
        keys,
        make,
    }
}

const GUN: &str = "Control=RANDOM;Volume=72;FShift=-6 6;VShift=12";
const BIG: &str = "Control=RANDOM;Volume=92;Priority=HIGH;FShift=-5 5;Range=18";
const UI: &str = "Type=GLOBAL;Volume=70;Limit=2";
const HUM: &str = "Control=LOOP;Volume=34;Priority=LOW;Limit=3;Range=8";
const LOUD: &str = "Type=GLOBAL;Volume=95;Priority=CRITICAL;Limit=1";

fn murmur(secs: f32, notes: &[f32], seed: u32) -> Vec<f32> {
    let mut parts = Vec::new();
    for (i, f) in notes.iter().enumerate() {
        let (f, i) = (*f, i as f32);
        parts.push((
            0.4,
            0.0,
            glide(
                secs,
                move |t| f * (1.0 + 0.007 * (t * (4.3 + 0.4 * i) + i).sin()),
                saw,
            ),
        ));
        parts.push((
            0.4,
            0.0,
            glide(
                secs,
                move |t| f * 1.004 * (1.0 + 0.006 * (t * 5.1 + i).sin()),
                saw,
            ),
        ));
    }
    let raw = mix(parts);
    // Two vowel bands make it sing.
    let mut o = mix(vec![
        (1.0, 0.0, band(&raw, 380.0, 780.0)),
        (0.8, 0.0, band(&raw, 950.0, 1350.0)),
        (0.10, 0.0, band(&hiss(secs, seed), 900.0, 4000.0)),
    ]);
    echo(&mut o, 0.11, 0.4, 0.6);
    o
}

/// The sounds.
pub const SOUNDS: &[Sound] = &[
    snd("SndPulse", 3, GUN, |s| {
        beam(0.16, 2100.0 + 90.0 * s as f32, 520.0, s)
    }),
    snd("SndArc", 2, GUN, |s| {
        mix(vec![
            (0.8, 0.0, beam(0.35, 420.0, 1500.0, s)),
            (0.5, 0.0, arc(0.3, s + 5)),
        ])
    }),
    snd("SndBeam", 2, GUN, |s| {
        beam(0.55, 1250.0, 760.0 + 40.0 * s as f32, s)
    }),
    snd("SndSun", 2, GUN, |s| {
        mix(vec![
            (1.0, 0.0, beam(0.8, 1760.0, 880.0, s)),
            (0.5, 0.0, bell(1760.0, 0.25)),
        ])
    }),
    snd("SndBolt", 3, GUN, |s| {
        mix(vec![
            (1.0, 0.0, beam(0.30, 900.0, 190.0 + 14.0 * s as f32, s)),
            (0.5, 0.0, bang(0.8, 0.2, s + 60)),
        ])
    }),
    snd("SndLens", 2, BIG, |s| {
        mix(vec![
            (
                0.5,
                0.0,
                fade(
                    glide(0.35, |t| 200.0 + 2400.0 * t * t * 8.0, sine),
                    0.3,
                    0.05,
                ),
            ),
            (1.0, 0.28, beam(1.1, 2300.0, 330.0, s)),
        ])
    }),
    snd("SndStub", 3, GUN, |s| {
        mix((0..3)
            .map(|k| (1.0, k as f32 * 0.075, bang(0.9, 0.12, s * 7 + k)))
            .collect())
    }),
    snd("SndRattle", 3, GUN, |s| {
        mix((0..4)
            .map(|k| (1.0, k as f32 * 0.052, bang(0.7, 0.25, s * 9 + k + 40)))
            .collect())
    }),
    snd("SndShell", 3, GUN, |s| bang(0.5, 0.62, s + 100)),
    snd("SndRivet", 2, GUN, |s| {
        mix(vec![
            (1.0, 0.0, bang(0.6, 0.5, s + 130)),
            (0.35, 0.01, bell(620.0, 0.09)),
        ])
    }),
    snd("SndHeavy", 2, BIG, |s| {
        mix(vec![
            (1.0, 0.0, bang(0.35, 1.0, s + 140)),
            (0.8, 0.09, bang(0.3, 1.0, s + 150)),
        ])
    }),
    snd("SndMortar", 2, BIG, |s| {
        mix(vec![
            (
                1.0,
                0.0,
                fade(glide(0.35, |t| 210.0 - 330.0 * t, soft_square), 0.004, 0.06),
            ),
            (0.9, 0.0, bang(0.1, 0.9, s + 160)),
        ])
    }),
    snd("SndRocket", 3, GUN, |s| {
        fade(
            sweep(&hiss(1.0, s + 170), |t| {
                700.0 + 4200.0 * (t * 7.0).min(1.0) * (-t * 2.2).exp()
            }),
            0.02,
            0.32,
        )
    }),
    snd("SndFlame", 2, GUN, |s| {
        let f = sweep(&hiss(0.9, s + 180), |t| {
            900.0 + 500.0 * (t * 31.0).sin() + 300.0 * (t * 47.0).sin()
        });
        fade(f, 0.05, 0.4)
    }),
    snd("SndFlak", 3, GUN, |s| {
        mix((0..2)
            .map(|k| (1.0, k as f32 * 0.085, bang(0.45, 0.42, s * 5 + k + 190)))
            .collect())
    }),
    snd("SndThorn", 3, GUN, |s| {
        mix(vec![
            (
                1.0,
                0.0,
                fade(glide(0.09, |t| 1500.0 - 9000.0 * t, sine), 0.001, 0.02),
            ),
            (
                0.8,
                0.0,
                fade(band(&hiss(0.18, s + 200), 2500.0, 7500.0), 0.004, 0.035),
            ),
        ])
    }),
    snd("SndSpore", 2, GUN, |s| {
        mix(vec![
            (1.0, 0.0, squelch(0.35, 1.0, s + 210)),
            (
                0.5,
                0.05,
                fade(band(&hiss(0.7, s + 211), 500.0, 1800.0), 0.05, 0.2),
            ),
        ])
    }),
    snd("SndSpit", 3, GUN, |s| squelch(0.32, 1.2, s + 220)),
    snd("SndSpitBig", 2, BIG, |s| {
        mix(vec![
            (1.0, 0.0, squelch(0.7, 2.2, s + 230)),
            (
                0.8,
                0.0,
                fade(glide(0.5, |t| 70.0 + 60.0 * t, soft_square), 0.02, 0.12),
            ),
        ])
    }),
    snd("SndZap", 3, GUN, |s| arc(0.6, s + 240)),
    snd("SndBite", 3, GUN, |s| {
        mix(vec![
            (
                1.0,
                0.0,
                fade(
                    low(&glide(0.28, |t| 150.0 - 180.0 * t, saw), 900.0),
                    0.02,
                    0.09,
                ),
            ),
            (
                0.9,
                0.16,
                fade(band(&hiss(0.06, s + 250), 800.0, 4000.0), 0.001, 0.015),
            ),
        ])
    }),
    snd("SndHymn", 2, "Volume=80;Control=RANDOM", |s| {
        fade(murmur(1.5, &[220.0, 277.2, 329.6], s + 260), 0.25, 0.6)
    }),
    snd("SndShriek", 2, BIG, |s| {
        let a = glide(
            0.9,
            |t| 900.0 + 1500.0 * (t * 6.0).min(1.0) + 90.0 * (t * 190.0).sin(),
            saw,
        );
        let mut o = fade(
            mix(vec![
                (0.6, 0.0, band(&a, 800.0, 5200.0)),
                (0.5, 0.0, murmur(0.8, &[466.2, 493.9], s + 270)),
            ]),
            0.05,
            0.3,
        );
        echo(&mut o, 0.09, 0.3, 0.5);
        o
    }),
    snd("SndDrop", 2, GUN, |_| {
        fade(glide(1.1, |t| 1300.0 - 800.0 * t, sine), 0.08, 0.5)
    }),
    snd(
        "BoomS",
        4,
        "Control=RANDOM;Volume=66;FShift=-8 8;VShift=15",
        |s| boom(0.05, s * 13 + 300),
    ),
    snd("BoomM", 3, BIG, |s| boom(0.38, s * 13 + 340)),
    snd("BoomL", 3, BIG, |s| boom(0.8, s * 13 + 380)),
    snd("BoomNuke", 1, LOUD, |s| {
        mix(vec![
            (1.0, 0.0, boom(1.0, s + 420)),
            (0.9, 0.25, boom(1.0, s + 421)),
            (
                0.8,
                0.0,
                fade(glide(4.5, |t| 30.0 + 22.0 * (-t).exp(), sine), 0.1, 1.5),
            ),
        ])
    }),
    snd(
        "HitPing",
        4,
        "Control=RANDOM;Volume=36;Priority=LOW;FShift=-12 12",
        |s| {
            mix(vec![
                (0.6, 0.0, bell(1900.0 + 400.0 * s as f32, 0.03)),
                (
                    0.6,
                    0.0,
                    fade(band(&hiss(0.07, s + 430), 1500.0, 7000.0), 0.001, 0.012),
                ),
            ])
        },
    ),
    snd("HitZap", 3, "Control=RANDOM;Volume=50;FShift=-8 8", |s| {
        arc(0.24, s + 440)
    }),
    snd("HitAcid", 3, "Control=RANDOM;Volume=55;FShift=-8 8", |s| {
        mix(vec![
            (1.0, 0.0, squelch(0.3, 1.0, s + 450)),
            (
                0.4,
                0.05,
                fade(band(&hiss(0.8, s + 451), 2500.0, 7000.0), 0.05, 0.25),
            ),
        ])
    }),
    snd("DieMan", 3, "Control=RANDOM;Volume=62", |s| {
        crate::speech::line(
            ["arr", "huff", "off"][s as usize % 3],
            crate::speech::Voice {
                pace: 0.9,
                ..crate::speech::voice_of("MEWARD")
            },
            s,
        )
    }),
    snd("DieKiln", 3, "Control=RANDOM;Volume=62", |s| {
        crate::speech::line(
            ["arr", "grr", "off"][s as usize % 3],
            crate::speech::voice_of("KISTOKE"),
            s,
        )
    }),
    snd("DieChoir", 3, "Control=RANDOM;Volume=62", |s| {
        crate::speech::line(
            ["huff", "arr", "all"][s as usize % 3],
            crate::speech::voice_of("VCACOLY"),
            s,
        )
    }),
    snd("MovHover", 1, HUM, |s| {
        seamless(mix(vec![
            (
                0.5,
                0.0,
                glide(2.0, |t| 110.0 + 3.0 * (t * TAU).sin(), sine),
            ),
            (0.3, 0.0, glide(2.0, |_| 165.5, soft_square)),
            (0.3, 0.0, band(&hiss(2.0, s + 460), 500.0, 1800.0)),
        ]))
    }),
    snd("MovTrack", 1, HUM, |s| {
        let m = motor(26.0, 0.25, 0.9, s + 470);
        let n = m.len() as f32 / RATE;
        let clank = mix((0..12)
            .map(|k| {
                (
                    0.25,
                    k as f32 * n / 12.5,
                    fade(band(&hiss(0.05, k + 471), 900.0, 3500.0), 0.001, 0.012),
                )
            })
            .collect());
        mix(vec![(1.0, 0.0, m), (0.8, 0.0, clank)])
    }),
    snd("MovLegs", 1, HUM, |s| {
        mix((0..10)
            .map(|k| {
                (
                    1.0,
                    k as f32 * 0.13,
                    fade(
                        low(&hiss(0.09, s + k + 480), 1300.0 - 400.0 * (k % 2) as f32),
                        0.004,
                        0.022,
                    ),
                )
            })
            .collect())
    }),
    snd("MovCar", 1, HUM, |s| motor(42.0, 0.3, 0.4, s + 490)),
    snd("MovShip", 1, HUM, |s| {
        mix(vec![
            (1.0, 0.0, motor(14.0, 0.1, 0.5, s + 500)),
            (0.6, 0.0, seamless(low(&hiss(1.6, s + 501), 700.0))),
        ])
    }),
    snd("MovJet", 1, HUM, |s| {
        seamless(mix(vec![
            (1.0, 0.0, band(&hiss(2.0, s + 510), 500.0, 3500.0)),
            (0.2, 0.0, glide(2.0, |_| 1420.0, sine)),
        ]))
    }),
    snd("MovRotor", 1, HUM, |s| motor(17.0, 0.35, 1.6, s + 520)),
    snd("MovWing", 1, HUM, |s| motor(58.0, 0.6, 0.8, s + 530)),
    snd("AmbHum", 1, HUM, |_| {
        seamless(mix(vec![
            (0.6, 0.0, glide(2.5, |_| 100.0, sine)),
            (0.2, 0.0, glide(2.5, |_| 200.4, sine)),
        ]))
    }),
    snd("AmbEngine", 1, HUM, |s| motor(9.0, 0.15, 1.0, s + 540)),
    snd("AmbBreath", 1, HUM, |s| {
        let n = sweep(&hiss(4.0, s + 550), |t| {
            260.0 + 380.0 * (t * TAU / 4.0).sin().powi(2)
        });
        seamless(n)
    }),
    snd("SndClick", 1, UI, |_| bell(1250.0, 0.018)),
    snd("SndTab", 1, UI, |_| {
        mix(vec![
            (0.7, 0.0, bell(900.0, 0.02)),
            (0.7, 0.05, bell(1350.0, 0.03)),
        ])
    }),
    snd("SndScold", 1, UI, |_| {
        fade(
            low(&glide(0.24, |_| 130.0, soft_square), 900.0),
            0.004,
            0.12,
        )
    }),
    snd("SndMoneyUp", 1, "Type=GLOBAL;Volume=26;Limit=1", |_| {
        bell(2100.0, 0.010)
    }),
    snd("SndMoneyDown", 1, "Type=GLOBAL;Volume=24;Limit=1", |_| {
        bell(1500.0, 0.010)
    }),
    snd("SndPlace", 1, "Volume=84", |s| {
        mix(vec![
            (1.0, 0.0, bang(0.1, 0.8, s + 560)),
            (0.4, 0.05, bell(310.0, 0.10)),
        ])
    }),
    snd("SndSell", 1, UI, |_| {
        mix((0..5)
            .map(|k| (0.6, k as f32 * 0.055, bell(1500.0 + 260.0 * k as f32, 0.05)))
            .collect())
    }),
    snd("SndRepair", 1, "Volume=60", |_| {
        mix((0..3)
            .map(|k| (0.7, k as f32 * 0.16, bell(820.0, 0.05)))
            .collect())
    }),
    snd("SndPromote", 1, "Volume=78", |_| {
        mix([660.0, 880.0, 1320.0]
            .iter()
            .enumerate()
            .map(|(k, f)| (0.6, k as f32 * 0.09, bell(*f, 0.18)))
            .collect())
    }),
    snd("SndRadarOn", 1, UI, |_| {
        fade(glide(0.5, |t| 300.0 + 1500.0 * t, sine), 0.02, 0.25)
    }),
    snd("SndRadarOff", 1, UI, |_| {
        fade(glide(0.5, |t| 1000.0 - 1500.0 * t, sine), 0.02, 0.25)
    }),
    snd("SndAlarm", 1, LOUD, |_| {
        mix((0..3)
            .map(|k| {
                (
                    0.7,
                    k as f32 * 0.32,
                    fade(
                        low(&glide(0.26, |t| 520.0 + 700.0 * t, soft_square), 2400.0),
                        0.01,
                        0.2,
                    ),
                )
            })
            .collect())
    }),
    snd("SndSiren", 1, LOUD, |_| {
        fade(
            low(
                &glide(3.0, |t| 420.0 + 260.0 * (t * 2.1).sin(), saw),
                1800.0,
            ),
            0.2,
            2.0,
        )
    }),
    snd("SndDoor", 1, "Volume=58", |s| {
        mix(vec![
            (
                0.8,
                0.0,
                fade(band(&hiss(0.5, s + 570), 400.0, 2400.0), 0.06, 0.2),
            ),
            (0.8, 0.42, bang(0.1, 0.4, s + 571)),
        ])
    }),
    snd("SndCrush", 2, "Volume=64;Control=RANDOM", |s| {
        mix((0..5)
            .map(|k| {
                (
                    0.9,
                    k as f32 * 0.03,
                    fade(
                        band(&hiss(0.08, s * 9 + k + 580), 300.0, 2500.0),
                        0.001,
                        0.02,
                    ),
                )
            })
            .collect())
    }),
    snd("SndSplash", 2, "Volume=52;Control=RANDOM", |s| {
        fade(
            sweep(&hiss(0.8, s + 590), |t| 700.0 + 3000.0 * (-t * 5.0).exp()),
            0.03,
            0.2,
        )
    }),
    snd("SndDome", 1, BIG, |_| {
        fade(murmur(1.6, &[261.6, 392.0, 523.3], 600), 0.5, 0.7)
    }),
    snd("SndStorm", 1, LOUD, |s| {
        fade(low(&hiss(4.0, s + 610), 420.0), 1.2, 1.6)
    }),
    snd("SndThunder", 3, BIG, |s| {
        mix(vec![
            (0.8, 0.0, arc(0.35, s + 620)),
            (1.0, 0.03, boom(0.7, s + 625)),
        ])
    }),
    snd("SndChorus", 1, LOUD, |s| {
        fade(
            murmur(3.6, &[110.0, 164.8, 220.0, 261.6, 329.6], s + 630),
            1.0,
            1.8,
        )
    }),
];

/// The file of a take of a sound.
pub fn file(name: &str, take: usize) -> String {
    format!("{}{take}", name.to_lowercase())
}

/// Whole-number samples of a sound, after scaling it to a peak.
pub fn pcm(mut b: Vec<f32>, peak: f32) -> Pcm {
    level(&mut b, peak);
    Pcm {
        sample_rate: RATE as u32,
        channels: 1,
        samples: b.iter().map(|v| (v * 32767.0) as i16).collect(),
    }
}

impl Sound {
    /// The sound's take.
    pub fn take(&self, i: usize) -> Pcm {
        pcm((self.make)(i as u32), 0.9)
    }
}

/// How a tune is played.
struct Score {
    beat: f32,
    bars: usize,
    /// The root of each bar, half steps from A2, and whether it is minor.
    chords: &'static [(i32, bool)],
    lead: Lead,
    drums: Drums,
    seed: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Glass,
    Brass,
    Choir,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drums {
    None,
    Light,
    Forge,
    Skins,
}

fn note(half: i32) -> f32 {
    110.0 * 2f32.powf(half as f32 / 12.0)
}

/// Adds a sound to a tune, wrapping round its end so that it loops.
fn put(out: &mut [f32], at: f32, gain: f32, b: &[f32]) {
    let o = (at * RATE) as usize;
    let n = out.len();
    for (i, v) in b.iter().enumerate() {
        out[(o + i) % n] += v * gain;
    }
}

fn play(s: &Score) -> Vec<f32> {
    let bar = s.beat * 4.0;
    let secs = bar * s.bars as f32;
    let mut out = vec![0.0f32; (secs * RATE) as usize];
    let mut dice = Dice::new(s.seed);
    // A motif of eight steps, varied through the tune.
    let scale = |minor: bool| {
        if minor {
            [0, 3, 5, 7, 10, 12, 15]
        } else {
            [0, 2, 4, 7, 9, 12, 14]
        }
    };
    let motif: Vec<Option<usize>> = (0..8)
        .map(|i| (i % 4 == 0 || dice.roll() < 0.55).then(|| (dice.roll() * 7.0) as usize % 7))
        .collect();
    let kick = fade(
        glide(0.28, |t| 42.0 + 110.0 * (-t * 26.0).exp(), sine),
        0.001,
        0.09,
    );
    let snare = fade(
        mix(vec![
            (0.7, 0.0, band(&hiss(0.2, 5), 1100.0, 6500.0)),
            (0.6, 0.0, glide(0.2, |_| 185.0, sine)),
        ]),
        0.001,
        0.05,
    );
    let hat = fade(band(&hiss(0.06, 6), 5200.0, 9500.0), 0.001, 0.014);
    let clang = mix(vec![
        (0.6, 0.0, bell(410.0, 0.12)),
        (0.4, 0.0, bell(655.0, 0.08)),
    ]);
    let drum = fade(
        glide(0.5, |t| 66.0 + 60.0 * (-t * 14.0).exp(), sine),
        0.002,
        0.16,
    );
    let shaker = fade(band(&hiss(0.12, 7), 3000.0, 8000.0), 0.03, 0.03);
    for b in 0..s.bars {
        let at = b as f32 * bar;
        let part = b * 4 / s.bars; // four parts: opening, theme, middle, return
        let (root, minor) = s.chords[b % s.chords.len()];
        let third = if minor { 3 } else { 4 };
        // Held chords.
        let pad = |f: f32, wide: f32| {
            let a = glide(
                bar * 1.08,
                move |t| f * (1.0 + 0.003 * (t * 4.7).sin()),
                saw,
            );
            let c = glide(
                bar * 1.08,
                move |t| f * wide * (1.0 + 0.003 * (t * 5.3).sin()),
                saw,
            );
            mix(vec![(0.5, 0.0, a), (0.5, 0.0, c)])
        };
        let chord = mix([0, third, 7, 12]
            .iter()
            .map(|k| (0.25, 0.0, pad(note(root + k + 12), 1.005)))
            .collect());
        let chord = match s.lead {
            Lead::Glass => low(&chord, 1500.0),
            Lead::Brass => low(&chord, 850.0),
            Lead::Choir => mix(vec![
                (1.2, 0.0, band(&chord, 350.0, 760.0)),
                (0.9, 0.0, band(&chord, 950.0, 1400.0)),
            ]),
        };
        put(&mut out, at, 0.42, &soften(chord, 0.35));
        // Bass.
        if part > 0 || s.drums == Drums::None {
            let steps: &[f32] = match s.drums {
                Drums::Forge => &[0.0, 1.0, 1.5, 2.0, 3.0, 3.5],
                Drums::Light => &[0.0, 0.75, 1.5, 2.0, 2.75, 3.5],
                Drums::Skins => &[0.0, 1.5, 2.5],
                Drums::None => &[0.0, 2.0],
            };
            for (i, k) in steps.iter().enumerate() {
                let f = note(root - 12 + if i % 4 == 3 { 7 } else { 0 });
                let tone = low(&glide(s.beat * 0.9, move |_| f * 1.0, saw), 420.0);
                put(
                    &mut out,
                    at + k * s.beat,
                    0.55,
                    &fade(tone, 0.006, s.beat * 0.45),
                );
            }
        }
        // The melody and its accompaniment.
        for i in 0..8usize {
            let when = at + i as f32 * s.beat / 2.0;
            let notes = scale(minor);
            if s.lead == Lead::Glass || part == 2 {
                let k = notes[(i * 2 + b) % 5] + root + 24;
                put(&mut out, when, 0.13, &bell(note(k), 0.16));
            }
            let Some(step) = motif[(i + if b % 4 == 3 { 3 } else { 0 }) % 8] else {
                continue;
            };
            if part == 0 && b % 2 == 0 {
                continue;
            }
            let step = if b % 8 >= 6 { (step + 2) % 7 } else { step };
            let f = note(notes[step] + root + if s.lead == Lead::Brass { 12 } else { 24 });
            let long = s.beat
                * if motif[(i + 1) % 8].is_none() {
                    1.1
                } else {
                    0.55
                };
            let (gain, sound) = match s.lead {
                Lead::Glass => (
                    0.30,
                    mix(vec![
                        (0.8, 0.0, bell(f, 0.28)),
                        (
                            0.25,
                            0.0,
                            fade(
                                glide(long, move |t| f * (1.0 + 0.004 * (t * 32.0).sin()), sine),
                                0.03,
                                long,
                            ),
                        ),
                    ]),
                ),
                Lead::Brass => {
                    let raw = mix(vec![
                        (
                            0.5,
                            0.0,
                            glide(long, move |t| f * (1.0 + 0.004 * (t * 30.0).sin()), saw),
                        ),
                        (0.5, 0.0, glide(long, move |_| f * 0.996, saw)),
                    ]);
                    (
                        0.44,
                        fade(
                            sweep(&raw, |t| {
                                500.0 + 1900.0 * (t * 14.0).min(1.0) * (-t * 2.0).exp()
                            }),
                            0.02,
                            long * 0.9,
                        ),
                    )
                }
                Lead::Choir => {
                    let raw = mix(vec![
                        (
                            0.5,
                            0.0,
                            glide(
                                long * 1.6,
                                move |t| f * 0.5 * (1.0 + 0.010 * (t * 31.0).sin()),
                                saw,
                            ),
                        ),
                        (
                            0.5,
                            0.0,
                            glide(
                                long * 1.6,
                                move |t| f * 0.503 * (1.0 + 0.010 * (t * 27.0).sin()),
                                saw,
                            ),
                        ),
                    ]);
                    (
                        0.75,
                        soften(
                            mix(vec![
                                (1.0, 0.0, band(&raw, 420.0, 820.0)),
                                (0.9, 0.0, band(&raw, 1000.0, 1450.0)),
                            ]),
                            0.09,
                        ),
                    )
                }
            };
            put(&mut out, when, gain, &sound);
        }
        // Drums.
        let hits: &[(&Vec<f32>, f32, &[f32])] = match s.drums {
            Drums::None => &[],
            Drums::Light => &[
                (&kick, 0.75, &[0.0, 1.5, 2.0]),
                (&snare, 0.42, &[1.0, 3.0]),
                (&hat, 0.20, &[0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5]),
            ],
            Drums::Forge => &[
                (&kick, 0.95, &[0.0, 1.0, 2.0, 3.0]),
                (&clang, 0.34, &[1.0, 2.5, 3.0]),
                (&snare, 0.50, &[1.0, 3.0, 3.75]),
                (&hat, 0.14, &[0.5, 1.5, 2.5, 3.5]),
            ],
            Drums::Skins => &[
                (&drum, 0.95, &[0.0, 0.75, 2.0, 3.25]),
                (&shaker, 0.30, &[0.5, 1.0, 1.5, 2.5, 3.0, 3.5]),
                (&kick, 0.4, &[2.75]),
            ],
        };
        for (sound, gain, beats) in hits {
            if part == 0 && b < 2 {
                break;
            }
            for k in *beats {
                put(&mut out, at + k * s.beat, *gain, sound);
            }
        }
    }
    let mut wet = out.clone();
    echo(&mut wet, 0.13, 0.28, 0.55);
    // The tail folds back to the start.
    let n = out.len();
    for (i, v) in wet.iter().enumerate() {
        if i < n {
            out[i] = *v;
        } else {
            out[i % n] += v;
        }
    }
    level(&mut out, 1.0);
    crush(&mut out, 1.7);
    out
}

/// Fades a held sound in and out.
fn soften(mut b: Vec<f32>, secs: f32) -> Vec<f32> {
    let n = b.len();
    for (i, v) in b.iter_mut().enumerate() {
        *v *= ((i.min(n - i)) as f32 / (secs * RATE)).min(1.0);
    }
    b
}

/// The tune with a number, in the order of [`crate::text::TUNES`].
pub fn tune(i: usize) -> Pcm {
    use Drums as D;
    use Lead as L;
    let s = match i {
        0 => Score {
            beat: 0.60,
            bars: 24,
            chords: &[(0, true), (8, false), (3, false), (10, false)],
            lead: L::Brass,
            drums: D::Skins,
            seed: 11,
        },
        1 => Score {
            beat: 0.70,
            bars: 16,
            chords: &[(5, false), (0, true), (8, false), (7, false)],
            lead: L::Glass,
            drums: D::None,
            seed: 23,
        },
        2 => Score {
            beat: 0.66,
            bars: 16,
            chords: &[(0, true), (5, true)],
            lead: L::Choir,
            drums: D::None,
            seed: 35,
        },
        3 => Score {
            beat: 0.46,
            bars: 48,
            chords: &[(3, false), (10, false), (0, true), (8, false)],
            lead: L::Glass,
            drums: D::Light,
            seed: 42,
        },
        4 => Score {
            beat: 0.50,
            bars: 44,
            chords: &[(0, true), (0, true), (-2, false), (-4, false)],
            lead: L::Brass,
            drums: D::Forge,
            seed: 54,
        },
        5 => Score {
            beat: 0.62,
            bars: 36,
            chords: &[(-3, true), (2, true), (-3, true), (4, false)],
            lead: L::Choir,
            drums: D::Skins,
            seed: 66,
        },
        6 => Score {
            beat: 0.48,
            bars: 48,
            chords: &[(5, true), (1, false), (8, false), (3, false)],
            lead: L::Glass,
            drums: D::Light,
            seed: 78,
        },
        7 => Score {
            beat: 0.43,
            bars: 52,
            chords: &[(2, true), (-2, false), (2, true), (0, false)],
            lead: L::Brass,
            drums: D::Forge,
            seed: 87,
        },
        _ => Score {
            beat: 0.58,
            bars: 36,
            chords: &[(-5, true), (3, false), (-2, false), (-4, false)],
            lead: L::Choir,
            drums: D::Skins,
            seed: 99,
        },
    };
    pcm(play(&s), 0.85)
}
