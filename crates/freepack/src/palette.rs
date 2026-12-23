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
    /// Violet.
    Violet,
    /// Teal.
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
    [[0.04, 0.04, 0.05], [0.42, 0.42, 0.43], [0.95, 0.95, 0.95]],
    [[0.05, 0.07, 0.11], [0.33, 0.42, 0.53], [0.80, 0.90, 0.98]],
    [[0.09, 0.08, 0.07], [0.50, 0.47, 0.42], [0.90, 0.87, 0.78]],
    [[0.09, 0.05, 0.03], [0.41, 0.28, 0.17], [0.76, 0.59, 0.40]],
    [[0.17, 0.11, 0.04], [0.66, 0.51, 0.28], [0.98, 0.88, 0.62]],
    [[0.06, 0.11, 0.03], [0.31, 0.42, 0.15], [0.67, 0.74, 0.36]],
    [[0.02, 0.07, 0.04], [0.12, 0.31, 0.15], [0.43, 0.64, 0.33]],
    [[0.02, 0.06, 0.15], [0.10, 0.31, 0.49], [0.56, 0.82, 0.90]],
    [[0.12, 0.04, 0.02], [0.58, 0.26, 0.09], [0.98, 0.65, 0.33]],
    [[0.22, 0.02, 0.01], [0.93, 0.33, 0.04], [1.00, 0.95, 0.60]],
    [[0.06, 0.03, 0.14], [0.34, 0.20, 0.54], [0.80, 0.70, 0.96]],
    [[0.01, 0.10, 0.11], [0.08, 0.48, 0.47], [0.62, 0.98, 0.90]],
    [[0.20, 0.27, 0.40], [0.64, 0.72, 0.83], [1.00, 1.00, 1.00]],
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
    [0.86, 0.52, 0.96],
    [0.60, 0.12, 0.80],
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

/// What a lamp of index `c` leaves when it is out: its own hue, dark.
pub fn dead(c: u8) -> u8 {
    toned(master()[usize::from(c)].map(|v| 0.05 + 0.5 * v), 0.55)
}

/// The lamp index nearest to `c`.
pub fn lamp(c: Rgb) -> u8 {
    let mut best = (f32::MAX, 0);
    for (i, &p) in LAMP_COLOURS.iter().enumerate() {
        let d = distance(c, p);
        if d < best.0 {
            best = (d, i);
        }
    }
    LAMPS + best.1 as u8
}

/// The colour of a lamp's surface where it is `t` bright, from 0 at its
/// cool rim to 1 at its core.
pub fn burning(c: Rgb, t: f32) -> u8 {
    use Ramp::{Fire, Grass, Leaf, Teal};
    let l = |k: u8| LAMPS + k;
    let steps: [u8; 7] = match lamp(c) - LAMPS {
        2 => [Fire.at(8), Fire.at(10), l(2), l(2), Fire.at(13), l(1), l(0)],
        3 => [Fire.at(4), Fire.at(6), l(3), Fire.at(9), l(2), l(1), l(1)],
        6 => [
            Leaf.at(8),
            l(7),
            Grass.at(11),
            l(6),
            l(6),
            Grass.at(15),
            l(1),
        ],
        8 => [Teal.at(5), l(9), Teal.at(10), l(8), l(8), Teal.at(15), l(0)],
        other => return l(other),
    };
    steps[(t.clamp(0.0, 0.999) * 7.0) as usize]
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
            // Row 4 is an upright face and about 26 the best lit one
            // (S-0105 claim 17), so the rise is gentle to keep decks readable.
            let f = 0.72 + 0.58 * (q as f32 / 26.0);
            let mut row = [0u8; 256];
            for (c, v) in row.iter_mut().enumerate().skip(1) {
                *v = match c {
                    16..=31 => (c as f32 + (1.05 - f) * 14.0).round().clamp(16.0, 30.0) as u8,
                    32..=239 => nearest(m[c].map(|x| x * f)),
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
