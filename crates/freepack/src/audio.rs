//! The sound effects and music, made from noise and simple waves.

use glasnost_fmt::pcm::Pcm;

pub(crate) mod commands;
mod impacts;
mod movement;
mod music;
mod weapons;
pub use music::tune;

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

/// A slam for doors and building placement.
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

#[derive(Clone, Copy, Debug)]
enum Group {
    Effect,
    Movement,
    Command,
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
    group: Group,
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
        group: Group::Effect,
    }
}

// spec: S-0701 claims 6, 8, 13, 14 and 23 (the attached sound keeps
// its chosen take and speed for the whole movement episode)
// The limit applies per sound. Leave room for several kinds of engine,
// footsteps and the selected unit's reply to start together.
const FEET: &str = "Control=LOOP RANDOM;Volume=28;Priority=LOW;Limit=2;Range=10;FShift=-5 5";
const DRIVE: &str = "Control=LOOP RANDOM;Volume=33;Priority=LOW;Limit=2;Range=14;FShift=-4 4";

const fn moving(name: &'static str, keys: &'static str, make: fn(u32) -> Vec<f32>) -> Sound {
    Sound {
        group: Group::Movement,
        ..snd(name, 2, keys, make)
    }
}

const fn command(name: &'static str, keys: &'static str, make: fn(u32) -> Vec<f32>) -> Sound {
    Sound {
        group: Group::Command,
        ..snd(name, 1, keys, make)
    }
}

// Leave space for impacts and voices when a group fires together.
const GUN: &str = "Control=RANDOM;Volume=56;FShift=-6 6;VShift=12;Limit=3";
const HEAVY: &str = "Control=RANDOM;Volume=63;Priority=HIGH;FShift=-5 5;VShift=10;Limit=2;Range=18";
const CHIP: &str = "Control=RANDOM;Volume=34;Priority=LOW;FShift=-9 9;VShift=8;Limit=4";
const HIT: &str = "Control=RANDOM;Volume=44;FShift=-7 7;VShift=10;Limit=3";
const BURST: &str = "Control=RANDOM;Volume=58;FShift=-5 5;VShift=8;Limit=2;Range=14";
const EFFECT: &str = "Control=RANDOM;Volume=72;FShift=-6 6;VShift=12";
// A strike can set off several buildings on one tick. Keep one voice per
// blast size. A later shell can restart the attack over the previous tail.
// spec: S-0701 claim 8 (limit and interrupt)
const BLAST_M: &str =
    "Control=RANDOM INTERRUPT;Volume=46;Priority=HIGH;FShift=-5 5;Range=18;Limit=1";
const BLAST_L: &str =
    "Control=RANDOM INTERRUPT;Volume=50;Priority=HIGH;FShift=-5 5;Range=18;Limit=1";
const LAUNCH: &str = "Control=RANDOM;Volume=69;Priority=HIGH;FShift=-5 5;Range=18;Limit=3";
const BIG: &str = "Control=RANDOM;Volume=92;Priority=HIGH;FShift=-5 5;Range=18";
const UI: &str = "Type=GLOBAL;Volume=70;Limit=2";
// spec: S-0701 claims 8 and 19 (restart the cue on another press)
const COMMAND: &str = "Type=GLOBAL;Control=INTERRUPT;Volume=68;Priority=HIGH;Limit=1";
// Limit the moving parts audible around a group of vehicles.
// spec: S-0701 claims 8 and 23 (short loop for a rotating turret)
const TURN: &str = "Control=LOOP RANDOM;Volume=27;Priority=LOW;Limit=1;Range=8;FShift=-6 6";
const YARD: &str = "Volume=59;Limit=2;Range=12";
const HUM: &str = "Control=LOOP;Volume=34;Priority=LOW;Limit=3;Range=8";
const WARNING: &str = "Type=GLOBAL;Volume=70;Priority=CRITICAL;Limit=1";
const LOUD: &str = "Type=GLOBAL;Volume=78;Priority=CRITICAL;Limit=1";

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
    snd("SndPulse", 3, GUN, weapons::pulse),
    snd("SndArc", 2, GUN, weapons::arc),
    snd("SndBeam", 2, GUN, weapons::beam),
    snd("SndSun", 2, GUN, weapons::sun),
    snd("SndBolt", 3, GUN, weapons::bolt),
    snd("SndLens", 3, HEAVY, weapons::lens),
    snd("SndStub", 3, GUN, weapons::stub),
    snd("SndRattle", 3, GUN, weapons::rattle),
    snd("SndShell", 3, GUN, weapons::shell),
    snd("SndRivet", 2, GUN, weapons::rivet),
    snd("SndHeavy", 4, HEAVY, weapons::heavy),
    snd("SndMortar", 3, HEAVY, weapons::mortar),
    snd("SndMissile", 3, GUN, weapons::missile),
    snd("SndTorch", 2, GUN, weapons::torch),
    snd("SndBomb", 2, GUN, weapons::bomb),
    snd("SndFlak", 3, GUN, weapons::flak),
    snd("SndThorn", 3, GUN, weapons::thorn),
    snd("SndSpore", 2, GUN, weapons::spore),
    snd("SndSpit", 3, GUN, weapons::spit),
    snd("SndSpitBig", 3, HEAVY, weapons::bile),
    snd("SndJolt", 3, GUN, weapons::jolt),
    snd("SndBite", 3, GUN, weapons::bite),
    snd("SndChant", 2, GUN, weapons::chant),
    snd("SndShriek", 2, HEAVY, weapons::shriek),
    // Liftoff, burning, electric shock, cloaking and parachutes have
    // their own sounds, independent of the weapon reports.
    snd("SndRocket", 3, LAUNCH, |s| {
        let exhaust = sweep(&hiss(1.7, s + 170), |t| {
            410.0 + 4200.0 * (t * 6.0).min(1.0) * (-t * 2.2).exp()
        });
        let roar = resonance(&hiss(1.6, s + 190), 2.5, |t| {
            89.0 + 142.0 * (-t * 3.0).exp()
        });
        mix(vec![
            (0.75, 0.0, boom(0.27, s + 210)),
            (1.3, 0.05, fade(exhaust, 0.17, 0.42)),
            (3.4, 0.0, fade(roar, 0.25, 0.51)),
        ])
    }),
    snd("SndFlame", 3, HIT, impacts::flame),
    snd("SndZap", 3, EFFECT, |s| arc(0.6, s + 240)),
    snd("SndHymn", 2, "Volume=80;Control=RANDOM", |s| {
        fade(murmur(1.5, &[220.0, 277.2, 329.6], s + 260), 0.25, 0.6)
    }),
    snd("SndDrop", 2, EFFECT, |_| {
        fade(glide(1.1, |t| 1300.0 - 800.0 * t, sine), 0.08, 0.5)
    }),
    snd(
        "BoomS",
        4,
        "Control=RANDOM INTERRUPT;Volume=38;FShift=-8 8;VShift=15;Limit=1",
        |s| boom(0.05, s * 13 + 300),
    ),
    snd("Wreck", 3, HIT, impacts::wreck),
    snd(
        "Collapse",
        3,
        "Control=RANDOM;Volume=38;FShift=-5 5;VShift=8;Limit=1;Range=14",
        impacts::collapse,
    ),
    snd("BoomM", 3, BLAST_M, |s| boom(0.38, s * 13 + 340)),
    snd("BoomL", 3, BLAST_L, |s| boom(0.8, s * 13 + 380)),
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
    snd("HitPing", 4, CHIP, impacts::ping),
    snd("HitPulse", 3, CHIP, impacts::pulse),
    snd("HitQuill", 4, CHIP, impacts::quill),
    snd("HitSteel", 3, HIT, impacts::steel),
    snd("HitZap", 3, HIT, impacts::zap),
    snd("HitAcid", 3, HIT, impacts::acid),
    snd("HitBite", 3, HIT, impacts::bite),
    snd("HitChime", 2, HIT, impacts::chime),
    snd("HitHowl", 2, BURST, impacts::howl),
    snd("HitBile", 3, BURST, impacts::bile),
    snd("HitSlag", 3, BURST, impacts::slag),
    snd("AirCrack", 4, BURST, impacts::flak),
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
    moving("MovBoot", FEET, movement::boots),
    moving("MovMarch", FEET, movement::march),
    moving("MovBrush", FEET, movement::brush),
    moving("MovPaws", FEET, movement::paws),
    moving("MovTurn", TURN, movement::turret),
    moving("MovHover", DRIVE, movement::hover),
    moving("MovFan", DRIVE, movement::fans),
    moving("MovTrack", DRIVE, movement::tracks),
    moving("MovTrike", DRIVE, movement::trike),
    moving("MovLegs", DRIVE, movement::legs),
    moving("MovCar", DRIVE, movement::car),
    moving("MovShip", DRIVE, movement::ship),
    moving("MovWake", DRIVE, movement::wake),
    moving("MovSwim", DRIVE, movement::swim),
    moving("MovJet", DRIVE, movement::jet),
    moving("MovRotor", DRIVE, movement::rotor),
    moving("MovProp", DRIVE, movement::propellers),
    moving("MovWing", DRIVE, movement::wings),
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
    command("SndGuard", COMMAND, commands::guard),
    command("SndStop", COMMAND, commands::stop),
    command("SndScatter", COMMAND, commands::scatter),
    command("SndScold", COMMAND, commands::refused),
    command("SndDeploy", YARD, commands::deploy),
    command("SndPackUp", YARD, commands::pack_up),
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
    snd(
        "SndAlarm",
        1,
        "Type=GLOBAL;Volume=48;Priority=CRITICAL;Limit=1",
        |_| {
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
        },
    ),
    snd("SndSiren", 1, WARNING, |_| {
        fade(
            low(
                &glide(3.0, |t| 395.0 + 210.0 * (t * 2.1).sin(), saw),
                1450.0,
            ),
            0.25,
            1.05,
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
    snd("SndSplash", 3, HIT, impacts::splash),
    snd("SndDome", 1, BIG, |_| {
        fade(murmur(1.6, &[261.6, 392.0, 523.3], 600), 0.5, 0.7)
    }),
    snd("SndStorm", 1, WARNING, |s| {
        fade(low(&hiss(4.0, s + 610), 420.0), 1.2, 1.6)
    }),
    // The storm is announced to all players. Hear its thunder near
    // the camera even when it strikes beyond the edge of explored land.
    // spec: S-0701 claims 2 and 6 (placement and shroud)
    snd(
        "SndThunder",
        3,
        "Type=LOCAL UNSHROUD;Control=RANDOM;Volume=76;Priority=HIGH;FShift=-6 6;Range=18;Limit=3",
        |s| {
            mix(vec![
                (0.8, 0.0, arc(0.35, s + 620)),
                (1.0, 0.03, boom(0.7, s + 625)),
            ])
        },
    ),
    snd("SndChorus", 1, WARNING, |s| {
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
    samples(&b)
}

/// Keep sustained sounds at a common average level. Round off isolated
/// peaks before setting the gain so one clack cannot bury a whole loop.
pub(crate) fn balanced(mut b: Vec<f32>, target: f32, ceiling: f32) -> Pcm {
    let rms = |b: &[f32]| {
        let power = b.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
        (power / b.len().max(1) as f64).sqrt().max(1e-6) as f32
    };
    let drive = 0.29 / rms(&b);
    crush(&mut b, drive);
    let gain = (target / rms(&b)).min(ceiling);
    b.iter_mut().for_each(|x| *x *= gain);
    samples(&b)
}

fn samples(b: &[f32]) -> Pcm {
    Pcm {
        sample_rate: RATE as u32,
        channels: 1,
        samples: b.iter().map(|v| (v * 32767.0) as i16).collect(),
    }
}

impl Sound {
    /// Movement and order sounds to audition with the unit voices.
    pub fn unit_feedback(&self) -> bool {
        matches!(self.group, Group::Movement | Group::Command)
    }

    /// The sound's take, mixed for its role.
    pub fn take(&self, i: usize) -> Pcm {
        let b = (self.make)(i as u32);
        match self.group {
            Group::Effect => pcm(b, 0.9),
            Group::Movement => movement::finish(b),
            Group::Command => balanced(b, 0.15, 0.78),
        }
    }
}
