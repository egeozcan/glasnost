//! The pack's master palette, its colour matching and the voxel lighting
//! table.
//!
//! Every picture of the pack is drawn against one palette layout, so a
//! sprite looks right through any of the palette files:
//!
//! | Index | Use |
//! |---|---|
//! | 0 | transparent |
//! | 1 | shadow |
//! | 2 – 15 | interface colours |
//! | 16 – 31 | house colour, bright to dark |
//! | 32 – 239 | thirteen ramps of sixteen shades, dark to bright |
//! | 240 – 254 | lamps: colours the light does not change |
//! | 255 | white |

use std::sync::OnceLock;

use glasnost_fmt::image::{Palette, Rgb8};
use glasnost_fmt::pal::Palette6;
use glasnost_fmt::vpl::Vpl;

/// A colour with components from 0 to 1.
pub type Rgb = [f32; 3];

/// The shadow index.
pub const SHADOW: u8 = 1;
/// The first house-colour index (the brightest shade).
// spec: S-0103 Constants (remap range 16 … 31, 16 the brightest)
pub const HOUSE: u8 = 16;
/// The first ramp index.
const RAMPS_START: usize = 32;
/// Shades per ramp.
const RAMP_LEN: usize = 16;
/// The first lamp index.
// spec: S-0103 Constants (tint-exempt range 240 … 254)
pub const LAMPS: u8 = 240;

/// The ramps' names, as offsets of sixteen from index 32.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Ramp {
    /// Neutral grey.
    Grey,
    /// Blue-grey steel.
    Steel,
    /// Warm grey concrete.
    Concrete,
    /// Brown earth.
    Earth,
    /// Yellow sand.
    Sand,
    /// Meadow green.
    Grass,
    /// Deep foliage green.
    Leaf,
    /// Water blue.
    Water,
    /// Rust orange.
    Rust,
    /// Fire, from dark red to pale yellow.
    Fire,
    /// Signal yellow: engineers, warning stripes, gold.
    Signal,
    /// Patina: green copper, from near black to pale.
    Teal,
    /// Snow, from blue shadow to white.
    Snow,
}

impl Ramp {
    /// The palette index of shade `s`, 0 (dark) to 15 (bright).
    pub fn at(self, s: i32) -> u8 {
        (RAMPS_START + self as usize * RAMP_LEN) as u8 + s.clamp(0, 15) as u8
    }
}

/// Key colours of each ramp: dark, middle, bright.
const KEYS: [[Rgb; 3]; 13] = [
    [[0.02, 0.02, 0.03], [0.34, 0.34, 0.34], [0.96, 0.95, 0.92]],
    [[0.03, 0.04, 0.06], [0.30, 0.35, 0.40], [0.88, 0.93, 0.97]],
    [[0.06, 0.05, 0.05], [0.42, 0.40, 0.36], [0.88, 0.85, 0.77]],
    [[0.06, 0.04, 0.03], [0.32, 0.24, 0.16], [0.68, 0.56, 0.41]],
    [[0.10, 0.07, 0.03], [0.50, 0.40, 0.23], [0.98, 0.88, 0.62]],
    [[0.04, 0.06, 0.02], [0.24, 0.29, 0.13], [0.57, 0.58, 0.33]],
    [[0.02, 0.04, 0.03], [0.12, 0.21, 0.12], [0.41, 0.49, 0.30]],
    [[0.02, 0.05, 0.09], [0.09, 0.22, 0.33], [0.52, 0.70, 0.78]],
    [[0.07, 0.03, 0.02], [0.38, 0.20, 0.12], [0.86, 0.60, 0.40]],
    [[0.18, 0.02, 0.01], [0.88, 0.32, 0.04], [1.00, 0.95, 0.62]],
    [[0.08, 0.05, 0.01], [0.56, 0.42, 0.06], [0.99, 0.90, 0.40]],
    [[0.02, 0.05, 0.05], [0.16, 0.31, 0.28], [0.74, 0.90, 0.80]],
    [[0.18, 0.22, 0.28], [0.59, 0.63, 0.68], [0.98, 0.98, 0.98]],
];

/// The colour at a place from 0 (dark) to 1 (bright) of a ramp.
pub fn shade(r: Ramp, t: f32) -> Rgb {
    along(&KEYS[r as usize], t.clamp(0.0, 1.0))
}

fn along(k: &[Rgb; 3], t: f32) -> Rgb {
    if t < 0.5 {
        lerp(k[0], k[1], t * 2.0)
    } else {
        lerp(k[1], k[2], t * 2.0 - 1.0)
    }
}

/// The lamp colours, from index 240.
const LAMP_COLOURS: [Rgb; 15] = [
    [1.0, 1.0, 1.0],
    [1.0, 0.97, 0.55],
    [1.0, 0.72, 0.18],
    [1.0, 0.38, 0.08],
    [1.0, 0.10, 0.08],
    [0.55, 0.05, 0.05],
    [0.58, 0.94, 0.30],
    [0.16, 0.56, 0.14],
    [0.46, 0.93, 0.94],
    [0.05, 0.62, 0.70],
    [0.35, 0.62, 1.0],
    [0.12, 0.25, 0.85],
    [0.36, 0.74, 0.20],
    [0.09, 0.34, 0.10],
    [0.80, 0.85, 0.90],
];

/// The interface colours, from index 2.
const UI: [Rgb; 14] = [
    [0.10, 0.10, 0.12],
    [0.20, 0.85, 0.25],
    [0.98, 0.85, 0.15],
    [0.95, 0.18, 0.12],
    [0.20, 0.45, 0.95],
    [0.10, 0.45, 0.14],
    [0.55, 0.45, 0.06],
    [0.50, 0.08, 0.06],
    [0.10, 0.20, 0.50],
    [0.30, 0.32, 0.36],
    [0.52, 0.54, 0.58],
    [0.75, 0.40, 0.95],
    [0.98, 0.60, 0.15],
    [1.0, 1.0, 1.0],
];

fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// The master palette's colours.
pub fn master() -> &'static [Rgb; 256] {
    static MASTER: OnceLock<[Rgb; 256]> = OnceLock::new();
    MASTER.get_or_init(|| {
        let mut out = [[0.0; 3]; 256];
        out[2..16].copy_from_slice(&UI);
        for i in 0..16 {
            // The neutral look of the house range: a plain red ramp.
            let v = 1.0 - i as f32 / 15.0;
            out[usize::from(HOUSE) + i] = [0.98 * v, 0.24 * v * v, 0.20 * v * v];
        }
        for (r, k) in KEYS.iter().enumerate() {
            for s in 0..RAMP_LEN {
                let t = s as f32 / (RAMP_LEN - 1) as f32;
                out[RAMPS_START + r * RAMP_LEN + s] = along(k, t);
            }
        }
        out[usize::from(LAMPS)..255].copy_from_slice(&LAMP_COLOURS);
        out[255] = [1.0; 3];
        out
    })
}

/// How a theater's palettes differ from the master: a gain per component
/// over the ramps.
#[derive(Clone, Copy, Debug)]
pub struct Grade(pub Rgb);

/// The palette file of `grade` applied to the master (components 0 – 63).
pub fn file(grade: Grade) -> Vec<u8> {
    let m = master();
    let mut p = Palette {
        colors: [Rgb8::new(0, 0, 0); 256],
    };
    for (i, c) in m.iter().enumerate() {
        let g = if (RAMPS_START..usize::from(LAMPS)).contains(&i) {
            grade.0
        } else {
            [1.0; 3]
        };
        let v = [0, 1, 2].map(|k| (c[k] * g[k] * 255.0).clamp(0.0, 255.0) as u8);
        p.colors[i] = Rgb8::new(v[0], v[1], v[2]);
    }
    Palette6::from_palette(&p).write()
}

fn distance(a: Rgb, b: Rgb) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let l = 0.3 * d[0] + 0.55 * d[1] + 0.15 * d[2];
    0.35 * d[0] * d[0] + 0.5 * d[1] * d[1] + 0.25 * d[2] * d[2] + 1.2 * l * l
}

fn search(c: Rgb) -> u8 {
    let m = master();
    let mut best = (f32::MAX, 0);
    for (i, &p) in m
        .iter()
        .enumerate()
        .take(usize::from(LAMPS))
        .skip(RAMPS_START)
    {
        let d = distance(c, p);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1 as u8
}

/// The index nearest to `c` among all that keep their colour on the
/// screen, interface colours and lamps included.
pub fn any(c: Rgb) -> u8 {
    let m = master();
    let keep = (2..usize::from(HOUSE)).chain(RAMPS_START..255);
    keep.min_by(|&a, &b| distance(c, m[a]).total_cmp(&distance(c, m[b])))
        .unwrap_or(2) as u8
}

/// The ramp index nearest to `c` (never transparent, shadow, house colour
/// or lamp).
pub fn nearest(c: Rgb) -> u8 {
    const N: usize = 48;
    static CUBE: OnceLock<Vec<u8>> = OnceLock::new();
    let cube = CUBE.get_or_init(|| {
        let f = |i: usize| i as f32 / (N - 1) as f32;
        (0..N * N * N)
            .map(|i| search([f(i / N / N), f(i / N % N), f(i % N)]))
            .collect()
    });
    let q = c.map(|v| (v.clamp(0.0, 1.0) * (N - 1) as f32 + 0.5) as usize);
    cube[(q[0] * N + q[1]) * N + q[2]]
}

/// The colour `n` shades darker in its own ramp; lamps stay lit.
pub fn darker(c: u8, n: u8) -> u8 {
    if (HOUSE..HOUSE + 16).contains(&c) {
        (c + n).min(HOUSE + 13)
    } else if (RAMPS_START..usize::from(LAMPS)).contains(&usize::from(c)) {
        c - n.min((c % 16).saturating_sub(1))
    } else {
        c
    }
}

/// `c` at `tone` times its brightness, kept within the ramp nearest to it,
/// so that light and shade never change its hue.
pub fn toned(c: Rgb, tone: f32) -> u8 {
    let bright = |c: Rgb| 0.30 * c[0] + 0.55 * c[1] + 0.15 * c[2];
    let ramp = (usize::from(nearest(c)) - RAMPS_START) / RAMP_LEN;
    let want = bright(c) * tone;
    let m = master();
    let start = RAMPS_START + ramp * RAMP_LEN;
    let gap = |i: usize| (bright(m[i]) - want).abs();
    let best = (start..start + RAMP_LEN).min_by(|&a, &b| gap(a).total_cmp(&gap(b)));
    best.unwrap_or(start) as u8
}

/// As [`toned`], but moved by `shine`, from 0 to 1, toward the bright end of
/// the ramp.
pub fn lit(c: Rgb, tone: f32, shine: f32) -> u8 {
    let i = usize::from(toned(c, tone)) - RAMPS_START;
    let (ramp, s) = (i / RAMP_LEN, (i % RAMP_LEN) as f32);
    // White is left to the light itself.
    let s = s + (13.0 - s).max(0.0) * shine;
    (RAMPS_START + ramp * RAMP_LEN + (s + 0.5) as usize) as u8
}

/// What a lamp of index `c` leaves when it is out: its own hue, dark.
pub fn dead(c: u8) -> u8 {
    // Embers die to dull red, not to olive.
    if (1..=4).contains(&(c - LAMPS)) {
        return Ramp::Fire.at(2);
    }
    toned(master()[usize::from(c)].map(|v| 0.05 + 0.5 * v), 0.55)
}

/// The lamp index nearest to `c`.
pub fn lamp(c: Rgb) -> u8 {
    let mut best = (f32::MAX, 0);
    for (i, &p) in LAMP_COLOURS.iter().enumerate() {
        let d = distance(c, p);
        // The two steps of acid light belong to the effects.
        if d < best.0 && i != 12 && i != 13 {
            best = (d, i);
        }
    }
    LAMPS + best.1 as u8
}

/// The colour of a lamp's surface where it is `t` bright, from 0 at its
/// cool rim to 1 at its core.
pub fn burning(c: Rgb, t: f32) -> u8 {
    use Ramp::{Fire, Grass, Leaf, Water};
    let l = |k: u8| LAMPS + k;
    let steps: &[u8] = match lamp(c) - LAMPS {
        2 => &[Fire.at(8), Fire.at(10), l(2), l(2), Fire.at(13), l(1), l(0)],
        3 => &[Fire.at(4), Fire.at(6), l(3), Fire.at(9), l(2), l(1), l(1)],
        6 => &[
            Leaf.at(3),
            Leaf.at(5),
            Leaf.at(7),
            Leaf.at(9),
            l(7),
            Grass.at(11),
            l(6),
            l(6),
            Grass.at(15),
            l(1),
        ],
        8 => &[
            Water.at(5),
            Water.at(7),
            l(9),
            Water.at(12),
            l(8),
            l(8),
            Water.at(15),
            l(0),
        ],
        other => return l(other),
    };
    steps[(t.clamp(0.0, 0.999) * steps.len() as f32) as usize]
}

/// The house-colour index of a brightness from 0 (black) to 1.
pub fn house(v: f32) -> u8 {
    // The darkest entry is always black (S-0103 claim 6), so stop short of it.
    HOUSE + ((1.0 - v.clamp(0.0, 1.0)) * 14.0 + 0.5) as u8
}

/// Shade rows of the lighting table.
const ROWS: usize = 32;

/// The voxel lighting table: each row is the palette seen at one shade.
pub fn lighting_table() -> Vec<u8> {
    let m = master();
    let rows = (0..ROWS)
        .map(|q| {
            // An upward face gets row 4 and the best lit side about 26
            // (S-0105 claim 17). Decks bring their own light in their
            // colour, so the rows can fall into deep shade and rise to the
            // glint of bare metal.
            let q = q as f32;
            // Sky reflected off a horizontal deck keeps the upper faces
            // readable over dark ground. The sun picks out just the rims.
            let f = 0.57 + 0.043 * q.min(15.0) + 0.020 * (q - 15.0).max(0.0);
            let glint = 0.018 * (q - 21.0).max(0.0);
            let mut row = [0u8; 256];
            for (c, v) in row.iter_mut().enumerate().skip(1) {
                *v = match c {
                    16..=31 => {
                        // Paint cannot be made brighter than the owner's
                        // colour, so a painted deck keeps more of its light.
                        let f = f.max(1.0 - 0.06 * (q - 4.0).abs());
                        let lit = (1.0 - (c as f32 - 16.0) / 14.0) * f;
                        (30.0 - lit * 14.0).round().clamp(16.0, 30.0) as u8
                    }
                    32..=239 => {
                        let ramp = (c - RAMPS_START) / RAMP_LEN;
                        let bright = |c: Rgb| 0.30 * c[0] + 0.55 * c[1] + 0.15 * c[2];
                        let want = bright(m[c]) * f + glint * (0.35 + bright(m[c]));
                        // What is bright already rises less: only lamps are
                        // white, and paint is as calm as that of a house.
                        let want = want.min(0.57 + 0.48 * (want - 0.57));
                        let start = RAMPS_START + ramp * RAMP_LEN;
                        let gap = |i: usize| (bright(m[i]) - want).abs();
                        (start..start + RAMP_LEN)
                            .min_by(|&a, &b| gap(a).total_cmp(&gap(b)))
                            .unwrap_or(c) as u8
                    }
                    _ => c as u8,
                };
            }
            row
        })
        .collect();
    let six = Palette6::parse(&file(Grade([1.0; 3]))).expect("our own palette parses");
    Vpl {
        header: [16, 31, ROWS as u32, 0],
        palette: six,
        rows,
        stated_rows: ROWS,
        short: false,
        trailing: false,
    }
    .write()
}

/// `c` moved `k` steps toward the bright end of its own ramp. Lamps, the
/// shadow and interface colours stay as they are.
pub fn step(c: u8, k: i32) -> u8 {
    let (c, ramps) = (i32::from(c), RAMPS_START as i32);
    let len = RAMP_LEN as i32;
    let house = i32::from(HOUSE);
    if (house..house + len).contains(&c) {
        // The owner's ramp runs from bright to dark.
        (c - k).clamp(house, house + len - 1) as u8
    } else if (ramps..i32::from(LAMPS)).contains(&c) {
        let foot = ramps + (c - ramps) / len * len;
        (c + k).clamp(foot, foot + len - 1) as u8
    } else {
        c as u8
    }
}

/// How bright a colour looks, from 0 to 1.
pub fn light(c: u8) -> f32 {
    let q = master()[usize::from(c)];
    0.30 * q[0] + 0.59 * q[1] + 0.11 * q[2]
}
