//! Parts for the menu, results, loading screen and six skirmish tracks.

use super::{Band, Kit, Phrase, Voice::*};

/// Tempo, bars, delay on odd sixteenths, kit, and the parts for one bar.
type Song = (u32, usize, f32, Kit, fn(&mut Band, usize));

pub(super) const SONGS: [Song; crate::text::TUNES.len()] = [
    (108, 24, 0.0, Kit::Live, signal_corps),
    (86, 16, 0.06, Kit::Dry, stand_down),
    (130, 16, 0.0, Kit::Breaks, spool_up),
    (120, 48, 0.0, Kit::Live, track_marks),
    (134, 52, 0.0, Kit::Breaks, phase_relay),
    (103, 40, 0.22, Kit::Heavy, graveyard_shift),
    (112, 44, 0.12, Kit::Dry, numbers_station),
    (148, 56, 0.0, Kit::Live, overcrank),
    (110, 44, 0.05, Kit::Heavy, copperhead),
];

/// The signal shared by the three screens. A rising call in E minor and
/// a lower answer. It is played slower on the results screen.
const SIGNAL: [Phrase; 4] = [
    &[(0, 0, 3), (4, 7, 2), (7, 15, 5), (12, 14, 2), (14, 12, 2)],
    &[(0, 7, 8), (10, 10, 2), (12, 7, 3)],
    &[(0, 5, 3), (4, 7, 2), (7, 12, 5), (12, 10, 2), (14, 7, 2)],
    &[(0, 2, 8), (10, 3, 2), (12, -1, 4)],
];

/// Signal Corps. Field drums and horns give way to a full electric band,
/// then drop to a sequencer and strings before the return of the call.
fn signal_corps(s: &mut Band, b: usize) {
    let root = [40, 48, 45, 47][b % 4];
    s.chord(Strings, root + 12, &[0, 7], 0.17, 16);
    if (12..16).contains(&b) {
        s.line(
            Acid,
            root,
            0.27,
            &[(0, 0, 3), (4, 12, 1), (6, 7, 2), (10, 0, 2), (14, 7, 2)],
        );
        s.line(Pulse, 64, 0.2, SIGNAL[b % 4]);
        s.hits(Iron, 0.23, &[4, 12]);
        if b >= 14 {
            s.cadence(0.75);
        }
    } else {
        s.line(Horn, 52, 0.5, SIGNAL[b % 4]);
        if b < 8 {
            s.line(Horn, 40, 0.24, SIGNAL[b % 4]);
        }
        if !(4..20).contains(&b) {
            s.hits(Kick, 0.77, &[0, 8]);
            s.cadence(0.85);
            s.hits(Piston, 0.27, &[0, 10]);
            s.line(Bass, root - 12, 0.35, &[(0, 0, 7), (8, 0, 4), (14, 7, 2)]);
            s.play(Tom, 10, 43, 0, 0.52, 0.4);
            s.play(Tom, 12, 38, 0, 0.59, -0.3);
        } else {
            s.riff(
                root,
                0.91,
                &[(0, 0, 4), (5, 0, 1), (6, 0, 1), (8, 0, 5), (14, 0, 2)],
            );
            s.beat(0.95, &[0, 5, 6, 8, 11, 14], &[4, 12]);
            s.hats(0.88);
            if b >= 8 {
                s.line(Solo, 64, 0.24, SIGNAL[b % 4]);
            }
        }
    }
    if [3, 15].contains(&b) {
        s.hits(Rise, 0.4, &[16]);
        s.fill();
    }
    if [0, 4, 8, 16].contains(&b) {
        s.hits(Crash, 0.45, &[0]);
    }
}

/// Stand Down. The same call over a quieter, half-time electric piano
/// and bass part. The last chord leaves the outcome open.
fn stand_down(s: &mut Band, b: usize) {
    let (bass, chord) = [
        (36, [52, 55, 59]),
        (31, [50, 55, 59]),
        (33, [52, 55, 60]),
        (35, [51, 54, 59]),
        (28, [52, 55, 62]),
        (31, [50, 55, 59]),
        (38, [54, 57, 64]),
        (35, [54, 57, 63]),
    ][b % 8];
    s.line(Bass, bass, 0.27, &[(0, 0, 10), (12, 7, 3)]);
    for (i, key) in chord.into_iter().enumerate() {
        s.play(Keys, 2 * i as i32, key, 9, 0.23, -0.24);
        s.play(Strings, 0, key, 16, 0.105, 0.0);
    }
    if b % 8 < 4 {
        s.line(if b < 8 { Horn } else { Solo }, 52, 0.26, SIGNAL[b % 4]);
    } else {
        s.line(
            Keys,
            64,
            0.31,
            match b % 4 {
                0 => &[(0, 7, 6), (7, 5, 2), (10, 3, 4)],
                1 => &[(0, 2, 8), (12, -2, 3)],
                2 => &[(0, 0, 4), (4, 3, 3), (8, 2, 6)],
                _ => &[(0, -1, 9)],
            },
        );
    }
    s.hits(Kick, 0.51, &[0, 10]);
    s.hits(Field, 0.37, &[8]);
    s.hits(Field, 0.12, &[7, 11, 14, 15]);
    if (4..12).contains(&b) {
        s.hats(0.65);
        s.hits(Snare, 0.33, &[8]);
    }
    if b == 7 {
        s.hits(Rise, 0.26, &[16]);
    }
}

/// Spool Up. A quick relay of offbeat pulses over a motor rhythm. Put
/// the signature right at the front for even a very short load.
fn spool_up(s: &mut Band, b: usize) {
    let root = [40, 40, 43, 38][b % 4];
    s.line(Pulse, 64, 0.21, SIGNAL[b % 4]);
    s.line(
        Acid,
        root,
        0.25,
        &[
            (0, 0, 2),
            (3, 12, 1),
            (6, 7, 1),
            (8, 0, 2),
            (11, 0, 1),
            (13, 12, 1),
            (15, 7, 1),
        ],
    );
    s.line(Bass, root - 12, 0.32, &[(0, 0, 6), (8, 0, 4), (13, 0, 3)]);
    s.hits(Kick, 0.88, &[0, 4, 8, 12]);
    s.hits(Iron, 0.28, &[2, 10]);
    s.hits(Piston, 0.39, &[0, 12]);
    if b >= 4 {
        s.hits(Open, 0.18, &[2, 6, 10, 14]);
        s.hits(Snare, 0.63, &[4, 12]);
    }
    if (8..12).contains(&b) {
        s.line(Power, root, 0.28, &[(0, 0, 4), (6, 0, 2), (11, 0, 4)]);
    }
    if b % 4 == 3 {
        s.hits(Field, 0.36, &[9, 11, 13, 14, 15]);
    }
}

/// Track Marks. A two-bar, stop-start guitar riff in D. The brass picks
/// up its last two notes and stretches them over the refrain.
fn track_marks(s: &mut Band, b: usize) {
    const A: Phrase = &[
        (0, 0, 2),
        (3, 0, 1),
        (4, 3, 3),
        (7, 0, 1),
        (9, 0, 2),
        (12, 6, 2),
        (14, 5, 2),
    ];
    const B: Phrase = &[
        (0, 0, 2),
        (3, 0, 1),
        (4, 3, 3),
        (7, 0, 1),
        (10, 5, 3),
        (14, 1, 2),
    ];
    // Shorten the answer to leave space for the drummer, and push
    // the last repeat up to an octave before the band cuts out.
    let riff: Phrase = match b {
        3 | 11 | 27 | 35 => &[(0, 0, 2), (3, 0, 1), (4, 3, 3), (7, 0, 2)],
        23 | 47 => &[(0, 0, 2), (3, 0, 1), (4, 3, 3), (7, 5, 2), (10, 12, 3)],
        _ if b.is_multiple_of(2) => A,
        _ => B,
    };
    match b {
        0..4 => {
            s.riff(38, 0.95, riff);
            s.hits(Kick, 0.92, &[0, 4, 8, 12]);
            s.hits(Iron, 0.42, &[2, 10]);
            s.hits(Piston, 0.42, &[0, 8]);
            s.hits(Field, 0.62, &[4, 12]);
            s.hits(Field, 0.27, &[6, 7, 11, 14, 15]);
        }
        4..12 | 20..28 | 44..48 => {
            s.riff(38, 1.0, riff);
            s.beat(
                1.0,
                if b.is_multiple_of(2) {
                    &[0, 3, 7, 9, 14]
                } else {
                    &[0, 3, 7, 10, 14]
                },
                &[4, 12],
            );
            s.hats(1.0);
            s.hits(Open, 0.24, &[6]);
            if (8..12).contains(&b) || b >= 24 {
                s.line(
                    Horn,
                    50,
                    0.42,
                    if b.is_multiple_of(2) {
                        &[(4, 7, 3), (12, 12, 2), (14, 10, 2)]
                    } else {
                        &[(0, 7, 5), (10, 5, 3), (14, 1, 2)]
                    },
                );
            } else {
                s.hits(Iron, 0.29, &[7, 10]);
                s.play(Tom, 10, 40, 0, 0.48, -0.3);
            }
        }
        28..36 => {
            s.line(Bass, 26, 0.39, riff);
            s.hits(Kick, 0.92, &[0, 4, 8, 12]);
            s.hits(Iron, 0.36, &[2, 7, 10, 13]);
            s.hits(Field, 0.53, &[4, 12]);
            s.hits(Field, 0.22, &[3, 6, 7, 11, 13, 14, 15]);
            s.line(
                Acid,
                50,
                0.19,
                &[(2, 0, 1), (6, 12, 1), (9, 0, 1), (11, 3, 2), (14, 7, 1)],
            );
            s.line(
                Strings,
                62,
                0.17,
                if b.is_multiple_of(2) {
                    &[(0, 0, 10), (10, 3, 6)]
                } else {
                    &[(0, 5, 6), (6, 3, 4), (10, 1, 6)]
                },
            );
            if b >= 32 {
                s.line(Power, 38, 0.41, &[(0, 0, 5), (10, 3, 3)]);
                s.hits(Snare, 0.75, &[4, 12]);
            }
        }
        _ => {
            let root = [46, 48, 38, 41][b % 4];
            s.riff(root, 1.0, &[(0, 0, 6), (6, 0, 2), (8, 0, 2), (11, 0, 5)]);
            s.chord(Strings, root + 12, &[0, 7], 0.135, 16);
            let melody: Phrase = match b % 4 {
                0 => &[(0, 6, 2), (2, 5, 4), (6, 3, 5), (12, 0, 4)],
                1 => &[(0, 2, 6), (6, 5, 2), (8, 7, 6)],
                2 => &[(0, 12, 7), (8, 10, 3), (11, 7, 4)],
                _ => &[(0, 8, 6), (6, 7, 3), (10, 3, 4)],
            };
            s.line(if b < 36 { Horn } else { Solo }, 62, 0.43, melody);
            if b >= 40 {
                s.line(Horn, 50, 0.37, melody);
            }
            s.beat(1.0, &[0, 3, 6, 8, 11, 14], &[4, 12]);
            s.hats(1.0);
            s.hits(Open, 0.23, &[2, 10]);
        }
    }
    if [12, 36].contains(&b) {
        s.hits(Rise, 0.41, &[0]);
    }
    if [4, 12, 20, 28, 36, 44].contains(&b) {
        s.hits(Crash, 0.48, &[0]);
    }
    match b {
        3 | 19 | 35 => s.fill(),
        11 | 27 | 43 => {
            s.hits(Snare, 0.55, &[10, 14, 15]);
            s.hits(Field, 0.34, &[9, 11, 13]);
        }
        _ => {}
    }
}

/// Phase Relay. A broken beat against a straight sequencer. The music
/// changes gear when the kick catches up with the quarter notes.
fn phase_relay(s: &mut Band, b: usize) {
    const SEQ: Phrase = &[
        (0, 0, 2),
        (2, 12, 1),
        (5, 0, 1),
        (6, 7, 2),
        (9, 0, 1),
        (10, 12, 1),
        (12, 0, 2),
        (15, 10, 1),
    ];
    let root = [42, 42, 45, 40][b % 4];
    match b {
        12..20 | 40..48 => {
            let bass = [38, 40, 42, 45][b % 4];
            s.beat(0.94, &[0, 4, 8, 12], &[4, 12]);
            s.hits(Open, 0.24, &[2, 6, 10, 14]);
            s.hits(Hat, 0.12, &[1, 3, 7, 9, 11, 15]);
            s.line(
                Bass,
                bass - 12,
                0.43,
                &[(2, 0, 2), (6, 0, 2), (10, 0, 2), (14, 0, 2)],
            );
            s.chord(Strings, bass + 12, &[0, 7], 0.13, 16);
            let hook: Phrase = match b % 4 {
                0 => &[(0, 7, 5), (6, 4, 2), (9, 0, 3), (14, 4, 2)],
                1 => &[(0, 2, 3), (4, 2, 2), (7, 7, 6)],
                2 => &[(2, 9, 3), (6, 7, 2), (9, 4, 3), (14, 0, 2)],
                _ => &[(0, -1, 4), (6, 0, 3), (10, 4, 5)],
            };
            s.line(Acid, 62, 0.25, hook);
            s.line(Horn, 50, 0.29, hook);
            s.line(Pulse, 74, 0.12, hook);
            if b >= 40 {
                s.line(Power, bass, 0.26, &[(0, 0, 4), (7, 0, 3), (12, 0, 3)]);
            }
        }
        20..24 | 32..40 => {
            // The sequence changes hands, climbing out of the bass.
            s.chord(Strings, root + 12, &[0, 7, 14], 0.15, 16);
            s.line(Pulse, root + 12, 0.25, SEQ);
            s.line(Bass, root - 12, 0.34, &[(0, 0, 9), (10, 7, 5)]);
            s.hits(Iron, 0.25, &[2, 6, 11]);
            if !(32..36).contains(&b) {
                s.beat(0.8, &[0, 6, 10], &[8]);
                s.hats(0.9);
            }
            if b >= 36 {
                s.line(Acid, root, 0.18, SEQ);
                s.hits(Field, 0.35, &[4, 7, 10, 13, 14, 15]);
            }
        }
        _ => {
            let sequence: Phrase = if b % 4 == 3 {
                &[
                    (0, 0, 2),
                    (2, 12, 1),
                    (5, 0, 1),
                    (6, 7, 3),
                    (10, 10, 1),
                    (12, 12, 1),
                    (14, 13, 1),
                ]
            } else {
                SEQ
            };
            s.line(Acid, root, 0.32, sequence);
            s.line(
                Bass,
                root - 12,
                0.37,
                &[(0, 0, 2), (5, 0, 3), (9, 0, 2), (12, 0, 3)],
            );
            if b.is_multiple_of(2) {
                s.beat(1.0, &[0, 6, 9, 10], &[4, 12]);
                s.hits(Field, 0.32, &[7, 15]);
            } else {
                s.beat(1.0, &[0, 3, 6, 11, 14], &[4, 10, 13]);
                s.hits(Field, 0.25, &[8, 15]);
            }
            s.hats(1.02);
            s.hits(Hat, 0.15, &[3, 7, 11, 13, 15]);
            if (4..12).contains(&b) || (24..32).contains(&b) {
                s.line(Power, root, 0.31, &[(0, 0, 3), (6, 0, 2), (10, 7, 3)]);
                s.hits(Open, 0.23, &[6, 14]);
            }
            if b >= 8 {
                s.line(
                    Pulse,
                    root + 24,
                    0.21,
                    &[(2, 0, 1), (5, 7, 1), (10, 0, 1), (15, 10, 1)],
                );
            }
        }
    }
    if [4, 12, 24, 40].contains(&b) {
        s.hits(Rise, 0.41, &[0]);
        s.hits(Crash, 0.49, &[0]);
    }
    if [11, 19, 31, 39, 47, 51].contains(&b) {
        s.hits(Snare, 0.52, &[10, 11, 14, 15]);
    }
}

/// Graveyard Shift. Swing the sixteenths. The hammer on the left and
/// the higher ringing metal on the right keep time under the bass solo.
fn graveyard_shift(s: &mut Band, b: usize) {
    const BASS: [Phrase; 2] = [
        &[
            (0, 0, 3),
            (3, 12, 1),
            (6, 0, 2),
            (9, 3, 2),
            (11, 5, 2),
            (14, 3, 1),
        ],
        &[
            (0, 0, 3),
            (5, 0, 1),
            (6, 10, 3),
            (10, 7, 2),
            (13, 6, 1),
            (14, 5, 2),
        ],
    ];
    let root = if b % 8 == 6 { 42 } else { 37 };
    if (12..20).contains(&b) || (28..36).contains(&b) {
        let chord = [37, 40, 42, 43][b % 4];
        s.riff(
            chord,
            0.96,
            &[(0, 0, 5), (6, 0, 1), (7, 0, 1), (9, 0, 3), (14, -1, 2)],
        );
        s.beat(0.96, &[0, 6, 7, 9, 14], &[4, 12]);
        s.hits(Open, 0.24, &[2, 6, 10, 14]);
        s.line(
            if b < 20 { Horn } else { Solo },
            61,
            0.42,
            match b % 4 {
                0 => &[(0, 7, 6), (9, 6, 2), (11, 5, 2), (14, 3, 2)],
                1 => &[(0, 7, 7), (9, 10, 5)],
                2 => &[(0, 12, 4), (5, 12, 3), (9, 15, 6)],
                _ => &[(0, 12, 6), (6, 10, 5), (11, 6, 4)],
            },
        );
    } else {
        s.line(Bass, root - 12, 0.46, BASS[b % 2]);
        s.hits(Iron, 0.42, &[4, 11, 14]);
        s.hits(Piston, 0.45, &[0, 9]);
        s.play(Iron, 0, 51, 0, 0.5, -0.5);
        s.play(Iron, 6, 51, 0, 0.31, -0.5);
        if (20..24).contains(&b) || b < 2 {
            s.hits(Kick, 0.78, &[0, 6, 11]);
            s.hits(Field, 0.32, &[3, 7, 12, 15]);
            s.line(Keys, root + 24, 0.31, &[(4, 0, 2), (9, 3, 1), (11, 0, 3)]);
        } else {
            s.beat(1.0, &[0, 3, 6, 9, 11], &[4, 12]);
            s.hats(0.93);
            s.hits(Field, 0.23, &[5, 7, 10, 15]);
            if !(8..36).contains(&b) {
                s.line(
                    Acid,
                    root + 12,
                    0.19,
                    &[(2, 0, 1), (5, 7, 1), (8, 10, 1), (13, 7, 1)],
                );
                s.line(Chug, root, 0.35, &[(0, 0, 2), (6, 0, 2), (11, 5, 2)]);
            } else {
                s.line(Power, root, 0.39, BASS[b % 2]);
                s.line(Horn, root + 12, 0.32, &[(3, 7, 2), (6, 10, 2), (14, 5, 2)]);
            }
        }
    }
    if [12, 20, 28, 36].contains(&b) {
        s.hits(Crash, 0.46, &[0]);
    }
    if [7, 23, 39].contains(&b) {
        s.line(
            Solo,
            61,
            0.27,
            &[(6, 3, 3), (9, 5, 2), (11, 6, 1), (12, 7, 4)],
        );
    }
    if [11, 19, 27, 35, 39].contains(&b) {
        s.fill();
    }
}

/// Numbers Station. A clipped radio pulse in the right ear, electric
/// piano in the left. The clean guitar takes the lead over the same chords.
fn numbers_station(s: &mut Band, b: usize) {
    let (bass, chord) = [
        (31, [53, 58, 62]),
        (31, [54, 58, 62]),
        (39, [55, 58, 62]),
        (38, [54, 57, 63]),
    ][b % 4];
    let signal: Phrase = if b.is_multiple_of(2) {
        &[(0, 0, 2), (3, 0, 1), (6, 12, 1), (11, 0, 2)]
    } else {
        &[(2, 0, 1), (5, 12, 1), (8, 0, 1), (13, 12, 2)]
    };
    if b < 8 || (20..28).contains(&b) || b >= 40 {
        for &(at, interval, length) in signal {
            s.play(Pulse, at, chord[1] + interval, length, 0.125, 0.58);
        }
        for (i, key) in chord.into_iter().enumerate() {
            s.play(Keys, 2 * i as i32, key, 10, 0.24, -0.47);
        }
    }
    s.chord(Strings, 0, &chord, 0.115, 16);
    if (20..24).contains(&b) {
        s.line(Bass, bass, 0.27, &[(0, 0, 15)]);
        s.line(
            Twang,
            bass + 12,
            0.25,
            &[(0, 0, 2), (3, 0, 1), (7, 7, 2), (10, 6, 4)],
        );
    } else {
        s.line(
            Bass,
            bass,
            0.32,
            &[(0, 0, 5), (6, 7, 2), (9, 0, 3), (14, 12, 2)],
        );
    }
    if b < 4 || (20..24).contains(&b) {
        s.hits(Kick, 0.57, &[0, 9]);
        s.hits(Field, 0.38, &[8]);
        s.hits(Hat, 0.18, &[2, 5, 10, 14]);
    } else {
        s.beat(0.82, &[0, 6, 9, 14], &[4, 12]);
        s.hits(Field, 0.24, &[3, 7, 10, 15]);
        s.hats(0.87);
        s.hits(Open, 0.15, &[10]);
    }
    if (8..20).contains(&b) || (28..40).contains(&b) {
        let theme: Phrase = match b % 4 {
            0 => &[(0, 0, 2), (3, 3, 2), (5, 7, 5), (12, 5, 4)],
            1 => &[(2, 6, 3), (6, 3, 2), (9, 0, 6)],
            2 => &[(0, 7, 2), (3, 8, 5), (10, 7, 2), (14, 3, 2)],
            _ => &[(0, 2, 6), (7, -1, 3), (12, -5, 4)],
        };
        if (16..20).contains(&b) || (36..40).contains(&b) {
            s.line(Keys, 67, 0.19, theme);
        }
        s.line(if b < 32 { Twang } else { Solo }, 55, 0.33, theme);
        if (12..20).contains(&b) || b >= 32 {
            s.line(Horn, bass + 12, 0.29, &[(4, 7, 2), (6, 7, 1), (12, 12, 3)]);
            s.hits(Iron, 0.19, &[11]);
        }
        if b >= 32 {
            s.line(Power, bass + 12, 0.22, &[(0, 0, 6), (9, 0, 3)]);
        }
    }
    if [8, 20, 28, 32, 40].contains(&b) {
        s.hits(Rise, 0.31, &[0]);
        s.hits(Crash, 0.35, &[0]);
    }
}

/// Overcrank. Muted groups of three against a straight backbeat. Leave
/// a beat of air at the end of the run before the half-time breakdown.
fn overcrank(s: &mut Band, b: usize) {
    const DRIVE: Phrase = &[
        (0, 0, 1),
        (1, 0, 1),
        (3, 0, 2),
        (6, 0, 1),
        (7, 0, 1),
        (9, 3, 3),
        (12, 0, 1),
        (13, 0, 1),
        (15, 1, 1),
    ];
    const TURN: Phrase = &[
        (0, 0, 2),
        (3, 0, 1),
        (4, 0, 1),
        (6, 7, 3),
        (9, 6, 3),
        (12, 5, 3),
    ];
    match b {
        12..20 | 40..52 => {
            let root = [40, 43, 38, 45][b % 4];
            s.riff(
                root,
                1.0,
                &[(0, 0, 5), (6, 0, 1), (7, 0, 1), (8, 0, 6), (14, 0, 2)],
            );
            s.beat(1.0, &[0, 2, 6, 7, 8, 10, 14], &[4, 12]);
            s.hits(Open, 0.24, &[0, 4, 8, 12]);
            s.hits(Hat, 0.22, &[2, 6, 10, 14]);
            let lead: Phrase = match b % 4 {
                0 => &[(0, 12, 4), (5, 10, 2), (8, 12, 7)],
                1 => &[(0, 7, 5), (6, 10, 3), (9, 7, 5)],
                2 => &[(0, 5, 4), (4, 2, 2), (6, 5, 4), (12, 7, 4)],
                _ => &[(0, 9, 8), (9, 7, 2), (12, 5, 2), (14, 3, 2)],
            };
            s.line(Solo, 64, 0.37, lead);
            if b >= 44 {
                s.line(Horn, 52, 0.32, lead);
            }
        }
        28..36 => {
            s.line(Bass, 28, 0.41, DRIVE);
            s.beat(0.99, &[0, 3, 6, 12, 13], &[8]);
            s.hits(Iron, 0.42, &[0, 6, 9]);
            s.hits(Piston, 0.47, &[3, 12]);
            s.line(
                Acid,
                52,
                0.25,
                &[(0, 0, 2), (6, 7, 2), (9, 3, 2), (15, 1, 1)],
            );
            if b >= 32 {
                s.line(Power, 40, 0.37, &[(0, 0, 3), (6, 1, 3), (12, 3, 3)]);
                s.hits(Field, 0.37, &[4, 7, 10, 11, 13, 14, 15]);
            }
        }
        27 | 55 => {
            s.riff(40, 1.0, &[(0, 0, 3), (3, 3, 3), (6, 1, 3), (9, 0, 3)]);
            s.hits(Kick, 1.0, &[0, 3, 6, 9]);
            s.hits(Snare, 0.9, &[0, 3, 6, 9]);
        }
        _ => {
            let turn = b % 4 == 3;
            let root = if [6, 10, 22, 38, 54].contains(&b) {
                43
            } else {
                40
            };
            let riff = if turn { TURN } else { DRIVE };
            s.riff(root, 1.0, riff);
            s.beat(
                1.0,
                if turn {
                    &[0, 3, 6, 9, 12]
                } else {
                    &[0, 1, 3, 6, 7, 9, 12, 13]
                },
                &[4, 12],
            );
            s.hats(1.06);
            if (4..12).contains(&b) || (20..28).contains(&b) {
                s.line(Acid, root + 12, 0.2, riff);
                s.hits(Open, 0.22, &[6, 14]);
            }
        }
    }
    if [0, 4, 12, 20, 28, 36, 40, 48, 52].contains(&b) {
        s.hits(Crash, 0.5, &[0]);
    }
    if [11, 19, 35, 39, 51].contains(&b) {
        s.fill();
    }
}

/// Copperhead. Three tuned drums trade a pattern across the stereo field.
/// Against the low drone, the upper parts alternate minor and major thirds.
fn copperhead(s: &mut Band, b: usize) {
    let root = [38, 39, 38, 36][b % 4];
    let answer = match b % 4 {
        1 => [9, 12, 15],
        3 => [10, 11, 14],
        _ => [8, 10, 13],
    };
    for [low, high, mid] in [[0, 3, 6], answer] {
        s.play(Tom, low, 38, 0, 0.6, -0.12);
        s.play(Tom, high, 50, 0, 0.46, -0.61);
        s.play(Tom, mid, 45, 0, 0.53, 0.55);
    }
    s.line(Bass, root - 12, 0.33, &[(0, 0, 6), (8, 0, 3), (13, 7, 3)]);
    if b < 4 || (20..28).contains(&b) || b >= 40 {
        s.chord(Choir, root + 12, &[0, 7, 12], 0.19, 16);
        s.line(Keys, root + 24, 0.2, &[(3, 7, 3), (6, 12, 4), (13, 7, 2)]);
        s.hits(Iron, 0.23, &[4, 12]);
        if (24..28).contains(&b) {
            s.cadence(0.68);
        }
    } else {
        s.beat(0.91, &[0, 6, 8, 13], &[4, 12]);
        s.hats(0.8);
        s.line(
            Acid,
            root,
            0.22,
            &[(0, 0, 2), (3, 12, 2), (6, 0, 2), (10, 7, 2), (13, 0, 3)],
        );
        if (12..20).contains(&b) || (28..36).contains(&b) {
            s.line(
                Power,
                root,
                0.36,
                &[(0, 0, 4), (6, 0, 2), (8, 0, 3), (13, 7, 3)],
            );
            s.line(Choir, 62, 0.28, &[(0, 0, 8), (8, 7, 8)]);
        }
    }
    if (8..20).contains(&b) || (28..40).contains(&b) {
        let melody: Phrase = match b % 4 {
            0 => &[(0, 7, 5), (6, 8, 2), (9, 7, 4), (13, 4, 2)],
            1 => &[(0, 5, 6), (6, 3, 3), (10, 1, 5)],
            2 => &[(0, 0, 6), (6, 1, 2), (8, 4, 4), (13, 7, 3)],
            _ => &[(0, 5, 3), (3, 3, 3), (6, 0, 8)],
        };
        s.line(if b < 20 { Twang } else { Horn }, 62, 0.36, melody);
    }
    if [4, 12, 20, 28, 36, 40].contains(&b) {
        s.hits(Rise, 0.33, &[0]);
        s.hits(Crash, 0.41, &[0]);
    }
}
