//! Stereo music for the free pack. Scores use sixteenths within a bar,
//! MIDI pitches and relative intervals. Only the performances vary by
//! a few milliseconds, never the length of a bar or the loop.

mod instruments;
mod score;

use super::{Dice, Pcm, RATE, TAU};
use instruments::{
    Kit,
    Voice::{self, *},
};
use std::collections::BTreeMap;

/// Start, semitones above the part's root, length in sixteenths.
type Phrase = &'static [(i32, i32, i32)];

struct Band {
    kit: Kit,
    step: f32,
    swing: f32,
    bar: usize,
    dice: Dice,
    samples: BTreeMap<(Voice, i32, i32, u32), Vec<f32>>,
    mix: Vec<[f32; 2]>,
    room: Vec<f32>,
}

impl Band {
    fn new(bpm: u32, bars: usize, swing: f32, kit: Kit) -> Self {
        let step = 15.0 / bpm as f32;
        let frames = (bars as f32 * 16.0 * step * RATE).round() as usize;
        Self {
            kit,
            step,
            swing,
            bar: 0,
            dice: Dice::new(bpm),
            samples: BTreeMap::new(),
            mix: vec![[0.0; 2]; frames],
            room: vec![0.0; frames],
        }
    }

    fn time(&self, at: i32) -> f32 {
        let offbeat = if at % 2 == 0 { 0.0 } else { self.swing };
        (self.bar as f32 * 16.0 + at as f32 + offbeat) * self.step
    }

    /// Play into a circular tape. Ring-outs, pickups and the delay returns
    /// at the last bar also belong to the beginning of the first bar.
    fn play(&mut self, voice: Voice, at: i32, key: i32, length: i32, gain: f32, pan: f32) {
        let start = self.time(at);
        let gate = length as f32 * self.step * 0.92;
        let double = matches!(voice, Chug | Power | Strings | Choir);
        let takes = if double { 2 } else { 1 };
        let upstroke = matches!(voice, Chug | Power) && at % 4 != 0;
        let balance = match voice {
            Power | Chug => 1.86,
            Kick => 0.87,
            Snare | Tom => 0.83,
            Field => 0.9,
            Bass => 0.85,
            Iron => 0.51,
            Twang => 1.16,
            _ => 1.0,
        };
        let room = match voice {
            Kick | Bass | Acid => 0.0,
            Snare | Field | Tom | Iron | Horn | Solo | Twang | Choir => 0.52,
            Power | Chug => 0.25,
            _ => 0.165,
        };
        let delay = match voice {
            Solo | Keys | Twang => 0.28,
            Pulse => 0.35,
            _ => 0.0,
        };
        let n = self.mix.len();
        for side in 0..takes {
            let take = if double {
                side + if upstroke { 3 } else { 1 }
            } else if matches!(voice, Snare | Field | Hat | Iron | Tom) {
                1 + (self.dice.roll() * 4.0) as u32
            } else {
                1
            };
            let sound = self
                .samples
                .entry((voice, key, length, take))
                .or_insert_with(|| instruments::sample(voice, self.kit, key, gate, take));
            let (mut pos, mut strength) = (pan, gain * balance);
            let mut onset = start;
            if voice == Rise {
                onset -= sound.len() as f32 / RATE;
            }
            if double {
                pos = if side == 0 { -0.86 } else { 0.86 };
                strength *= 0.72;
                onset += side as f32 * 0.009;
            }
            if !matches!(voice, Kick | Bass | Acid | Pulse) {
                onset += 0.004 * self.dice.roll();
                strength *= 0.91 + 0.09 * self.dice.roll();
            }
            // The first tap is dry. Later taps bounce between speakers.
            for tap in [pos, -0.68, 0.68] {
                if strength == 0.0 {
                    break;
                }
                let mut i = ((onset * RATE).round() as isize).rem_euclid(n as isize) as usize;
                let (l, r) = ((1.0 - tap).sqrt(), (1.0 + tap).sqrt());
                for &v in &*sound {
                    let v = strength * v;
                    self.mix[i][0] += v * l;
                    self.mix[i][1] += v * r;
                    self.room[i] += v * room;
                    i += 1;
                    if i == n {
                        i = 0;
                    }
                }
                onset += self.step * 3.0;
                strength *= delay;
            }
        }
    }

    fn line(&mut self, voice: Voice, root: i32, gain: f32, notes: Phrase) {
        for &(at, interval, length) in notes {
            self.play(voice, at, root + interval, length, gain, 0.0);
        }
    }

    /// Bass doubles the riff an octave down. Short notes are palm muted.
    fn riff(&mut self, root: i32, gain: f32, notes: Phrase) {
        for &(at, interval, length) in notes {
            let guitar = if length <= 2 { Chug } else { Power };
            self.play(guitar, at, root + interval, length, 0.43 * gain, 0.0);
            self.play(Bass, at, root + interval - 12, length, 0.41 * gain, 0.0);
        }
    }

    fn chord(&mut self, voice: Voice, root: i32, intervals: &[i32], gain: f32, length: i32) {
        for &interval in intervals {
            self.play(voice, 0, root + interval, length, gain, 0.0);
        }
    }

    fn hits(&mut self, voice: Voice, gain: f32, steps: &[i32]) {
        let (key, pan) = match voice {
            Iron => (64, 0.43),
            Piston => (0, -0.5),
            Hat | Open => (0, -0.35),
            Crash => (0, 0.32),
            _ => (0, 0.0),
        };
        for &at in steps {
            self.play(voice, at, key, 0, gain, pan);
        }
    }

    fn beat(&mut self, gain: f32, kicks: &[i32], snares: &[i32]) {
        self.hits(Kick, gain, kicks);
        self.hits(Snare, 0.89 * gain, snares);
    }

    fn hats(&mut self, gain: f32) {
        self.hits(Hat, 0.14 * gain, &[0, 4, 8, 12]);
        self.hits(Hat, 0.23 * gain, &[2, 6, 10, 14]);
    }

    /// Accented field drum with lighter strokes between the accents.
    fn cadence(&mut self, gain: f32) {
        self.hits(Field, 0.67 * gain, &[0, 4, 7, 10, 12]);
        self.hits(Field, 0.28 * gain, &[2, 3, 6, 9, 11, 14, 15]);
    }

    fn fill(&mut self) {
        for (at, key, pan) in [
            (10, 50, -0.55),
            (11, 50, -0.55),
            (12, 45, 0.0),
            (14, 41, 0.45),
            (15, 41, 0.45),
        ] {
            self.play(Tom, at, key, 0, 0.67, pan);
        }
    }

    /// Four different paths around the room, mixed back into one another.
    /// Run a second of the ending through first so the reverb loops too.
    fn ambience(&mut self) {
        let mut lines = [733, 877, 1019, 1237].map(|n| vec![0.0; n]);
        let mut low = [0.0; 4];
        let n = self.mix.len();
        let warm = n.min(RATE as usize);
        for t in 0..n + warm {
            let i = (n - warm + t) % n;
            for (v, line) in low.iter_mut().zip(&lines) {
                *v += (line[t % line.len()] - *v) * 0.66;
            }
            let [a, b, c, d] = low;
            let echoes = [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d];
            for (line, echo) in lines.iter_mut().zip(echoes) {
                let j = t % line.len();
                line[j] = self.room[i] + 0.32 * echo;
            }
            if t >= warm {
                self.mix[i][0] += 0.39 * (a - c);
                self.mix[i][1] += 0.39 * (b - d);
            }
        }
    }

    fn finish(mut self, battle: bool) -> Pcm {
        self.ambience();
        // Block DC from the asymmetric waves. Start the filter in the
        // tail of the loop, as with the room. A two millisecond taper
        // avoids a click when the player switches between tracks.
        let k = 1.0 - (-TAU * 19.0 / RATE).exp();
        let mut dc = [0.0; 2];
        let n = self.mix.len();
        let edge = RATE * 0.002;
        for i in n.saturating_sub(RATE as usize / 4)..n * 2 {
            let frame = &mut self.mix[i % n];
            for (v, mean) in frame.iter_mut().zip(&mut dc) {
                *mean += (*v - *mean) * k;
                if i >= n {
                    let distance = (i - n).min(n * 2 - 1 - i);
                    *v = (*v - *mean) * (distance as f32 / edge).min(1.0);
                }
            }
        }
        // Keep a comparable level across the set, with room in the mix
        // for announcements, and round off the loudest drum transients.
        let power = self
            .mix
            .iter()
            .flatten()
            .map(|&v| f64::from(v).powi(2))
            .sum::<f64>();
        let rms = (power / (2 * self.mix.len()) as f64).sqrt() as f32;
        let drive = 0.19 / rms.max(0.001);
        let ceiling = if battle { 20_000.0 } else { 23_000.0 };
        let samples = self
            .mix
            .into_iter()
            .flatten()
            .map(|v| ((v * drive).tanh() * ceiling) as i16)
            .collect();
        Pcm {
            sample_rate: RATE as u32,
            channels: 2,
            samples,
        }
    }
}

/// The tune with a number, in the order of [`crate::text::TUNES`].
pub fn tune(i: usize) -> Pcm {
    let i = i.min(score::SONGS.len() - 1);
    let (bpm, bars, swing, kit, part) = score::SONGS[i];
    let mut band = Band::new(bpm, bars, swing, kit);
    for bar in 0..bars {
        band.bar = bar;
        part(&mut band, bar);
    }
    band.finish(crate::text::TUNES[i].2)
}
