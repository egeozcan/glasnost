//! The ground: tiles of the six theaters, with trees, rocks, ore, walls,
//! crates, craters and the shroud.

use std::cell::RefCell;
use std::collections::BTreeMap;

use std::f32::consts::TAU;

use glasnost_fmt::tmp::{TmpTile, TmpWriter, WriteTile};

use crate::buildings::{Style, limb};
use crate::palette::{self, Ramp, Rgb};
use crate::solid::{
    HOUSE, Lens, Mat, Model, Pattern, Picture, V, glow, mat, noise, smooth, soft, sun,
};
use crate::sprite;

/// A theater.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theater {
    /// Meadows.
    Temperate,
    /// Snowfields.
    Snow,
    /// Town outskirts.
    Urban,
    /// Desert.
    Desert,
    /// City centre.
    NewUrban,
    /// The moon.
    Lunar,
}

/// The theaters in their fixed order.
pub const THEATERS: [Theater; 6] = [
    Theater::Temperate,
    Theater::Snow,
    Theater::Urban,
    Theater::Desert,
    Theater::NewUrban,
    Theater::Lunar,
];

/// The kinds of ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ground {
    /// The usual ground.
    Clear,
    /// Rough ground.
    Rough,
    /// Bare soil or sand.
    Sand,
    /// Growth.
    Green,
    /// Paving.
    Pave,
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

fn scale(a: Rgb, k: f32) -> Rgb {
    a.map(|v| v * k)
}

/// Noise over a cell that repeats at its edges, `n` waves across.
fn wrap(u: f32, v: f32, n: i32, k: i32) -> f32 {
    let (x, y) = (u * n as f32, v * n as f32);
    let (i, j) = (x.floor() as i32, y.floor() as i32);
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (a, b) = (s(x - x.floor()), s(y - y.floor()));
    let g = |di: i32, dj: i32| noise((i + di).rem_euclid(n), (j + dj).rem_euclid(n), k);
    let top = g(0, 0) + (g(1, 0) - g(0, 0)) * a;
    let low = g(0, 1) + (g(1, 1) - g(0, 1)) * a;
    top + (low - top) * b
}

/// Layered noise around 0.
fn grain(u: f32, v: f32, k: i32) -> f32 {
    0.30 * (wrap(u, v, 5, k) - 0.5)
        + 0.32 * (wrap(u, v, 11, k + 1) - 0.5)
        + 0.38 * (wrap(u, v, 26, k + 2) - 0.5)
}

/// How far a point is from the cell's edge, 0 there and 1 well inside.
fn inside(u: f32, v: f32) -> f32 {
    (u.min(v).min(1.0 - u).min(1.0 - v) * 5.0).clamp(0.0, 1.0)
}

/// The points along a cell's side at which a tile is painted.
const POINTS: i32 = 150;

/// What is kept: a theater, a kind of paint, a slope and a variant.
type Coat = (u8, u8, [u8; 4], i32);

thread_local! {
    /// The colours at the points of a cell, as far as they are known. Many
    /// tiles differ only in their light or in what covers the same ground.
    static COATS: RefCell<BTreeMap<Coat, Vec<Rgb>>> = const { RefCell::new(BTreeMap::new()) };
}

/// `f`, asked only once for each point of a tile.
fn kept(coat: Coat, u: f32, v: f32, f: impl FnOnce() -> Rgb) -> Rgb {
    let n = POINTS as f32;
    let (i, j) = ((u * n) as usize, (v * n) as usize);
    let point = |i: usize| (i as f32 + 0.5) / n;
    if i.max(j) >= POINTS as usize || point(i) != u || point(j) != v {
        return f();
    }
    let at = j * POINTS as usize + i;
    let known = COATS.with_borrow(|c| c.get(&coat).map(|c| c[at]));
    if let Some(c) = known.filter(|c| !c[0].is_nan()) {
        return c;
    }
    let c = f();
    COATS.with_borrow_mut(|all| {
        let blank = || vec![[f32::NAN; 3]; (POINTS * POINTS) as usize];
        all.entry(coat).or_insert_with(blank)[at] = c;
    });
    c
}

impl Theater {
    /// The letter suffix of its files.
    pub fn suffix(self) -> &'static str {
        match self {
            Theater::Temperate => "TEM",
            Theater::Snow => "SNO",
            Theater::Urban => "URB",
            Theater::Desert => "DES",
            Theater::NewUrban => "UBN",
            Theater::Lunar => "LUN",
        }
    }

    /// The name a map uses.
    pub fn name(self) -> &'static str {
        match self {
            Theater::Temperate => "TEMPERATE",
            Theater::Snow => "SNOW",
            Theater::Urban => "URBAN",
            Theater::Desert => "DESERT",
            Theater::NewUrban => "NEWURBAN",
            Theater::Lunar => "LUNAR",
        }
    }

    /// Its palettes' tint.
    pub fn grade(self) -> palette::Grade {
        palette::Grade(match self {
            Theater::Temperate => [1.0, 1.0, 1.0],
            Theater::Snow => [1.0, 1.0, 1.0],
            Theater::Urban => [1.0, 0.98, 0.96],
            Theater::Desert => [1.0, 0.99, 0.95],
            Theater::NewUrban => [0.98, 0.98, 1.0],
            Theater::Lunar => [1.0, 0.99, 0.98],
        })
    }

    /// The colour of `kind` at a point of a cell; `k` picks one of the
    /// variants, which differ only away from the edges.
    pub fn ground(self, kind: Ground, u: f32, v: f32, k: i32) -> Rgb {
        kept((self as u8, 1 + kind as u8, [0; 4], k), u, v, || {
            self.ground_at(kind, u, v, k)
        })
    }

    fn ground_at(self, kind: Ground, u: f32, v: f32, k: i32) -> Rgb {
        let c = self.earth(kind, u, v, k);
        let paved = kind == Ground::Pave
            || self == Theater::NewUrban && matches!(kind, Ground::Clear | Ground::Sand);
        if paved {
            return c;
        }
        // Clods and stones stand out: lit toward the sun, dark behind it,
        // each with its shadow.
        let deep = if inside(u, v) > 0.5 { 71 * k } else { 0 };
        let field = |u: f32, v: f32| {
            let s = kind as i32 * 13 + self as i32 * 37 + 400 + deep;
            0.62 * wrap(u, v, 13, s) + 0.38 * wrap(u, v, 7, s + 1)
        };
        let (rich, hard) = match (self, kind) {
            (Theater::Snow, Ground::Clear) => (0.78, 0.60),
            (_, Ground::Clear) => (0.735, 0.86),
            (_, Ground::Green) => (0.735, 0.86),
            _ => (0.69, 1.00),
        };
        const D: f32 = 0.032;
        let (here, sun, far) = (field(u, v), field(u - D, v + D), field(u + D, v - D));
        let slope = 0.40 * (here - sun);
        let k = if here > rich {
            if sun < rich {
                1.17
            } else if far < rich {
                0.90
            } else {
                1.05
            }
        } else if sun > rich {
            0.74
        } else {
            1.0
        };
        scale(c, 1.0 + hard * (k - 1.0 + slope))
    }

    /// The same before its relief.
    fn earth(self, kind: Ground, u: f32, v: f32, k: i32) -> Rgb {
        use Ground::{Clear, Green, Pave, Rough, Sand};
        // One pattern at the border, where cells meet, and each variant's own
        // inside, so that a field of one ground never shows its cells.
        let g = {
            let s = kind as i32 * 17 + self as i32 * 131;
            let f = if k > 0 { inside(u, v) } else { 0.0 };
            // Mixing two noises flattens them; make up for it.
            let full = 1.0 / (f * f + (1.0 - f) * (1.0 - f)).sqrt();
            (grain(u, v, s) * (1.0 - f) + grain(u, v, s + k * 577 + 3000) * f) * full
        };
        let own = |n: i32, s: i32| {
            (wrap(u, v, n, k * 53 + s + 900) - 0.5) * inside(u, v) * f32::from(u8::from(k > 0))
        };
        // Speckles: tufts, pebbles, cracks.
        let deep = if inside(u, v) > 0.5 { 97 * k } else { 0 };
        let dot = |n: i32, s: i32, p: f32| wrap(u, v, n, s + deep) > p;
        match (self, kind) {
            (Theater::Temperate | Theater::Urban, Clear) => {
                let base = if self == Theater::Temperate {
                    [0.30, 0.42, 0.15]
                } else {
                    [0.37, 0.41, 0.22]
                };
                let t = 1.0 + 0.50 * g + 0.14 * own(5, 0);
                let c = mix(base, [0.50, 0.50, 0.20], 0.33 + 0.42 * own(4, 1) + 0.5 * g);
                let c = scale(c, t);
                // Blades of grass, in dark tufts with bright tips.
                if dot(34, 41, 0.80) {
                    scale(c, 0.79)
                } else if dot(32, 43, 0.86) {
                    scale(c, 1.20)
                } else {
                    c
                }
            }
            (Theater::Temperate, Rough) => scale(
                mix([0.24, 0.33, 0.12], [0.38, 0.36, 0.17], 0.4 + 1.4 * g),
                0.95 + 0.9 * g + 0.3 * own(6, 2),
            ),
            (Theater::Urban, Rough) => scale([0.47, 0.42, 0.34], 0.92 + 1.1 * g + 0.3 * own(6, 2)),
            (Theater::Temperate | Theater::Urban, Sand) => {
                let c = scale([0.56, 0.42, 0.26], 1.0 + 0.6 * g + 0.25 * own(4, 3));
                if dot(24, 47, 0.90) { scale(c, 1.25) } else { c }
            }
            (Theater::Temperate, Green) => scale(
                mix([0.21, 0.29, 0.12], [0.33, 0.37, 0.17], 0.3 + 1.5 * g),
                1.0 + 0.7 * g + 0.3 * own(5, 4),
            ),
            (Theater::Urban, Green) => {
                // A mown lawn.
                let stripe = if (u * 4.0).rem_euclid(1.0) < 0.5 {
                    1.06
                } else {
                    0.94
                };
                scale([0.25, 0.33, 0.15], stripe + 0.35 * g)
            }
            (Theater::Snow, Clear) => {
                let drift = 0.05 * ((u + v) * TAU + 1.5 * (wrap(u, v, 2, 77) - 0.5)).sin();
                let c = mix(
                    [0.765, 0.785, 0.815],
                    [0.935, 0.94, 0.945],
                    0.55 + 1.1 * g + 0.7 * own(3, 0) + drift,
                );
                if dot(30, 44, 0.93) { scale(c, 0.90) } else { c }
            }
            (Theater::Snow, Rough) => mix(
                [0.58, 0.61, 0.66],
                [0.86, 0.89, 0.94],
                0.62 + 1.3 * g + 0.5 * own(5, 1),
            ),
            (Theater::Snow, Sand) => mix(
                [0.55, 0.50, 0.45],
                [0.84, 0.86, 0.89],
                0.56 + 1.5 * g + 0.4 * own(4, 1),
            ),
            (Theater::Snow, Green) => mix([0.44, 0.50, 0.44], [0.86, 0.89, 0.92], 0.50 + 1.3 * g),
            (Theater::Desert, Clear) => {
                let c = scale(
                    mix(
                        [0.55, 0.47, 0.34],
                        [0.66, 0.575, 0.43],
                        0.5 + 0.8 * g + 0.8 * own(3, 0),
                    ),
                    0.96 + 0.25 * g,
                );
                if dot(32, 45, 0.87) {
                    scale(c, 0.76)
                } else if dot(30, 46, 0.88) {
                    scale(c, 1.16)
                } else {
                    c
                }
            }
            (Theater::Desert, Rough) => {
                let ripple = ((u * 1.0 + v * 3.0) * TAU + 2.0 * (wrap(u, v, 3, 71) - 0.5)).sin();
                scale(
                    [0.57, 0.46, 0.31],
                    0.98 + 0.10 * ripple * (0.35 + 1.3 * wrap(u, v, 2, 73) * inside(u, v))
                        + 0.5 * g,
                )
            }
            (Theater::Desert, Sand) => scale([0.47, 0.36, 0.25], 1.0 + 0.7 * g + 0.3 * own(4, 1)),
            (Theater::Desert, Green) => mix([0.35, 0.35, 0.18], [0.62, 0.53, 0.35], 0.46 + 2.0 * g),
            (Theater::NewUrban, Clear) => {
                let slab = slabs(u, v, 2, 0.02);
                let c = scale(
                    [0.50, 0.49, 0.46],
                    slab * (1.0 + 0.34 * g + 0.30 * own(3, 0))
                        * (0.60 + 0.40 * worn_slab(u, v, 2.0, k)),
                );
                street(c, u, v, k)
            }
            (Theater::NewUrban, Rough) => {
                scale([0.42, 0.39, 0.35], 0.97 + 0.65 * g + 0.2 * own(6, 1))
            }
            (Theater::NewUrban, Sand) => {
                // A car park: tarmac paler than the street, painted bays.
                let c = scale([0.37, 0.365, 0.36], 1.0 + 0.30 * g + 0.22 * own(3, 8));
                let (x, y) = (u - 0.5, v - 0.5);
                let drop = (x * x + 1.4 * y * y).sqrt() + 0.10 * (wrap(u, v, 6, 57 + k) - 0.5);
                let c = match k {
                    // Oil has dripped in some bays, others are patched.
                    1 | 5 if (x + 0.22).hypot(y) < 0.10 + 0.05 * wrap(u, v, 7, 59) => {
                        scale(c, 0.62)
                    }
                    3 if x.max(y) < 0.24 && x.min(y) > -0.24 => scale(c, 0.80),
                    6 if (0.10..0.13).contains(&drop) => scale(c, 0.76),
                    _ => c,
                };
                let line = (u * 2.0 + 0.04).rem_euclid(1.0) < 0.085 && (0.10..0.92).contains(&v)
                    || (0.10..0.135).contains(&v);
                if line && wrap(u, v, 12, 58 + k) > 0.30 {
                    mix(c, [0.86, 0.85, 0.80], 0.72)
                } else {
                    c
                }
            }
            (Theater::NewUrban, Green) => {
                // A park lawn: worn and clovered in places.
                let c = mix(
                    [0.23, 0.31, 0.14],
                    [0.38, 0.40, 0.20],
                    0.30 + 1.2 * g + 0.7 * own(3, 6),
                );
                let c = scale(c, 1.0 + 0.6 * g + 0.3 * own(6, 7));
                if dot(28, 53, 0.90) { scale(c, 1.20) } else { c }
            }
            (Theater::Lunar, Clear) => {
                let c = scale([0.41, 0.41, 0.42], 1.0 + 0.55 * g + 0.25 * own(4, 0));
                pits(c, u, v, k, 0)
            }
            (Theater::Lunar, Rough) => scale([0.27, 0.27, 0.28], 1.0 + 1.1 * g + 0.4 * own(5, 1)),
            (Theater::Lunar, Sand) => scale([0.53, 0.53, 0.53], 1.0 + 0.35 * g + 0.15 * own(3, 1)),
            (Theater::Lunar, Green) => mix([0.29, 0.31, 0.34], [0.41, 0.41, 0.42], 0.42 + 2.0 * g),
            (Theater::Lunar, Pave) => {
                let hatch = ((u + v) * 12.0).rem_euclid(1.0) < 0.22;
                scale(
                    [0.42, 0.46, 0.54],
                    slabs(u, v, 2, 0.025) * if hatch { 0.90 } else { 1.0 } + 0.15 * g,
                )
            }
            (Theater::Temperate, Pave) => tarmac([0.40, 0.385, 0.355], g, u, v, k),
            (Theater::Snow, Pave) => mix(
                tarmac([0.44, 0.46, 0.50], g, u, v, k),
                [0.92, 0.95, 1.0],
                (3.0 * g - 0.16).clamp(0.0, 0.8),
            ),
            // Sand drifts over it.
            (Theater::Desert, Pave) => mix(
                tarmac([0.44, 0.41, 0.365], g, u, v, k),
                [0.64, 0.53, 0.35],
                (2.2 * g - 0.14).clamp(0.0, 0.75),
            ),
            (Theater::Urban | Theater::NewUrban, Pave) => {
                // Asphalt.
                let c = scale([0.30, 0.30, 0.32], 1.0 + 0.26 * g);
                if dot(26, 51, 0.93) { scale(c, 1.25) } else { c }
            }
        }
    }

    /// The ground of a slope: the steeper it is, the more bare earth and
    /// stone break through.
    fn hillside(self, c: [u8; 4], u: f32, v: f32, k: i32) -> Rgb {
        kept((self as u8, 0, c, k), u, v, || self.hillside_at(c, u, v, k))
    }

    fn hillside_at(self, c: [u8; 4], u: f32, v: f32, k: i32) -> Rgb {
        let (corners, variant) = (c, k);
        let (x, y) = lean(c, u, v);
        // Its far side is seen edge-on, where a change of ground would be a seam.
        let steep = (x * x + y * y).sqrt().min(1.5) * (1.0 - (1.6 * (x + y)).clamp(0.0, 1.0));
        let base = self.ground(Ground::Clear, u, v, k);
        let bare = match self {
            Theater::Temperate => [0.45, 0.41, 0.24],
            Theater::Urban => [0.47, 0.40, 0.30],
            Theater::Snow => [0.56, 0.60, 0.68],
            Theater::Desert => [0.48, 0.38, 0.27],
            Theater::NewUrban => [0.40, 0.37, 0.33],
            Theater::Lunar => [0.29, 0.29, 0.30],
        };
        let layers = |s: i32| {
            0.55 * wrap(u, v, 5, 141 + s)
                + 0.30 * wrap(u, v, 12, 142 + s)
                + 0.15 * wrap(u, v, 26, 143 + s)
        };
        let f = inside(u, v);
        let n = layers(0) * (1.0 - f) + layers(k * 97) * f;
        // Two variants in eight are scarred, the others nearly whole.
        let scar = if k % 4 == 1 { 0.05 } else { -0.13 };
        // The variants differ inside the cell, so that no stain repeats.
        let own =
            0.95 * (wrap(u, v, 3, 160 + k * 11) - 0.62) + 0.4 * (wrap(u, v, 8, 161 + k * 11) - 0.5);
        let k = inside(u, v);
        let n = n + (own + scar) * k - 0.30 * (1.0 - k);
        let c = mix(base, bare, (n - 1.02 + 0.52 * steep) * 5.0);
        // Ledges of rock step down it in broken lines along the height.
        let h = height(corners, u, v).0;
        let bend = 0.55 * (wrap(u, v, 3, 145 + 19 * variant) - 0.5)
            + 0.18 * (wrap(u, v, 13, 146 + 19 * variant) - 0.5);
        let step = (h + bend + 0.23 * variant as f32).rem_euclid(1.0);
        let runs = wrap(u, v, 3, 147 + 23 * variant) * inside(u, v).sqrt()
            + 0.25 * (wrap(u, v, 11, 148 + variant) - 0.5);
        if variant % 3 != 1 && steep > 0.36 && runs > 0.55 {
            let ledge = scale(mix(bare, base, 0.25), 0.90 + 0.3 * wrap(u, v, 18, 149));
            if step < 0.07 {
                return scale(ledge, 0.74);
            } else if step < 0.17 {
                return scale(ledge, 0.92);
            } else if step < 0.22 {
                return scale(ledge, 1.16);
            }
        }
        // Pebbles.
        if wrap(u, v, 22, 144) > 1.12 - 0.22 * steep {
            scale(bare, 1.28)
        } else {
            c
        }
    }

    /// Water of a depth from 0 at the shore to 2 far out.
    fn sea(self, u: f32, v: f32, k: i32, depth: f32) -> Rgb {
        // One ramp for all depths: colours between two ramps would speckle.
        let (ramp, base) = match self {
            Theater::Desert => (Ramp::Water, 0.50),
            Theater::Lunar => (Ramp::Teal, 0.42),
            Theater::Urban | Theater::NewUrban => (Ramp::Water, 0.42),
            Theater::Snow | Theater::Temperate => (Ramp::Water, 0.46),
        };
        // Sand shines through the shallows; far out it falls away dark.
        let shore = 0.17 * (1.0 - depth).max(0.0).powf(1.4);
        palette::shade(
            ramp,
            base + shore - 0.085 * depth
                + 0.80
                    * kept((self as u8, 255, [0; 4], k), u, v, || {
                        [self.swell(u, v, k); 3]
                    })[0],
        )
    }

    /// How bright open water is at a point of a cell, around 0.
    fn swell(self, u: f32, v: f32, k: i32) -> f32 {
        // The swell bends its own way inside each variant.
        let bend = |s: i32| 7.0 * (wrap(u, v, 2, k * 23 + s) - 0.5) * inside(u, v);
        let wave = ((u * 2.0 + v * 1.0) * TAU + 2.6 * (wrap(u, v, 3, 61) - 0.5) + bend(81)).sin()
            * 0.5
            + ((u - v * 2.0) * TAU + 2.0 * (wrap(u, v, 4, 62) - 0.5) + bend(82)).sin() * 0.3;
        let own = (wrap(u, v, 4, k * 31 + 63) - 0.5) * inside(u, v);
        // Broad swells and calm patches, and a glint here and there.
        let calm = (wrap(u, v, 2, k * 17 + 67) - 0.5) * inside(u, v);
        let t = (0.105 + 0.12 * calm) * wave
            + 0.42 * own
            + 0.40 * calm
            + 0.24 * (wrap(u, v, 18, 64) - 0.5);
        let t = 0.20 * (t / 0.20).tanh();
        // Crests break in loose groups, each a streak of its own length.
        let crest = (0..[1, 3, 0, 1, 2, 0, 1][k as usize % 7])
            .map(|i| {
                let q = |s: i32| noise(k * 5 + i, s, 69);
                let (x0, y0) = (0.44 * (q(1) - 0.5), 0.52 * (q(2) - 0.5));
                let (x, y) = (0.7 * (u - v) - x0, 0.7 * (u + v - 1.0) - y0);
                let long = 0.07 + 0.17 * q(3);
                let bow = y - 0.04 * (x * (7.0 + 5.0 * q(4))).sin();
                1.0 - (bow / (0.022 + 0.022 * q(5))).powi(2) - (x / long).powi(2)
            })
            .fold(f32::MIN, f32::max);
        if crest + 0.9 * (wrap(u, v, 24, 68) - 0.5) > 0.15 {
            t + 0.27
        } else {
            t
        }
    }
}

/// The level at a point of a cell from those at its corners: north, east,
/// south and west on the screen.
fn blend(l: [f32; 4], u: f32, v: f32) -> f32 {
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (u, v) = (s(u), s(v));
    (l[0] * (1.0 - u) + l[1] * u) * (1.0 - v) + (l[3] * (1.0 - u) + l[2] * u) * v
}

/// What a city's pavement gathers, by variant: cracks, a manhole, a drain,
/// relaid and sunken slabs, moss in the joints, an oil stain.
fn street(c: Rgb, u: f32, v: f32, k: i32) -> Rgb {
    let (x, y) = (u - 0.5, v - 0.5);
    let quarter = (u > 0.5, v > 0.5);
    let joint = (u * 2.0).fract().min((v * 2.0).fract()) < 0.05;
    match k {
        1 if quarter == (true, false) && !joint => scale([0.60, 0.57, 0.52], c[0] / 0.47),
        2 => {
            // A crack wanders from edge to edge of the cell's middle.
            let line = 0.22 * (smooth(u * 7.0 + 3.0, 1.0, 811) - 0.5)
                + 0.10 * (smooth(u * 19.0 + 3.0, 1.0, 812) - 0.5);
            let d = (y - 0.5 * x - line).abs();
            if d < 0.014 && x.abs() < 0.36 {
                scale(c, 0.74)
            } else if d < 0.030 && x.abs() < 0.34 {
                scale(c, 1.04)
            } else {
                c
            }
        }
        3 => {
            let d = ((u - 0.25).powi(2) + (v - 0.72).powi(2)).sqrt();
            if d < 0.070 {
                let bars = (u * 30.0).fract() < 0.4 || (v * 30.0).fract() < 0.4;
                scale([0.38, 0.37, 0.36], if bars { 1.12 } else { 0.84 })
            } else if d < 0.088 {
                scale(c, 0.62)
            } else {
                c
            }
        }
        4 if quarter == (false, true) => scale(c, 0.86),
        5 => {
            let stain =
                1.0 - (x * x + 1.6 * y * y).sqrt() / (0.20 + 0.20 * smooth(u * 5.0, v * 5.0, 813));
            scale(c, 1.0 - 0.13 * (stain * 2.0).clamp(0.0, 1.0))
        }
        6 => {
            // Moss creeps out of the crossing of the joints.
            let d = x.abs().min(y.abs());
            let n = smooth(u * 13.0, v * 13.0, 814);
            if d < 0.045 * n + 0.012 && x.abs().max(y.abs()) < 0.40 {
                mix(c, [0.27, 0.34, 0.20], 0.38)
            } else {
                c
            }
        }
        _ => c,
    }
}

/// Old tarmac: a few long cracks, filled with tar here and there, and mended
/// squares.
fn tarmac(base: Rgb, g: f32, u: f32, v: f32, k: i32) -> Rgb {
    let deep = inside(u, v);
    let field = wrap(u, v, 3, 131) * (1.0 - deep) + wrap(u, v, 3, 132 + 9 * k) * deep;
    let crack = (field - 0.5 + 0.05 * (wrap(u, v, 17, 133) - 0.5)).abs();
    let c = scale(base, 1.0 + 0.42 * g + 0.10 * (wrap(u, v, 28, 134) - 0.5));
    let (x, y) = (u - 0.5, v - 0.5);
    if k % 4 == 2 && x.abs().max((y - 0.04).abs()) < 0.17 {
        return scale(
            c,
            if x.abs().max((y - 0.04).abs()) > 0.15 {
                0.62
            } else {
                0.80
            },
        );
    }
    if crack < 0.010 {
        scale(c, 0.58)
    } else if crack < 0.022 {
        scale(c, 1.10)
    } else {
        c
    }
}

/// How age has treated the slab of a country road: some are bleached or
/// stained, some cracked across, and corners have broken away.
fn worn_slab(u: f32, v: f32, n: f32, k: i32) -> f32 {
    let (a, b) = (u * n, v * n);
    let (i, j) = (a.floor() as i32, b.floor() as i32);
    let (x, y) = (a - a.floor() - 0.5, b - b.floor() - 0.5);
    let q = |s: i32| noise(i + 7 * k, j + 11 * k, 820 + s);
    let tone = 0.86 + 0.26 * q(0);
    let side = if q(1) > 0.5 { 1.0 } else { -1.0 };
    let crack = y - side * 0.8 * x - 0.30 * (smooth(u * 21.0 + 9.0, v * 21.0 + 9.0, 821) - 0.5);
    if q(2) > 0.62 && crack.abs() < 0.045 {
        return 0.62;
    }
    let corner = side * x + y;
    if q(3) > 0.70 && corner > 0.62 + 0.3 * (smooth(u * 30.0, v * 30.0, 822) - 0.5) {
        return 0.66;
    }
    tone
}

/// Paving: darker joints between `n` slabs a side.
fn slabs(u: f32, v: f32, n: i32, w: f32) -> f32 {
    let (a, b) = (u * n as f32, v * n as f32);
    let joint = |x: f32| x.rem_euclid(1.0) < w * n as f32;
    if joint(a) || joint(b) {
        // Some joints are packed with dust and hardly show.
        0.84 + 0.13 * noise(a as i32 * 3 + 1, b as i32 * 3 + 2, 6)
    } else {
        0.95 + 0.10 * noise(a as i32, b as i32, 5)
    }
}

/// Small craters of a lunar variant.
fn pits(c: Rgb, u: f32, v: f32, k: i32, s: i32) -> Rgb {
    let mut c = c;
    for i in 0..k.min(3) {
        let r = 0.07 + 0.10 * noise(i, k, s + 5);
        let (x, y) = (
            0.25 + 0.5 * noise(i, k, s + 6),
            0.25 + 0.5 * noise(i, k, s + 7),
        );
        let (dx, dy) = (u - x, v - y);
        let d = (dx * dx + dy * dy).sqrt() / r;
        if d < 1.0 {
            c = scale(c, 0.72 + 0.35 * d + 0.18 * (dy - dx) / r);
        } else if d < 1.3 {
            c = scale(c, 1.18);
        }
    }
    c
}

/// Corner heights (top, right, bottom, left) of slope shape `s`.
// spec: S-0106 (the corner table of the slope shapes); the saddles 17 to 20
// have no established corners and are drawn level
pub const CORNERS: [[u8; 4]; 21] = [
    [0, 0, 0, 0],
    [0, 1, 1, 0],
    [0, 0, 1, 1],
    [1, 0, 0, 1],
    [1, 1, 0, 0],
    [0, 0, 1, 0],
    [0, 0, 0, 1],
    [1, 0, 0, 0],
    [0, 1, 0, 0],
    [0, 1, 1, 1],
    [1, 0, 1, 1],
    [1, 1, 0, 1],
    [1, 1, 1, 0],
    [0, 1, 2, 1],
    [1, 0, 1, 2],
    [2, 1, 0, 1],
    [1, 2, 1, 0],
    [0, 0, 0, 0],
    [0, 0, 0, 0],
    [0, 0, 0, 0],
    [0, 0, 0, 0],
];

/// Height in levels and its slope along x and y at a point of a shape.
fn height(c: [u8; 4], u: f32, v: f32) -> (f32, f32, f32) {
    let [t, r, b, l] = c.map(f32::from);
    // The fold runs along the diagonal whose ends are level.
    if (t - b).abs() <= (r - l).abs() && t == b {
        if u > v {
            (t + (r - t) * u + (b - r) * v, r - t, b - r)
        } else {
            (t + (l - t) * v + (b - l) * u, b - l, l - t)
        }
    } else if u + v < 1.0 {
        (t + (r - t) * u + (l - t) * v, r - t, l - t)
    } else {
        (b + (l - b) * (1.0 - u) + (r - b) * (1.0 - v), b - l, b - r)
    }
}

/// How steep the ground looks along x and y at a point of a shape. On an
/// edge it follows from that edge alone, so neighbours always agree and
/// hills look round.
fn lean(c: [u8; 4], u: f32, v: f32) -> (f32, f32) {
    let [t, r, b, l] = c.map(f32::from);
    // Only half of it: more would rib a long slope at every cell.
    let round = |a: f32| 0.44 + 0.42 * (a * std::f32::consts::PI).sin();
    let x = (r - t) * (1.0 - v) + (b - l) * v;
    let y = (l - t) * (1.0 - u) + (b - r) * u;
    (x * round(u), y * round(v))
}

/// How the ground is lit where it rises by `x` and `y` levels a cell, in the
/// steps of [`Bank`]; 0 is level ground.
pub fn lit(x: f32, y: f32) -> i8 {
    let level = crate::solid::LEVEL;
    let s = sun();
    let lean = V(-x * level, -y * level, 1.0).unit().dot(s) - s.2;
    // Ground that falls away from the viewer shows only its crest; a deep
    // shade there would read as a seam.
    let away = (1.6 * (x + y)).clamp(0.0, 1.0);
    let lean = if lean < 0.0 {
        lean * (1.0 - away)
    } else {
        lean
    };
    (lean / STEP).round() as i8
}

/// A step of [`lit`].
const STEP: f32 = 0.07;

/// A cell of a hill: its corner heights and how each corner is lit, which
/// follows from the ground on all sides of it. Cells that meet agree at
/// their corners, so that a hill is round and shows no cell.
pub type Bank = ([u8; 4], [i8; 4]);

/// A bank's 1× file and optional scaled HD file (`scale > 1`), evaluated in one pass.
fn bank_pair(th: Theater, (c, light): Bank, k: i32, hd_scale: i32) -> (Vec<u8>, Option<Vec<u8>>) {
    let shape = CORNERS.iter().position(|s| *s == c).unwrap_or(0);
    let light = light.map(|l| if l > 0 { 1.45 } else { 1.10 } * STEP * f32::from(l));
    let glow = |u: f32, v: f32| {
        1.0 + (light[0] * (1.0 - u) + light[1] * u) * (1.0 - v)
            + (light[3] * (1.0 - u) + light[2] * u) * v
    };
    tile_lit_pair(
        shape,
        land::CLEAR,
        Some(&glow),
        &|u, v| {
            if shape == 0 {
                th.ground(Ground::Clear, u, v, k)
            } else {
                th.hillside(c, u, v, k)
            }
        },
        hd_scale,
    )
}

/// One tile's 1× file and optional `hd_scale`× file, evaluated in one `POINTS × POINTS` pass.
fn tile_pair(
    shape: usize,
    land: u8,
    paint: &dyn Fn(f32, f32) -> Rgb,
    hd_scale: i32,
) -> (Vec<u8>, Option<Vec<u8>>) {
    tile_lit_pair(shape, land, None, paint, hd_scale)
}

/// The same with its light given, emitting 1× and (when `hd_scale > 1`)
/// `hd_scale`× TMP bytes from a single `POINTS × POINTS` evaluation so 1×
/// output stays byte-identical and HD extra-image bounds match `scale ×` 1×.
fn tile_lit_pair(
    shape: usize,
    land: u8,
    glow: Option<&dyn Fn(f32, f32) -> f32>,
    paint: &dyn Fn(f32, f32) -> Rgb,
    hd_scale: i32,
) -> (Vec<u8>, Option<Vec<u8>>) {
    const RISE: i32 = 30;
    let (w, h) = (60, 30 + RISE);
    let s = hd_scale.clamp(1, 4);
    let make_hd = s > 1;
    let (hw, hh, hrise) = (w * s, h * s, RISE * s);
    let c = CORNERS[shape];
    let sun_dir = sun();
    let flat = sun_dir.2;
    let n = POINTS;
    // Front points come last and win; the sum of a pixel's front points
    // smooths it.
    let mut sum = vec![[0.0f32; 4]; (w * h) as usize];
    let mut depth = vec![-1.0f32; (w * h) as usize];
    let mut hsum = if make_hd {
        vec![[0.0f32; 4]; (hw * hh) as usize]
    } else {
        Vec::new()
    };
    let mut hdepth = if make_hd {
        vec![-1.0f32; (hw * hh) as usize]
    } else {
        Vec::new()
    };
    let mut average = [0.0f32; 3];
    for j in 0..n {
        for i in 0..n {
            let (u, v) = ((i as f32 + 0.5) / n as f32, (j as f32 + 0.5) / n as f32);
            let (z, _, _) = height(c, u, v);
            let level = crate::solid::LEVEL;
            let (zx, zy) = lean(c, u, v);
            let normal = V(-zx * level, -zy * level, 1.0).unit();
            // Slopes that fall away from the viewer show only their crest;
            // a deep shade there would read as a seam.
            let away = (1.6 * (zx + zy)).clamp(0.0, 1.0);
            let lean = normal.dot(sun_dir) - flat;
            let light = 1.0
                + 1.12
                    * if lean < 0.0 {
                        lean * (1.0 - away)
                    } else {
                        lean
                    };
            let light = glow.map_or(light, |g| g(u, v));
            let rgb = scale(paint(u, v), light);
            average = [0, 1, 2].map(|k| average[k] + rgb[k]);
            let xf = 30.0 + (u - v) * 30.0;
            let yf = (u + v) * 15.0 - 15.0 * z;
            let x = xf.floor() as i32;
            let y = yf.floor() as i32 + RISE;
            let d = u + v;
            if (0..w).contains(&x) && (0..h).contains(&y) {
                let at = (y * w + x) as usize;
                if d > depth[at] + 0.10 {
                    sum[at] = [0.0; 4];
                    depth[at] = d;
                }
                if d >= depth[at] - 0.10 {
                    for k in 0..3 {
                        sum[at][k] += rgb[k];
                    }
                    sum[at][3] += 1.0;
                }
            }
            if make_hd {
                let hx = (xf * s as f32).floor() as i32;
                let hy = (yf * s as f32).floor() as i32 + hrise;
                if (0..hw).contains(&hx) && (0..hh).contains(&hy) {
                    let at = (hy * hw + hx) as usize;
                    if d > hdepth[at] + 0.10 {
                        hsum[at] = [0.0; 4];
                        hdepth[at] = d;
                    }
                    if d >= hdepth[at] - 0.10 {
                        for k in 0..3 {
                            hsum[at][k] += rgb[k];
                        }
                        hsum[at][3] += 1.0;
                    }
                }
            }
        }
    }
    let px = |x: i32, y: i32| {
        let s = sum[(y * w + x) as usize];
        (s[3] > 0.0).then(|| {
            // A little dither hides the palette's steps.
            let d = 1.0 + 0.035 * (noise(x, y, 97) - 0.5);
            palette::nearest([0, 1, 2].map(|k| s[k] / s[3] * d))
        })
    };
    let mut diamond = Vec::with_capacity(900);
    for r in 0..29 {
        let first = if r <= 14 { 28 - 2 * r } else { 2 * (r - 14) };
        for x in first..60 - first {
            // Below a raised edge the ground in front covers the gap.
            let c = px(x, r + RISE)
                .or_else(|| (0..=RISE).find_map(|d| px(x, r + RISE - d)))
                .unwrap_or_else(|| palette::nearest(paint(0.5, 0.5)));
            diamond.push(c);
        }
    }
    // What rises above the diamond goes into the extra image.
    let in_diamond = |x: i32, y: i32| {
        let r = y - RISE;
        if !(0..29).contains(&r) {
            return false;
        }
        let first = if r <= 14 { 28 - 2 * r } else { 2 * (r - 14) };
        (first..60 - first).contains(&x)
    };
    let over: Vec<(i32, i32, u8)> = (0..RISE + 15)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .filter(|&(x, y)| !in_diamond(x, y))
        .filter_map(|(x, y)| Some((x, y, px(x, y)?)))
        .collect();
    let average = average.map(|v| (v / (n * n) as f32 * 255.0).clamp(0.0, 255.0) as u8);
    let mut header = TmpTile {
        offset: 0,
        x: 0,
        y: 0,
        extra_offset: 0,
        depth_offset: 0,
        extra_depth_offset: 0,
        extra_x: 0,
        extra_y: 0,
        extra_width: 0,
        extra_height: 0,
        flags: 0,
        height: 0,
        terrain_type: land,
        ramp_type: shape as u8,
        radar_left: average,
        radar_right: average,
    };
    let top = over.iter().map(|o| o.1).min();
    let low_1x = over.iter().map(|o| o.1).max().unwrap_or(0) + 1;
    let extra = top.filter(|_| c != [0; 4]).map(|top| {
        let low = low_1x;
        header.extra_y = top - RISE;
        header.extra_width = w;
        header.extra_height = low - top;
        let mut e = vec![0u8; (w * (low - top)) as usize];
        for (x, y, c) in over {
            e[((y - top) * w + x) as usize] = c;
        }
        (e, None)
    });
    let base_bytes = TmpWriter {
        cells_x: 1,
        cells_y: 1,
        tile_width: 60,
        tile_height: 30,
        tiles: vec![Some(WriteTile {
            header,
            diamond,
            depth: None,
            extra,
        })],
    }
    .write();

    let hd_bytes = make_hd.then(|| {
        let hpx = |x: i32, y: i32| {
            let cell = hsum[(y * hw + x) as usize];
            (cell[3] > 0.0).then(|| {
                let d = 1.0 + 0.025 * (noise(x, y, 97) - 0.5);
                palette::nearest([0, 1, 2].map(|k| cell[k] / cell[3] * d))
            })
        };
        let th = 30 * s;
        let half = th / 2;
        let mut hdiamond = Vec::with_capacity((hw * th / 2) as usize);
        for r in 0..th - 1 {
            let row_w = if r < half {
                4 * (r + 1)
            } else {
                4 * (th - 1 - r)
            };
            let first = (hw - row_w) / 2;
            for x in first..first + row_w {
                let col = hpx(x, r + hrise)
                    .or_else(|| (1..=hrise).find_map(|d| hpx(x, r + hrise - d)))
                    .or_else(|| px(x / s, (r + hrise) / s))
                    .unwrap_or_else(|| palette::nearest(paint(0.5, 0.5)));
                hdiamond.push(col);
            }
        }
        let in_hd_diamond = |x: i32, y: i32| {
            let r = y - hrise;
            if !(0..th - 1).contains(&r) {
                return false;
            }
            let row_w = if r < half {
                4 * (r + 1)
            } else {
                4 * (th - 1 - r)
            };
            let first = (hw - row_w) / 2;
            (first..first + row_w).contains(&x)
        };
        let mut hheader = header;
        let hextra = top.filter(|_| c != [0; 4]).map(|top1| {
            let htop = top1 * s;
            let hlow = low_1x * s;
            let eh = hlow - htop;
            hheader.extra_y = htop - hrise;
            hheader.extra_width = hw;
            hheader.extra_height = eh;
            let mut e = vec![0u8; (hw * eh) as usize];
            for y in htop..hlow {
                for x in 0..hw {
                    if !in_hd_diamond(x, y)
                        && let Some(col) = hpx(x, y)
                    {
                        e[((y - htop) * hw + x) as usize] = col;
                    }
                }
            }
            (e, None)
        });
        TmpWriter {
            cells_x: 1,
            cells_y: 1,
            tile_width: hw as u32,
            tile_height: th as u32,
            tiles: vec![Some(WriteTile {
                header: hheader,
                diamond: hdiamond,
                depth: None,
                extra: hextra,
            })],
        }
        .write()
    });
    (base_bytes, hd_bytes)
}

/// The land codes used.
// spec: S-0211 claim 6 (tile land codes)
mod land {
    pub const CLEAR: u8 = 0;
    pub const ROCK: u8 = 7;
    pub const WATER: u8 = 9;
    pub const BEACH: u8 = 10;
    pub const ROAD: u8 = 11;
    pub const ROUGH: u8 = 14;
}

/// The tilesets in their order: name, file stem, tiles, role key, and
/// whether ore may grow and the ground may take ramps.
pub const SETS: [(&str, &str, usize, &str, bool); 23] = [
    ("Ground", "clr", 1, "ClearTile", true),
    ("Slopes", "ramp", 20, "RampBase", false),
    ("Slope edges", "rmps", 12, "RampSmooth", false),
    ("Rough ground", "rgh", 1, "RoughTile", true),
    ("Rough edges", "rghl", 16, "ClearToRoughLat", true),
    ("Bare ground", "snd", 1, "SandTile", true),
    ("Bare edges", "sndl", 16, "ClearToSandLat", true),
    ("Growth", "grn", 1, "GreenTile", true),
    ("Growth edges", "grnl", 16, "ClearToGreenLat", true),
    ("Paving", "pav", 1, "PaveTile", false),
    ("Paving edges", "pavl", 16, "ClearToPaveLat", false),
    ("Water", "wat", 14, "WaterSet", false),
    ("Shores", "shr", 42, "ShorePieces", false),
    ("Outcrops", "out", 4, "", false),
    ("Road marks", "mrk", 2, "", false),
    ("Ground tones", "ton", 81, "", true),
    ("Water depths", "dep", 81, "", false),
    ("Rough patches", "rgm", 16, "", true),
    ("Bare patches", "sdm", 16, "", true),
    ("Growth patches", "gnm", 16, "", true),
    ("Road ends", "pae", 3, "", false),
    ("Plain ground", "clx", PLAIN as usize, "", true),
    ("Open water", "dpx", 3 * PLAIN as usize, "", false),
];

/// Different pictures of even ground and of open water at each depth. The
/// game repeats the variants of one tile in a small square of cells; that
/// many tiles hide it.
const PLAIN: i32 = 32;

/// Which of them a cell shows: never the one beside it.
pub fn plain(x: i32, y: i32) -> i32 {
    8 * ((noise(x, y, 301) * 4.0) as i32).min(3) + (x + 3 * y).rem_euclid(8)
}

/// The tile of open water at a depth.
pub fn open_water(depth: i32, x: i32, y: i32) -> i32 {
    first("dpx") + depth * PLAIN + plain(x, y)
}

/// The number of a set's first tile.
pub fn first(stem: &str) -> i32 {
    let mut n = 0;
    for s in SETS {
        if s.1 == stem {
            return n;
        }
        n += s.2 as i32;
    }
    panic!("no tileset {stem}")
}

/// The theater's data file; `banks` counts its hill cells: slopes, then
/// their level feet.
pub fn theater_ini(banks: (usize, usize)) -> String {
    let mut s = String::from("; Tilesets of the Glasnost free pack.\n[General]\n");
    for (i, set) in SETS.iter().enumerate() {
        if !set.3.is_empty() {
            s += &format!("{}={i}\n", set.3);
        }
    }
    let hills = [
        ("Hills", "hil", banks.0, "", false),
        ("Hill feet", "fot", banks.1, "", true),
    ];
    for (i, (name, stem, n, _, ore)) in SETS.iter().chain(&hills).enumerate() {
        s += &format!(
            "\n[TileSet{i:04}]\nSetName={name}\nFileName={stem}\nTilesInSet={n}\nMorphable={}\nAllowTiberium={}\nAllowBurrowing=yes\n",
            if i == 0 { "yes" } else { "no" },
            if *ore { "yes" } else { "no" },
        );
    }
    s
}

/// The number of the first hill cell, after all the sets.
pub fn first_bank() -> i32 {
    SETS.iter().map(|s| s.2 as i32).sum()
}

/// Named encoded terrain files produced for a theater.
pub type TileFiles = Vec<(String, Vec<u8>)>;

/// The tile files of a theater: name and bytes; `banks` are the hill cells
/// its maps need, slopes first.
pub fn tiles(th: Theater, banks: &[Bank]) -> TileFiles {
    tiles_pair(th, banks, 1).0
}

/// Generates 1× tile files and (when `hd_scale > 1`) matching `hd_scale`×
/// tile files for `glasnost-hd.mix` in one pass.
pub fn tiles_pair(th: Theater, banks: &[Bank], hd_scale: i32) -> (TileFiles, TileFiles) {
    COATS.take();
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut hd_out: Vec<(String, Vec<u8>)> = Vec::new();
    let e = th.suffix();
    let mut put = |stem: &str, n: usize, variant: usize, data: (Vec<u8>, Option<Vec<u8>>)| {
        let letter = if variant == 0 {
            String::new()
        } else {
            char::from(b'a' + variant as u8 - 1).to_string()
        };
        let name = format!("{stem}{n:02}{letter}.{e}");
        if let Some(hd) = data.1 {
            hd_out.push((name.clone(), hd));
        }
        out.push((name, data.0));
    };
    let tile = |shape: usize, land: u8, paint: &dyn Fn(f32, f32) -> Rgb| {
        tile_pair(shape, land, paint, hd_scale)
    };
    let bank = |th: Theater, b: Bank, k: i32| bank_pair(th, b, k, hd_scale);
    use Ground::{Clear, Green, Pave, Rough, Sand};
    for k in 0..8 {
        put(
            "clr",
            1,
            k,
            tile(0, land::CLEAR, &|u, v| th.ground(Clear, u, v, k as i32)),
        );
    }
    for (s, &corners) in CORNERS.iter().enumerate().skip(1) {
        for k in 0..8 {
            put(
                "ramp",
                s,
                k,
                tile(s, land::CLEAR, &|u, v| th.hillside(corners, u, v, k as i32)),
            );
        }
    }
    let slopes = banks.iter().filter(|b| b.0 != [0; 4]).count();
    for (i, &b) in banks.iter().enumerate() {
        let (stem, n) = if i < slopes {
            ("hil", i + 1)
        } else {
            ("fot", i - slopes + 1)
        };
        // Five, so that the game spreads them over its larger square.
        for k in 0..5 {
            put(stem, n, k, bank(th, b, (i % 5 + 5 * k) as i32));
        }
    }
    for i in 0..12 {
        put(
            "rmps",
            i + 1,
            0,
            tile(i / 3 + 1, land::CLEAR, &|u, v| {
                th.hillside(CORNERS[i / 3 + 1], u, v, 0)
            }),
        );
    }
    for (kind, stem, code) in [
        (Rough, "rgh", land::ROUGH),
        (Sand, "snd", land::CLEAR),
        (Green, "grn", land::CLEAR),
        (Pave, "pav", land::ROAD),
    ] {
        for k in 0..4 {
            put(
                stem,
                1,
                k,
                tile(0, code, &|u, v| th.ground(kind, u, v, k as i32)),
            );
        }
        let edges = format!("{stem}l");
        // Built surfaces end in a line, natural ones fray.
        let hard = kind == Pave || (th == Theater::NewUrban && kind != Rough);
        // Country roads crumble at the edge.
        let old =
            kind == Pave && !matches!(th, Theater::Urban | Theater::NewUrban | Theater::Lunar);
        for m in 0..16 {
            // The game itself picks the edge tile from the four neighbours
            // alone, so a cell inside a bend stays whole. The outline is
            // therefore held close to the cell border at both ends of a side
            // and wanders only between them.
            // spec: S-0010 claim 10 (edge tiles by the four edge neighbours)
            for k in 0..if hard && !old { 1 } else { 4 } {
                let paint = |u: f32, v: f32| {
                    let sides = [(1, v, u), (2, 1.0 - u, v), (4, 1.0 - v, u), (8, u, v)];
                    // The distance from the border, 0.5 at most; corners are
                    // round.
                    let bend = sides
                        .iter()
                        .filter(|s| m & s.0 != 0)
                        .map(|s| {
                            let wander = if hard {
                                0.0
                            } else {
                                let free = (s.2 * std::f32::consts::PI).sin();
                                free * (smooth(s.2 * 3.0 + 20.0, s.0 as f32 * 7.0, 90 + k) * 0.50
                                    - 0.06)
                            };
                            (0.5 - s.1 + wander).clamp(0.0, 1.0).powi(2)
                        })
                        .sum::<f32>()
                        .sqrt();
                    let near = 0.5 - bend;
                    // Bites out of the edge, none where two cells meet.
                    let whole = [u, 1.0 - u, v, 1.0 - v].map(|d| (d * 9.0).min(1.0));
                    let free = whole.iter().fold(1.0f32, |a, b| a.min(*b));
                    let gone = if old {
                        free * (smooth(u * 5.0 + 9.0, v * 5.0 + 9.0, 230 + k) - 0.35).max(0.0)
                            * 0.22
                    } else {
                        0.0
                    };
                    let a = th.ground(Clear, u, v, 0);
                    let b = th.ground(kind, u, v, if old { k } else { 0 });
                    // Two ruts follow the road, round its bends too.
                    let turn = |x: f32, y: f32| Some((x * x + y * y).sqrt());
                    let across = match m {
                        5 => Some(v),
                        10 => Some(u),
                        3 => turn(u, 1.0 - v),
                        6 => turn(u, v),
                        12 => turn(1.0 - u, v),
                        9 => turn(1.0 - u, 1.0 - v),
                        _ => None,
                    };
                    let rut = across.map_or(0.0, |a| {
                        let d = ((a - 0.5).abs() - 0.135).abs();
                        (1.0 - d / 0.055).clamp(0.0, 1.0) * (0.55 + 0.7 * wrap(u, v, 6, 135))
                    });
                    let b = scale(b, 1.0 - 0.26 * rut.min(1.0));
                    if old {
                        // Grass thins out into a shoulder of beaten gravel,
                        // a gutter runs beside the slabs, and their rim is
                        // chipped and pale with dust.
                        let rough = th.ground(Rough, u, v, k);
                        let n = wrap(u, v, 9, 88) - 0.5 + 0.7 * (wrap(u, v, 22, 89) - 0.5);
                        let slab = near - 0.20 - gone;
                        let grit = grain(u, v, 71 + k);
                        let bed = scale(mix(rough, scale(b, 0.92), 0.42), 0.80 + 0.34 * grit);
                        if slab < 0.0 {
                            let on = (near + 0.16 * n - 0.015) / 0.085;
                            mix(a, scale(bed, if slab > -0.022 { 0.62 } else { 1.0 }), on)
                        } else if slab < 0.022 {
                            scale(b, 1.16)
                        } else {
                            mix(b, bed, 0.5 * (1.0 - slab / 0.12) + 0.6 * n)
                        }
                    } else if hard {
                        // A broken white line along the far side of a lane.
                        let lane = match m {
                            1 => Some((1.0 - v, u)),
                            4 => Some((v, u)),
                            2 => Some((u, v)),
                            8 => Some((1.0 - u, v)),
                            _ => None,
                        };
                        let dash = th == Theater::NewUrban
                            && lane.is_some_and(|(d, l)| {
                                d < 0.028 && (0.18..0.70).contains(&l) && wrap(u, v, 14, 61) > 0.24
                            });
                        if near < 0.03 {
                            a
                        } else if dash {
                            mix(b, [0.88, 0.87, 0.80], 0.80)
                        } else if near < 0.05 || (0.115..0.14).contains(&near) {
                            // The gutters beside it.
                            scale(b, 0.66)
                        } else if near < 0.115 {
                            // A kerb.
                            scale([0.62, 0.60, 0.56], 0.95 + 0.2 * grain(u, v, 3))
                        } else {
                            b
                        }
                    } else {
                        // Frayed: the ground thins out over a hand's breadth,
                        // in tufts.
                        let n = 0.8 * (wrap(u, v, 8, 88) - 0.5) + 0.8 * (wrap(u, v, 20, 89) - 0.5);
                        mix(a, b, (near - 0.02) / 0.30 + n * 0.85)
                    }
                };
                put(&edges, m + 1, k as usize, tile(0, code, &paint));
            }
        }
    }
    for i in 0..14 {
        put(
            "wat",
            i + 1,
            0,
            tile(0, land::WATER, &|u, v| th.sea(u, v, i as i32, 0.0)),
        );
    }
    // Ground in three tones and water in three depths, given at the corners
    // of a cell and blended between them, so that neither shows its cells.
    for i in 0..81usize {
        let level = [i % 3, i / 3 % 3, i / 9 % 3, i / 27].map(|l| l as f32);
        for k in 0..if i % 40 == 0 { 8 } else { 5 } {
            put(
                "ton",
                i + 1,
                k,
                tile(0, land::CLEAR, &|u, v| {
                    let c = th.ground(Clear, u, v, k as i32 + 1);
                    scale(c, 1.0 + 0.115 * (blend(level, u, v) - 1.0))
                }),
            );
            put(
                "dep",
                i + 1,
                k,
                tile(0, land::WATER, &|u, v| {
                    th.sea(u, v, (i + 5 * k) as i32, blend(level, u, v))
                }),
            );
        }
    }
    for i in 0..PLAIN {
        let n = i as usize + 1;
        put(
            "clx",
            n,
            0,
            tile(0, land::CLEAR, &|u, v| th.ground(Clear, u, v, i + 9)),
        );
        for depth in 0..3 {
            put(
                "dpx",
                n + (depth * PLAIN) as usize,
                0,
                tile(0, land::WATER, &|u, v| th.sea(u, v, i + 50, depth as f32)),
            );
        }
    }
    // Patches of other ground by the corners that lie in them.
    for (kind, stem, code) in [
        (Rough, "rgm", land::ROUGH),
        (Sand, "sdm", land::CLEAR),
        (Green, "gnm", land::CLEAR),
    ] {
        let hard = th == Theater::NewUrban && kind != Rough;
        for m in 0..16usize {
            let level = [0, 1, 2, 3].map(|c| if m & (1 << c) != 0 { 1.0 } else { 0.0 });
            for k in 0..if m == 15 { 8 } else { 4 } {
                let paint = |u: f32, v: f32| {
                    let a = th.ground(Clear, u, v, 0);
                    let b = th.ground(kind, u, v, k);
                    if hard {
                        // A raised kerb of cut stones runs round the plot, its
                        // corners rounded, with a gutter before it.
                        let f = |u: f32, v: f32| blend(level, u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
                        let t = f(u, v) - 0.5;
                        let (dx, dy) = (
                            (f(u + 0.02, v) - f(u - 0.02, v)) / 0.04,
                            (f(u, v + 0.02) - f(u, v - 0.02)) / 0.04,
                        );
                        // The way from the outline, in cells.
                        let d = t / (dx * dx + dy * dy).sqrt().max(0.35);
                        let wear = 0.018 * (wrap(u, v, 9, 93 + k) - 0.5);
                        // Its inner face lies in shade where it looks away from
                        // the sun.
                        let sunny = dx - dy;
                        let crumb = k == 2 && wrap(u, v, 5, 96) > 0.72 && inside(u, v) > 0.3;
                        return match d + wear {
                            d if d < -0.115 => a,
                            d if d < -0.070 => scale(a, 0.66),
                            _ if crumb && d + wear < 0.05 => {
                                scale([0.40, 0.37, 0.31], 0.9 + 1.4 * grain(u, v, 5))
                            }
                            d if d < 0.035 => {
                                let along = if dx.abs() > dy.abs() { v } else { u };
                                let joint = (along * 4.0).rem_euclid(1.0) < 0.10;
                                let k = if joint { 0.72 } else { 1.0 };
                                scale([0.66, 0.64, 0.59], k * (0.95 + 0.4 * grain(u, v, 3)))
                            }
                            d if d < 0.075 => scale(b, if sunny > 0.0 { 0.62 } else { 0.80 }),
                            // Grass wears thin beside it, sand lies on bricks.
                            d if d < 0.20 && wrap(u, v, 7, 94 + k) > 0.40 + 1.6 * d => {
                                mix(b, [0.42, 0.37, 0.26], 0.55)
                            }
                            _ => b,
                        };
                    }
                    // Big lobes, then tufts; still at the corners themselves.
                    let bare = |u: f32, v: f32| {
                        let f = blend(level, u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
                        let own = (wrap(u, v, 3, 95 + 7 * k) - 0.5) * inside(u, v);
                        let n = 0.55 * (wrap(u, v, 3, 87) - 0.5)
                            + 1.15 * own
                            + 0.30 * (wrap(u, v, 9, 88) - 0.5)
                            + 0.12 * (wrap(u, v, 22, 89) - 0.5);
                        let free = (4.0 * f * (1.0 - f)).max(0.0).sqrt();
                        ((f - 0.5 + 0.9 * n * free) * 1.05 + 0.5).clamp(0.0, 1.0)
                    };
                    // The worn ground lies lower: its lip toward the sun
                    // throws a shadow and the far one catches the light.
                    let (t, toward) = (bare(u, v), bare(u - 0.025, v + 0.06));
                    let edge = (1.0 - (2.0 * t - 1.0).abs()).clamp(0.0, 1.0).sqrt();
                    let lip = 1.0 + edge * (1.7 * (toward - t)).clamp(-0.40, 0.26);
                    // Blade by blade the one gives way to the other.
                    let blades =
                        0.62 * (wrap(u, v, 26, 123) - 0.5) + 0.40 * (wrap(u, v, 14, 124) - 0.5);
                    let mid = (4.0 * t * (1.0 - t)).max(0.0).sqrt();
                    let t = (t + 1.3 * blades * mid).clamp(0.0, 1.0);
                    // On snow it is only ground scoured half bare.
                    let (full, lip) = if th == Theater::Snow {
                        (0.62, 1.0 + 0.45 * (lip - 1.0))
                    } else {
                        (0.80, lip)
                    };
                    let c = scale(mix(a, mix(a, b, full), t), lip);
                    // Tufts stand out in the open, pebbles lie along the edge.
                    if t > 0.45 && wrap(u, v, 13, 121 + 5 * k) > 1.10 - 0.22 * edge {
                        scale(mix(a, b, 0.15), 0.80)
                    } else if t > 0.55 && wrap(u, v, 21, 122 + 5 * k) > 0.93 {
                        scale(b, 1.26)
                    } else {
                        c
                    }
                };
                let code = if m.count_ones() > 1 {
                    code
                } else {
                    land::CLEAR
                };
                put(stem, m + 1, k as usize, tile(0, code, &paint));
            }
        }
    }
    for (i, other) in (0..42).flat_map(|i| (0..3).map(move |o| (i, o))) {
        let (m, k) = (i / 3 + 1, i % 3 + 3 * other);
        let wet = |c: usize| if m & (1 << c) != 0 { 1.0f32 } else { 0.0 };
        let depth = move |u: f32, v: f32| {
            // A corner alone is cut off by a nearly straight line, so that a
            // shore across the screen runs level and only the noise bends it.
            // Its ends are rounded off, or ponds would look cut out.
            let far = |a: f32, b: f32| (a.powf(1.12) + b.powf(1.12)).powf(1.0 / 1.12);
            let (x, y) = (1.0 - u, 1.0 - v);
            let far = [far(u, v), far(x, v), far(x, y), far(u, y)];
            let corner = |c: usize| (1.0 - far[c]).max(0.0);
            let sum = |want: f32| (0..4).filter(|&c| wet(c) == want).map(corner).sum::<f32>();
            let f = match m {
                3 => 1.0 - v,
                6 => u,
                12 => v,
                9 => 1.0 - u,
                7 | 11 | 13 | 14 => 1.0 - sum(0.0),
                _ => sum(1.0),
            };
            let own = (wrap(u, v, 3, 200 + 7 * k as i32) - 0.5) * inside(u, v)
                + 0.10 * (wrap(u, v, 6, 201 + 7 * k as i32) - 0.5) * inside(u, v);
            f + 0.05 + 0.045 * (wrap(u, v, 9, 90) - 0.5) + 0.48 * own
        };
        let paint = move |u: f32, v: f32| {
            let f = depth(u, v);
            // The land ends in a bank: where it looks away from the sun it is
            // dark and throws a shadow on the water, elsewhere it is lit.
            const D: f32 = 0.05;
            let (cu, cv) = (u.clamp(D, 1.0 - D), v.clamp(D, 1.0 - D));
            let sunny = (depth(cu - D, cv + D) - depth(cu + D, cv - D)) / 0.11;
            let sunny = sunny.clamp(-1.0, 1.0);
            // How fast the ground falls: on a level reach foam is a thin line
            // too, not a sheet.
            let fall = {
                let du = depth(cu + D, cv) - depth(cu - D, cv);
                let dv = depth(cu, cv + D) - depth(cu, cv - D);
                (du.hypot(dv) / (2.0 * D)).clamp(0.15, 1.0)
            };
            let beach = match th {
                Theater::Snow => [0.60, 0.68, 0.76],
                Theater::Lunar => [0.36, 0.36, 0.40],
                Theater::NewUrban => [0.58, 0.56, 0.52],
                Theater::Desert => [0.70, 0.60, 0.43],
                _ => [0.62, 0.54, 0.37],
            };
            let sand = scale(beach, 1.0 + 0.4 * grain(u, v, 33));
            // Wet snow keeps to one ramp, or the palette would tint it.
            let wet_sand = |k: f32| match th {
                Theater::Snow => {
                    palette::shade(Ramp::Steel, 0.42 + 0.44 * k + 0.2 * grain(u, v, 33))
                }
                _ => scale(sand, k),
            };
            let foam = [0.88, 0.95, 0.97];
            let water = th.sea(u, v, 0, 0.0);
            // Each variant has its own bank: a broad beach, a strand strewn
            // with stones, or an undercut edge of dark earth.
            let bank = k % 3;
            let free = inside(u, v);
            let stone = wrap(u, v, 11, 240 + k as i32) - 0.16 * (1.0 - free);
            if bank == 1 && (0.30..0.80).contains(&f) && stone > 0.80 {
                // Lit from the upper right, with a wet foot.
                let lit = wrap(u + 0.03, v - 0.03, 11, 240 + k as i32) - stone;
                return scale(rock_tone(th), (1.05 - 3.0 * lit).clamp(0.55, 1.5));
            }
            // Ice holds along a frozen shore, in plates with dark cracks.
            if th == Theater::Snow && f > 0.56 {
                let floe = wrap(u, v, 4, 260) + 0.5 * (wrap(u, v, 9, 261) - 0.5);
                let left = floe - 0.22 - 2.1 * (f - 0.56).max(0.0);
                if left > 0.0 {
                    let crack = (wrap(u, v, 6, 262) - 0.5).abs() < 0.035;
                    let tone = if crack {
                        0.56
                    } else if left < 0.05 {
                        0.96
                    } else {
                        0.80 + 0.22 * (wrap(u, v, 12, 263) - 0.5)
                    };
                    return palette::shade(Ramp::Steel, tone);
                }
            }
            if f > 0.62 {
                let shallow = mix(water, [0.50, 0.78, 0.76], 0.62);
                let c = mix(shallow, water, (f - 0.62) * 2.65);
                let shade = (-sunny).max(0.0) * (1.0 - (f - 0.62) / 0.14).clamp(0.0, 1.0);
                let c = scale(c, 1.0 - 0.45 * shade);
                // A second line of foam rides in behind the first.
                let line = f + 0.10 * (wrap(u, v, 6, 96) - 0.5);
                if (0.735..0.775).contains(&line) && wrap(u, v, 7, 99) > 0.42 {
                    mix(foam, c, 0.42)
                } else {
                    c
                }
            } else if f > 0.555 {
                // Lace of foam where a wave has just run up, then the clear
                // edge of the water over sand.
                let edge = (0.62 - f) / fall;
                let lace = wrap(u, v, 13, 97) + 0.6 * (wrap(u, v, 5, 95) - 0.5);
                let clear = match th {
                    // Slush, not mud.
                    Theater::Snow => palette::shade(Ramp::Steel, 0.72),
                    _ => mix(wet_sand(0.66), [0.36, 0.58, 0.58], 0.55),
                };
                if edge < 0.055 && lace > 0.34 || edge < 0.10 && lace > 0.66 {
                    mix(foam, water, 0.18 + 2.0 * edge)
                } else {
                    scale(clear, 1.0 + 0.3 * (lace - 0.5))
                }
            } else if f > 0.47 {
                // Wet and dark, then dry, then the ground itself: no rim.
                wet_sand((0.62 + (0.62 - f) * 1.5) * (1.0 + 0.40 * sunny))
            } else {
                let wide = match bank {
                    0 => 0.02,
                    1 => 0.10,
                    _ => 0.10 + 0.14 * free,
                };
                let dry = (f - wide) * 5.2 + 0.35 + 0.9 * (wrap(u, v, 7, 98) - 0.5);
                let cut = bank == 2 && (0.36..0.47).contains(&f);
                let c = mix(
                    th.ground(Clear, u, v, 0),
                    scale(sand, 0.94),
                    dry.clamp(0.0, 0.92),
                );
                let face = ((f - 0.355) / 0.03).clamp(0.0, 1.0) * (0.55 + 0.45 * free);
                let lip = if (0.325..0.355).contains(&f) {
                    0.14 * free
                } else {
                    0.0
                };
                let k = if cut { 1.0 - 0.20 * free } else { 1.0 };
                scale(c, (k + lip) * (1.0 + 0.42 * sunny * face - 0.10 * face))
            }
        };
        put("shr", i + 1, other, tile(0, land::BEACH, &paint));
    }
    for i in 0..4 {
        // Bare rock breaking through.
        let paint = |u: f32, v: f32| {
            let f = inside(u, v) - 0.35 + 1.1 * (wrap(u, v, 5, 300 + i) - 0.5);
            let rock = scale(rock_tone(th), 0.75 + 0.9 * wrap(u, v, 7, 310 + i));
            mix(th.ground(Clear, u, v, 0), rock, f * 6.0)
        };
        put("out", i as usize + 1, 0, tile(0, land::ROCK, &paint));
    }
    // Where a road gives out: whole slabs, then loose ones, then crumbs in
    // the worn earth.
    for i in 0..3usize {
        for k in 0..4 {
            let paint = |u: f32, v: f32| {
                let earth = mix(
                    th.ground(Clear, u, v, 0),
                    th.ground(Rough, u, v, k),
                    1.6 * inside(u, v) * (1.0 - 0.25 * i as f32)
                        + 0.9 * (wrap(u, v, 7, 330 + k) - 0.5)
                        + 0.25,
                );
                // What is left of the paving lies in worn islands that
                // still show their joints.
                let few = [0.33, 0.53, 0.68][i];
                let n = 0.72 * wrap(u, v, 4, 340 + k) + 0.28 * wrap(u, v, 13, 350 + k);
                let rim = n + 0.10 * inside(u, v) - few;
                if rim < 0.0 {
                    // Dust and crumbs around them.
                    let near = 1.0 + rim / 0.10;
                    let grit = scale(th.ground(Pave, u, v, 0), 0.80 + 0.3 * grain(u, v, 9 + k));
                    return mix(earth, grit, 0.55 * near.max(0.0));
                }
                scale(
                    th.ground(Pave, u, v, 0),
                    if rim < 0.022 { 0.62 } else { 0.94 },
                )
            };
            put("pae", i + 1, k as usize, tile(0, land::CLEAR, &paint));
        }
    }
    for i in 0..2 {
        // A dashed line along x, then along y.
        let paint = |u: f32, v: f32| {
            let (a, b) = if i == 0 { (u, v) } else { (v, u) };
            let on = (b - 0.5).abs() < 0.045 && (0.2..0.8).contains(&a);
            if on && matches!(th, Theater::Urban | Theater::NewUrban) {
                [0.86, 0.80, 0.55]
            } else {
                th.ground(Pave, u, v, 0)
            }
        };
        put("mrk", i + 1, 0, tile(0, land::ROAD, &paint));
    }
    (out, hd_out)
}

fn rock_tone(th: Theater) -> Rgb {
    match th {
        Theater::Snow => [0.47, 0.50, 0.57],
        Theater::Desert => [0.62, 0.38, 0.24],
        Theater::Lunar => [0.30, 0.30, 0.36],
        _ => [0.46, 0.43, 0.38],
    }
}

/// Terrain-object types: eight plants, three rocks and an ore vein's mouth.
pub const PLANTS: usize = 8;

fn crown(m: &mut Model, at: V, r: f32, tone: Mat, seed: i32) {
    let dim = |k: f32| Mat {
        rgb: tone.rgb.map(|v| v * k),
        ..tone
    };
    // A dark heart, hidden but for the gaps between the boughs.
    m.ball(at, V(r * 0.60, r * 0.60, r * 0.48), dim(0.42));
    // Each bough carries a pad of leaves, flat below and rounded above.
    let boughs = if r > 0.25 { 9 } else { 6 };
    let mut pads = vec![(at + V(0.0, 0.0, r * 0.42), r * 0.50)];
    for i in 0..boughs {
        let n = |k: i32| noise(i, k, seed);
        let a = (i as f32 + 0.8 * n(1)) * TAU / boughs as f32;
        let out = r * (0.50 + 0.34 * n(2));
        let up = r * (0.62 * n(3) - 0.26);
        pads.push((
            at + V(a.cos() * out, a.sin() * out, up),
            r * (0.30 + 0.20 * n(4)),
        ));
    }
    for (j, (c, q)) in pads.into_iter().enumerate() {
        let j = j as i32 * 100;
        m.ball(c, V(q * 0.78, q * 0.78, q * 0.55), dim(0.62));
        let leaves = (q * 100.0) as i32 + 10;
        for i in 0..leaves {
            // Spread evenly over the upper shell of the pad.
            let n = |k: i32| noise(i + j, k, seed + 7);
            let z = 1.0 - 1.35 * (i as f32 + 0.5) / leaves as f32;
            let a = i as f32 * 2.4 + 0.9 * n(1);
            let flat = (1.0 - z * z).max(0.0).sqrt();
            let p = c + V(
                a.cos() * flat * q,
                a.sin() * flat * q,
                z * q * 0.68 + 0.10 * q * (n(2) - 0.5),
            );
            let k = 0.72 + 0.42 * n(3) + 0.18 * z;
            let warm = 1.0 + 0.16 * (n(4) - 0.3);
            let s = 0.030 + 0.020 * n(5);
            // Tufts with edges, not beads.
            m.boulder(
                p,
                V(s * 1.45, s * 1.45, s * 1.05),
                seed + i + j,
                Mat {
                    rgb: [tone.rgb[0] * k * warm, tone.rgb[1] * k, tone.rgb[2] * k],
                    ..tone
                },
            );
        }
    }
}

/// The model of plant `i` of a theater, standing at the origin.
pub fn plant(th: Theater, i: usize) -> Model {
    let mut m = Model::new();
    let seed = i as i32 * 7 + th as i32 * 101;
    let bark = soft(0.36, 0.25, 0.16);
    let n = |k: i32| noise(k, 3, seed);
    let mottle = |r: f32, g: f32, b: f32| soft(r, g, b).with(Pattern::Mottle(0.05));
    let o = V(0.0, 0.0, 0.0);
    let pine = |m: &mut Model, h: f32, snow: bool| {
        m.rod(o, V(0.0, 0.0, h * 0.3), 0.045, bark);
        // Whorls of drooping boughs around a dark core.
        let tiers = 6;
        for k in 0..tiers {
            let up = k as f32 / tiers as f32;
            let z = h * (0.24 + 0.72 * up);
            let r = 0.36 * h * (1.0 - 0.88 * up) / 1.1;
            m.cone(
                V(0.0, 0.0, z - h * 0.05),
                V(0.0, 0.0, z + h * 0.15),
                r * 0.62,
                0.015,
                mottle(0.08, 0.22, 0.15),
            );
            let boughs = 9 - k;
            for j in 0..boughs {
                let q = noise(j, k, seed + 5);
                let a = (j as f32 + 0.6 * q) * TAU / boughs as f32 + k as f32 * 0.7;
                let d = V(a.cos(), a.sin(), 0.0);
                let len = r * (0.82 + 0.36 * q);
                let top = V(0.0, 0.0, z + h * 0.05);
                let tip = d.times(len) + V(0.0, 0.0, z - h * 0.08);
                let tone = mottle(0.11 + 0.06 * q, 0.29 + 0.09 * q, 0.17 + 0.04 * q);
                m.cone(top, tip, 0.075 * h * (1.0 - 0.62 * up), 0.018, tone);
                if snow && q > 0.22 {
                    let lift = V(0.0, 0.0, 0.035 * h);
                    m.cone(
                        top + lift,
                        top + (tip - top).times(0.80) + lift,
                        0.055 * h * (1.0 - 0.62 * up),
                        0.015,
                        soft(0.90, 0.94, 1.0),
                    );
                }
            }
        }
        // The leader stands up thin above the rest.
        let tip = |z: f32| V(0.0, 0.0, z * h);
        m.cone(
            tip(0.80),
            tip(1.16),
            0.055 * h,
            0.006,
            mottle(0.12, 0.31, 0.18),
        );
        if snow {
            let white = soft(0.90, 0.94, 1.0);
            m.cone(
                tip(0.98) + V(0.01, -0.01, 0.0),
                tip(1.17),
                0.034 * h,
                0.006,
                white,
            );
        }
    };
    let leafy = |m: &mut Model, h: f32, r: f32, tone: Mat| {
        limb(
            m,
            &[o, V(0.02, 0.0, h * 0.4), V(0.0, 0.03, h * 0.7)],
            0.06,
            0.04,
            bark,
        );
        crown(m, V(0.0, 0.0, h * 0.76), r, tone, seed);
        // A lower bough on one side breaks the ball.
        let a = n(21) * TAU;
        let out = V(a.cos(), a.sin(), 0.0).times(r * 0.72);
        let at = out + V(0.0, 0.0, h * 0.76 - r * 0.42);
        m.rod(V(0.0, 0.0, h * 0.42), at, 0.030, bark);
        crown(m, at, r * 0.52, tone, seed + 5);
    };
    // A tall narrow tree, a spreading one on boughs, and a leaning pair.
    let tall = |m: &mut Model, h: f32, tone: Mat| {
        m.rod(o, V(0.0, 0.0, h * 0.4), 0.045, bark);
        for k in 0..6 {
            let up = k as f32 / 5.0;
            let w = 0.17 * (1.0 - (up * 1.5 - 0.55).powi(2) * 0.75);
            let at = V(0.03 * n(k), 0.03 * n(k + 9), h * (0.26 + 0.70 * up));
            crown(m, at, w, tone, seed + k);
        }
    };
    let broad = |m: &mut Model, h: f32, tone: Mat| {
        limb(m, &[o, V(0.0, 0.02, h * 0.42)], 0.075, 0.055, bark);
        for k in 0..5 {
            let a = k as f32 * TAU / 5.0 + n(1);
            let d = V(a.cos(), a.sin(), 0.0).times(0.26 + 0.08 * n(k + 3));
            let top = d + V(0.0, 0.0, h * (0.72 + 0.16 * n(k + 5)));
            limb(m, &[V(0.0, 0.02, h * 0.40), top], 0.04, 0.02, bark);
            crown(m, top, 0.17 + 0.05 * n(k + 7), tone, seed + k);
        }
        crown(m, V(0.0, 0.0, h * 1.02), 0.21, tone, seed + 9);
    };
    let pair = |m: &mut Model, h: f32, tone: Mat| {
        for (s, k) in [(-1.0, 1.0), (1.0, 0.74)] {
            let top = V(0.20 * s, -0.16 * s, h * k);
            limb(m, &[o, V(0.04 * s, 0.0, h * 0.35), top], 0.05, 0.03, bark);
            crown(m, top, 0.24 * k, tone, seed + (k * 9.0) as i32);
        }
    };
    match th {
        Theater::Snow => match i {
            0..=4 => pine(&mut m, 0.9 + 0.16 * i as f32, true),
            5 | 6 => {
                // A bare tree.
                let h = 0.85 + 0.2 * n(1);
                limb(&mut m, &[o, V(0.0, 0.0, h * 0.5)], 0.055, 0.04, bark);
                for k in 0..6 {
                    let a = k as f32 * TAU / 6.0 + n(k);
                    let z = h * (0.40 + 0.04 * k as f32);
                    limb(
                        &mut m,
                        &[
                            V(0.0, 0.0, z),
                            V(0.16 * a.cos(), 0.16 * a.sin(), z + 0.2),
                            V(0.26 * a.cos(), 0.26 * a.sin(), z + 0.45),
                        ],
                        0.03,
                        0.01,
                        bark,
                    );
                }
            }
            _ => crown(
                &mut m,
                V(0.0, 0.0, 0.14),
                0.26,
                soft(0.86, 0.91, 0.97),
                seed,
            ),
        },
        Theater::Desert => match i {
            0..=3 => {
                // Palms.
                let h = 0.95 + 0.14 * i as f32;
                let lean = V(0.10 * (n(1) - 0.5), 0.14 * (n(2) - 0.5), 0.0);
                let top = V(0.0, 0.0, h) + lean.times(2.0);
                limb(
                    &mut m,
                    &[o, V(0.0, 0.0, h * 0.5) + lean, top],
                    0.055,
                    0.035,
                    soft(0.52, 0.40, 0.26).with(Pattern::Ribs(0.08)),
                );
                // Fronds that arch and hang, each a rib with leaves down both
                // sides; the oldest hang dry against the trunk.
                for k in 0..15 {
                    let q = |j: i32| noise(k, j, seed + 11);
                    let dry = k >= 11;
                    let a = k as f32 * 2.4 + 0.5 * q(1);
                    let d = V(a.cos(), a.sin(), 0.0);
                    let side = V(-d.1, d.0, 0.0);
                    let l = if dry { 0.20 } else { 0.40 + 0.12 * q(2) };
                    let rise = if dry { -0.30 } else { 0.62 - 0.06 * k as f32 };
                    let at = |u: f32| {
                        top + d.times(l * u)
                            + V(0.0, 0.0, l * (rise * u - (0.75 + 0.5 * q(3)) * u * u))
                    };
                    let tone = if dry {
                        soft(0.44, 0.33, 0.17)
                    } else {
                        let g = 0.78 + 0.45 * q(4);
                        soft(0.25 * g, 0.38 * g, 0.13 * g)
                    };
                    for i in 0..6 {
                        let u = i as f32 / 6.0;
                        m.rod(at(u), at(u + 1.0 / 6.0), 0.016, tone.dim(1.25));
                        let leaf = 0.11 * (1.15 - 0.75 * u);
                        for s in [-1.0, 1.0] {
                            let tip =
                                at(u + 0.22) + side.times(s * leaf) - V(0.0, 0.0, 0.55 * leaf);
                            m.cone(at(u + 0.05), tip, 0.028, 0.006, tone);
                        }
                    }
                }
                for k in 0..4 {
                    let a = k as f32 * 1.57;
                    m.ball(
                        top + V(0.05 * a.cos(), 0.05 * a.sin(), -0.05),
                        V(0.034, 0.034, 0.040),
                        soft(0.34, 0.22, 0.10),
                    );
                }
            }
            4 | 5 => {
                let green = soft(0.28, 0.46, 0.24).with(Pattern::Ribs(0.05));
                m.rod(o, V(0.0, 0.0, 0.62), 0.08, green);
                m.ball(V(0.0, 0.0, 0.62), V(0.08, 0.08, 0.08), green);
                for s in [-1.0, 1.0] {
                    let z = 0.26 + 0.10 * s * (i as f32 - 4.5);
                    limb(
                        &mut m,
                        &[
                            V(0.0, 0.0, z),
                            V(0.14 * s, -0.14 * s, z + 0.02),
                            V(0.15 * s, -0.15 * s, z + 0.24),
                        ],
                        0.055,
                        0.05,
                        green,
                    );
                }
            }
            _ => crown(
                &mut m,
                V(0.0, 0.0, 0.12),
                0.22,
                mottle(0.50, 0.50, 0.22),
                seed,
            ),
        },
        Theater::Lunar => match i {
            0..=4 => {
                // Spires of dull basalt; only what can be mined shines.
                let tone = [
                    soft(0.40, 0.38, 0.38),
                    soft(0.30, 0.29, 0.31),
                    soft(0.46, 0.43, 0.40),
                ][i % 3];
                // Broken columns that lean together, tallest in the middle,
                // with their own rubble at the foot.
                let lean = V(0.30 * (n(1) - 0.5), 0.30 * (n(2) - 0.5), 1.0).unit();
                let across = lean.cross(V(1.0, 0.2, 0.0)).unit();
                let along = across.cross(lean).unit();
                for k in 0..9 {
                    let q = |j: i32| noise(k, j, seed + 21);
                    let a = k as f32 * 2.4;
                    let out = 0.085 * (k as f32).sqrt();
                    let f = V(out * a.cos(), out * a.sin(), -0.05);
                    let tall = (0.62 + 0.09 * i as f32) * (1.0 - 0.085 * k as f32);
                    let h = tall * (0.75 + 0.40 * q(1));
                    let w = 0.052 + 0.022 * q(2);
                    let tone = tone.dim(0.85 + 0.35 * q(3));
                    let top = f + lean.times(h);
                    m.block(
                        (f, top),
                        (across, along),
                        (w, w),
                        (w * 0.86, w * 0.80),
                        tone,
                    );
                    m.block(
                        (top, top + lean.times(0.05 + 0.06 * q(4))),
                        (across, along),
                        (w * 0.86, w * 0.80),
                        (w * 0.30, w * 0.66),
                        tone.dim(1.18),
                    );
                }
                for k in 0..5 {
                    let q = |j: i32| noise(k, j, seed + 41);
                    let a = k as f32 * 1.3 + q(1);
                    let r = 0.035 + 0.04 * q(2);
                    m.boulder(
                        V(a.cos(), a.sin(), 0.0).times(0.24 + 0.14 * q(3)),
                        V(r, r, r * 0.8),
                        k + seed,
                        tone,
                    );
                }
            }
            _ => {
                for k in 0..4 {
                    let f = V((n(k) - 0.5) * 0.4, (n(k + 9) - 0.5) * 0.4, 0.0);
                    m.ball(f, V(0.10, 0.10, 0.10 + 0.08 * n(k)), glow(0.05, 0.62, 0.70));
                    m.ball(
                        f + V(-0.01, 0.01, 0.02),
                        V(0.11, 0.11, 0.09 + 0.08 * n(k)),
                        soft(0.30, 0.24, 0.40),
                    );
                }
            }
        },
        Theater::Temperate => match i {
            0 => leafy(&mut m, 0.90, 0.34, mottle(0.24, 0.42, 0.15)),
            1 => broad(&mut m, 0.95, mottle(0.22, 0.38, 0.13)),
            2 => tall(&mut m, 1.35, mottle(0.30, 0.46, 0.18)),
            3 => pair(&mut m, 0.95, mottle(0.42, 0.46, 0.16)),
            4 => pine(&mut m, 1.05, false),
            5 => pine(&mut m, 1.35, false),
            6 => leafy(&mut m, 0.85, 0.30, mottle(0.50, 0.38, 0.15)),
            _ => crown(
                &mut m,
                V(0.0, 0.0, 0.13),
                0.24,
                mottle(0.26, 0.44, 0.17),
                seed,
            ),
        },
        Theater::Urban | Theater::NewUrban => match i {
            0 => leafy(&mut m, 0.80, 0.28, mottle(0.26, 0.46, 0.18)),
            1 => broad(&mut m, 0.85, mottle(0.24, 0.42, 0.17)),
            2 => pair(&mut m, 0.85, mottle(0.36, 0.48, 0.20)),
            3 | 4 => {
                // A clipped cypress.
                m.rod(o, V(0.0, 0.0, 0.15), 0.04, bark);
                let h = if i == 3 { 1.0 } else { 0.82 };
                for k in 0..9 {
                    let up = k as f32 / 8.0;
                    let w = 0.145 * (1.0 - up).powf(0.6) * (0.6 + 1.6 * up).min(1.0) + 0.025;
                    crown(
                        &mut m,
                        V(0.0, 0.0, h * (0.16 + 0.84 * up)),
                        w,
                        mottle(0.13, 0.27, 0.13),
                        seed + k,
                    );
                }
            }
            5 => {
                // A planter.
                m.rod(o, V(0.0, 0.0, 0.14), 0.24, soft(0.62, 0.60, 0.56));
                crown(
                    &mut m,
                    V(0.0, 0.0, 0.26),
                    0.20,
                    mottle(0.62, 0.30, 0.36),
                    seed,
                );
            }
            6 => leafy(&mut m, 0.8, 0.28, mottle(0.52, 0.42, 0.17)),
            _ => {
                m.slab(
                    V(-0.35, -0.10, 0.0),
                    V(0.70, 0.20, 0.24),
                    mottle(0.20, 0.38, 0.17),
                );
            }
        },
    }
    m
}

/// The model of rock `i`.
pub fn rock(th: Theater, i: usize) -> Model {
    let mut m = Model::new();
    let tone = rock_tone(th);
    let seed = 400 + i as i32 * 13 + th as i32;
    for k in 0..4 + i as i32 * 2 {
        let n = |j: i32| noise(k, j, seed);
        let r = (0.13 + 0.15 * n(1)) * (1.0 + 0.25 * i as f32);
        let at = V((n(2) - 0.5) * 0.45, (n(3) - 0.5) * 0.45, 0.0);
        let q = 0.85 + 0.35 * n(4);
        let stone = Mat {
            rgb: tone.map(|v| v * q),
            ..soft(0.0, 0.0, 0.0).with(Pattern::Mottle(0.07))
        };
        let block = (
            at + V(0.0, 0.0, r * 0.42),
            V(r * 1.25, r * (0.95 + 0.4 * n(5)), r * (0.95 + 0.7 * n(6))),
            seed + k * 31,
        );
        m.boulder(block.0, block.1, block.2, stone);
        for j in 11..14 {
            // Chips at the foot.
            let a = n(j) * TAU;
            let q = r * (0.12 + 0.14 * n(j + 5));
            m.boulder(
                at + V(a.cos(), a.sin(), 0.0).times(r * 1.35),
                V(q, q, q),
                seed + k * 31 + j,
                stone,
            );
        }
        if th == Theater::Snow {
            let z = block.0.2 + block.1.2 * (0.42 + 0.25 * n(7));
            m.drift(block, z, 0.028, soft(0.52, 0.61, 0.78));
        }
    }
    m
}

/// The mouth of an ore vein: split rock round a dark shaft, with veins of
/// raw metal standing out of the cracks.
pub fn lode() -> Model {
    let mut m = Model::new();
    let stone = soft(0.34, 0.27, 0.21).with(Pattern::Mottle(0.10));
    let raw = mat(0.60, 0.47, 0.08).metal(0.75);
    m.cone(V(0.0, 0.0, 0.0), V(0.0, 0.0, 0.18), 0.44, 0.30, stone);
    for i in 0..9 {
        let q = |k: i32| noise(i, k, 611);
        let a = (i as f32 + 0.5 * q(1)) * TAU / 9.0;
        let d = V(a.cos(), a.sin(), 0.0);
        let tall = 0.09 + 0.10 * q(2);
        m.boulder(
            d.times(0.36) + V(0.0, 0.0, 0.08),
            V(0.13, 0.13, tall),
            620 + i,
            stone,
        );
        if i % 3 != 1 {
            // A seam of metal breaks out between the stones.
            let foot = d.yaw(0.32).times(0.34) + V(0.0, 0.0, 0.08);
            m.boulder(foot, V(0.10, 0.10, 0.12 + 0.10 * q(3)), 640 + i, raw);
        }
    }
    // Out of its mouth stands a sheaf of square crystals, polished above.
    for i in 0..7 {
        let q = |k: i32| noise(i, k, 667);
        let a = i as f32 * TAU / 6.0;
        let lean = if i == 6 { 0.0 } else { 0.34 };
        let up = V(lean * a.cos(), lean * a.sin(), 1.0).unit();
        let foot = V(0.62 * lean * a.cos(), 0.62 * lean * a.sin(), 0.10);
        let u = V(-a.sin(), a.cos(), 0.0);
        let w = 0.085 + 0.045 * q(1);
        let tip = foot + up.times(0.26 + 0.24 * q(2) + if i == 6 { 0.26 } else { 0.0 });
        let v = up.cross(u);
        m.block((foot, tip), (u, v), (w, w), (w, w), raw);
        m.block(
            (tip, tip + up.times(0.02)),
            (u, v),
            (w * 0.86, w * 0.86),
            (w * 0.80, w * 0.80),
            mat(0.94, 0.78, 0.24).metal(0.75),
        );
    }
    m
}

/// A body with its shadow as a sprite file.
fn still_scaled(m: &Model, w: i32, h: i32, scale: i32) -> Vec<u8> {
    let lens = Lens::centred(w, h).scaled(scale);
    sprite::shp_shadowed_scaled(vec![lens.body(m)], vec![lens.shadow(m)], scale)
}

/// The theater's terrain-object files.
pub fn objects(th: Theater) -> Vec<(String, Vec<u8>)> {
    objects_scaled(th, 1)
}

/// Scaled variant of [`objects`] for `glasnost-hd.mix`.
pub fn objects_scaled(th: Theater, scale: i32) -> Vec<(String, Vec<u8>)> {
    let e = th.suffix();
    let mut out = Vec::new();
    for i in 0..PLANTS {
        out.push((
            format!("TREE{:02}.{e}", i + 1),
            still_scaled(&plant(th, i).scale(1.22), 240, 180, scale),
        ));
    }
    for i in 0..3 {
        out.push((
            format!("ROCK{:02}.{e}", i + 1),
            still_scaled(&rock(th, i), 160, 110, scale),
        ));
    }
    out.push((format!("LODE.{e}"), still_scaled(&lode(), 100, 100, scale)));
    out
}

/// Stages of an ore overlay.
// spec: S-0112 claim 10 (twelve stage pictures)
const STAGES: usize = 12;

/// A cut crystal: a leaning prism with flat faces and a bright point.
fn gem(r: f32, tone: Mat, turn: f32, lean: f32) -> Model {
    let mut m = Model::new();
    let h = r * (1.8 + 1.1 * lean);
    let w = r * 0.78;
    m.taper(V(-w, -w, 0.0), V(2.0 * w, 2.0 * w, h), [w * 0.18; 4], tone);
    // One face mirrors the sky.
    m.taper(
        V(w * 0.80, -w * 0.62, h * 0.18),
        V(w * 0.24, w * 0.9, h * 0.74),
        [0.0, w * 0.10, 0.0, w * 0.25],
        Mat {
            rgb: tone.rgb.map(|c| (c * 1.7 + 0.30).min(1.0)),
            ..tone
        },
    );
    let v = w * 0.82;
    m.taper(
        V(-v, -v, h),
        V(2.0 * v, 2.0 * v, r * 1.3),
        [v * 0.96, v * 0.96, v * 0.96, v * 0.96],
        Mat {
            rgb: tone.rgb.map(|c| (c * 1.25 + 0.08).min(1.0)),
            ..tone
        },
    );
    if turn > 0.62 {
        let s = r * 0.30;
        m.ball(V(0.0, 0.0, h + r * 1.2), V(s, s, s), glow(0.55, 0.95, 1.0));
    }
    m.yaw(turn * TAU)
}

/// One ore sprite: `rich` crystals of `tone`, lying on slope shape `s`.
fn ore(tone: [Mat; 2], sharp: bool, s: usize, k: i32, scale: i32) -> Vec<u8> {
    let lens = Lens::centred(60, 60).scaled(scale);
    let (mut body, mut shade) = (Vec::new(), Vec::new());
    for stage in 0..STAGES {
        let mut m = Model::new();
        let n = 2 + (stage as i32 * 7 + 4) / 9;
        // A bed of gravel and small shards ties the lumps into one seam.
        for i in 0..2 + stage as i32 / 4 {
            let q = |j: i32| noise(i, j, 900 + k * 29);
            let (x, y) = (0.98 * q(1) - 0.49, 0.98 * q(2) - 0.49);
            let (z, _, _) = height(CORNERS[s], x + 0.5, y + 0.5);
            let at = V(x, y, z * crate::solid::LEVEL);
            let r = 0.016 + 0.026 * q(3);
            let t = tone[1].dim(0.72 + 0.30 * q(4));
            if sharp {
                let tip = V(0.8 * r * (q(5) - 0.5), 0.8 * r * (q(6) - 0.5), r * 2.2);
                m.cone(at, at + tip, r * 0.9, r * 0.2, t);
            } else {
                m.boulder(at, V(r * 1.5, r * 1.4, r * 0.9), i * 5 + k, t);
            }
        }
        for i in 0..n {
            let q = |j: i32| noise(i, j, 500 + k * 19);
            // Two heaps and a few strays, one great lump among them.
            let heap = |j: i32| noise(i % 2, j, 700 + k * 23);
            let near = if q(9) > 0.78 { 0.05 } else { 0.62 };
            let place = |a: f32, b: f32| (a + (b - a) * near) * 0.86 - 0.43;
            let (x, y) = (place(q(1), heap(1)), place(q(2), heap(2)));
            let (z, _, _) = height(CORNERS[s], x + 0.5, y + 0.5);
            let at = V(x, y, z * crate::solid::LEVEL);
            let r = if i == 0 {
                0.100 + 0.0100 * stage as f32
            } else {
                0.048 + 0.062 * q(3) * q(3) + 0.0048 * stage as f32
            };
            let t = tone[usize::from(q(4) > 0.6)];
            if sharp {
                // Now one tall point, now a clump that leans apart.
                let r = r * (0.62 + 0.62 * q(8));
                m.add(&gem(r, t, q(5), q(6)).at(at));
                for j in 0..(q(7) * 3.6) as i32 {
                    let d = V(r * 1.3, 0.0, 0.0).yaw(q(5) * TAU + 2.1 * j as f32);
                    let foot = at + d.times(0.7);
                    let tip = at + d.times(1.9) + V(0.0, 0.0, r * (1.6 + 1.5 * noise(i, j, 78)));
                    m.cone(foot, tip, r * 0.55, r * 0.10, tone[(j as usize + 1) % 2]);
                }
            } else {
                // They sit in lumps of the dark rock that bore them.
                for j in 0..2 {
                    let p = |a: i32| noise(i * 5 + j, a, 300 + k);
                    let d = V(r * (0.75 + 0.5 * p(1)), 0.0, 0.0).yaw(p(2) * TAU);
                    let h = r * (0.55 + 0.45 * p(3));
                    m.boulder(
                        at + d + V(0.0, 0.0, 0.3 * h),
                        V(1.25 * h, 1.05 * h, 0.85 * h),
                        i * 9 + j + k,
                        soft(0.27, 0.22, 0.17),
                    );
                }
                // Square crystals grown through each other, as in pyrite:

                // they stand upright, big ones behind and low ones before.
                let turn = q(5) * 1.57;
                for j in 0..3 + i32::from(q(7) > 0.45) {
                    let p = |a: i32| noise(i * 7 + j, a, 80 + k);
                    let size = r * if j == 0 { 1.0 } else { 0.50 + 0.28 * p(1) };
                    let off = if j == 0 {
                        V(0.0, 0.0, size * 0.55)
                    } else {
                        let d = V(r * 1.05, 0.0, 0.0).yaw(q(5) * TAU + 2.3 * j as f32);
                        d + V(0.0, 0.0, size * 0.45)
                    };
                    let up = V(0.36 * (p(2) - 0.5), 0.36 * (p(3) - 0.5), 1.0).unit();
                    let u = V(1.0, 0.0, 0.0)
                        .yaw(turn + 0.5 * (p(4) - 0.5))
                        .cross(up)
                        .unit();
                    let w = up.cross(u);
                    let c = at + off;
                    let t = if j == 0 { t } else { tone[j as usize % 2] };
                    m.block(
                        (c - up.times(size), c + up.times(size * 0.92)),
                        (u, w),
                        (size * 0.92, size * 0.92),
                        (size * 0.92, size * 0.92),
                        t,
                    );
                    // The upper face is polished and catches the sun.
                    m.block(
                        (c + up.times(size * 0.90), c + up.times(size * 0.99)),
                        (u, w),
                        (size * 0.80, size * 0.80),
                        (size * 0.74, size * 0.74),
                        Mat {
                            rgb: [
                                (t.rgb[0] * 1.35 + 0.04).min(0.96),
                                (t.rgb[1] * 1.38 + 0.03).min(0.86),
                                t.rgb[2] * 1.5,
                            ],
                            ..t
                        },
                    );
                    if j == 0 && i < 2 && q(6) > 0.35 {
                        let edge = c + (up + u + w).times(size * 0.88);
                        m.ball(edge, V(0.022, 0.022, 0.022), glow(1.0, 0.95, 0.62));
                    }
                }
            }
        }
        body.push(lens.body(&m));
        shade.push(lens.shadow(&m));
    }
    sprite::shp_shadowed_scaled(body, shade, scale)
}

/// Ore (`A`) and crystal (`B`) overlays: twelve flat and eight sloped.
pub fn resources() -> Vec<(String, Vec<u8>)> {
    resources_scaled(1)
}

/// Scaled variant of [`resources`] for `glasnost-hd.mix`.
pub fn resources_scaled(scale: i32) -> Vec<(String, Vec<u8>)> {
    let gold = [
        mat(0.52, 0.38, 0.09).metal(0.75),
        mat(0.34, 0.26, 0.11).metal(0.55),
    ];
    let gem = [
        mat(0.20, 0.50, 0.72).metal(0.7),
        mat(0.12, 0.28, 0.54).metal(0.7),
    ];
    let mut out = Vec::new();
    for (stem, tone, sharp) in [("ORA", gold, false), ("ORB", gem, true)] {
        for k in 0..20usize {
            // spec: S-0112 claim 4 (the sloped types follow, two a shape)
            let s = if k < 12 { 0 } else { (k - 12) / 2 + 1 };
            out.push((
                format!("{stem}{:02}.SHP", k + 1),
                ore(tone, sharp, s, k as i32, scale),
            ));
        }
    }
    out
}

/// A side's wall: sixteen connections in three states of repair.
// spec: S-0112 claim 7 (frame = 16 × damage stage + connection bits)
pub fn wall(style: Style) -> Vec<u8> {
    wall_scaled(style, 1)
}

/// Scaled variant of [`wall`] for `glasnost-hd.mix`.
pub fn wall_scaled(style: Style, scale: i32) -> Vec<u8> {
    let lens = Lens::centred(90, 90).scaled(scale);
    let (mut body, mut shade) = (Vec::new(), Vec::new());
    for stage in 0..3 {
        for bits in 0..16 {
            let m = wall_piece(style, bits, stage);
            body.push(lens.body(&m));
            shade.push(lens.shadow(&m));
        }
    }
    sprite::shp_shadowed_scaled(body, shade, scale)
}

/// The wall in one cell, about its middle: `bits` tells to which sides it
/// goes on and `stage` how much of it is shot away.
pub fn wall_piece(style: Style, bits: i32, stage: usize) -> Model {
    let k = style.look();
    let up = |z: f32| V(0.0, 0.0, z);
    let patina = mat(0.22, 0.38, 0.34).metal(0.5);
    let brass = mat(0.60, 0.46, 0.22).metal(0.9);
    let steel = mat(0.62, 0.66, 0.70).metal(0.95);
    let dark = mat(0.20, 0.22, 0.25).metal(0.8);
    let footing = soft(0.40, 0.39, 0.36);
    let mut m = Model::new();
    let ways = [
        (1, V(0.0, -0.5, 0.0)),
        (2, V(0.5, 0.0, 0.0)),
        (4, V(0.0, 0.5, 0.0)),
        (8, V(-0.5, 0.0, 0.0)),
    ];
    for (bit, d) in ways {
        if bits & bit == 0 {
            continue;
        }
        let n = |j: i32| noise(j, bit, 9 + stage as i32);
        let side = V(d.1.abs(), d.0.abs(), 0.0);
        // A piece of the run from `a` to `b` of the way out, `w` to each
        // side, from the height `z` to `top`.
        let piece = |m: &mut Model, (a, b): (f32, f32), w: f32, (z, top): (f32, f32), t: Mat| {
            let (p, q) = (d.times(a), d.times(b));
            let lo = V(p.0.min(q.0), p.1.min(q.1), z) - side.times(w);
            let hi = V(p.0.max(q.0), p.1.max(q.1), top) + side.times(w);
            m.slab(lo, hi - lo, t);
        };
        // Broken lumps lie at its foot.
        let lumps = |m: &mut Model, count: i32, tone: Mat| {
            for i in 0..count {
                let out = if n(i + 60) > 0.5 { 1.0 } else { -1.0 };
                let r = 0.045 + 0.055 * n(i + 61);
                let at =
                    d.times(0.15 + 0.85 * n(i + 62)) + side.times(out * (0.13 + 0.12 * n(i + 63)));
                m.boulder(at + up(r * 0.5), V(r, r * 0.9, r * 0.8), i + bit, tone);
            }
        };
        piece(&mut m, (0.0, 1.0), 0.155, (0.0, 0.045), footing);
        match style {
            Style::Meridian => {
                // A steel trough, and over it three bars of light held taut
                // between ribs of the same steel as the Compact's domes.
                let foot = [0.17, 0.14, 0.09][stage];
                piece(&mut m, (0.0, 1.0), 0.105, (0.04, foot), dark);
                piece(&mut m, (0.0, 1.0), 0.075, (foot, foot + 0.035), steel);
                for (i, t) in [0.40f32, 0.86].into_iter().enumerate() {
                    let i = i as i32;
                    let lost = stage == 2 || 0.42 > n(i + 5) + 0.12 && stage > 0;
                    let tall = if lost { 0.24 + 0.08 * n(i) } else { 0.62 };
                    let p = d.times(t);
                    let out = side.times(if lost { 0.10 } else { 0.0 });
                    m.cone(p + up(foot), p + out + up(tall), 0.050, 0.036, steel);
                    if !lost {
                        m.rod(p + up(0.53), p + up(0.60), 0.062, HOUSE);
                    }
                }
                for (i, z) in [0.27, 0.38, 0.49].into_iter().enumerate() {
                    match stage {
                        0 => {
                            m.rod(up(z), d + up(z), 0.026, k.light);
                        }
                        1 if i != 1 => {
                            // The field fails and only sputters.
                            let from = 0.20 + 0.25 * n(i as i32 + 20);
                            m.rod(d.times(from) + up(z), d + up(z), 0.020, k.light);
                        }
                        _ => {}
                    }
                }
                lumps(&mut m, 3 * stage as i32, dark);
            }
            Style::Kiln => {
                // Brick between iron piers, under a coping of cast iron with
                // spikes; a shot wall is ragged course by course.
                let parts = 10;
                for i in 0..parts {
                    let t = |j: i32| (i + j) as f32 / parts as f32;
                    let wave = (0.55 * n(i / 3) + 0.45 * n(i + 30)) * stage as f32;
                    let top = (0.48 - 0.30 * wave).max(0.10);
                    let whole = top > 0.40;
                    piece(&mut m, (t(0), t(1)), 0.095, (0.04, top), k.wall);
                    if whole {
                        piece(&mut m, (t(0), t(1)), 0.125, (top, top + 0.05), k.trim);
                    }
                }
                for t in [0.42, 0.92] {
                    let top = if stage == 0 {
                        0.56
                    } else {
                        0.52 - 0.34 * n((t * 9.0) as i32) * stage as f32
                    };
                    piece(
                        &mut m,
                        (t - 0.055, t + 0.055),
                        0.130,
                        (0.0, top.max(0.16)),
                        dark,
                    );
                    if stage == 0 {
                        m.cone(
                            d.times(t) + up(0.54),
                            d.times(t) + up(0.70),
                            0.035,
                            0.006,
                            dark,
                        );
                    }
                }
                if stage == 0 {
                    // A loophole with fire behind it.
                    piece(&mut m, (0.60, 0.74), 0.100, (0.25, 0.33), k.light);
                }
                lumps(&mut m, 5 * stage as i32, k.wall);
            }
            Style::Choir => {
                m.rod(up(0.11), d + up(0.11), 0.135, patina);
                m.rod(up(0.25), d + up(0.25), 0.036, brass);
                for t in [0.30, 0.72] {
                    m.rod(
                        d.times(t) + up(0.11),
                        d.times(t + 0.07) + up(0.11),
                        0.150,
                        brass,
                    );
                }
                for i in 0..3 {
                    // Hooked claws in even rank, all bent the same way.
                    let p = d.times((i as f32 + 0.75) / 3.0);
                    if stage as f32 * 0.34 > n(i + 40) {
                        m.cone(p + up(0.18), p + up(0.27), 0.085, 0.070, brass);
                        continue;
                    }
                    let lean = V(0.10, 0.10, 0.0);
                    let tall = [0.62, 0.56, 0.44][stage] * if i == 1 { 1.12 } else { 0.90 };
                    let tip = p + lean + up(tall);
                    let mid = p + lean.times(-0.3) + up(tall * 0.5);
                    limb(&mut m, &[p, mid, tip], 0.074, 0.014, patina);
                    m.cone(p, p + up(0.22), 0.110, 0.088, brass);
                    if stage == 0 || n(i + 80) > 0.6 {
                        m.ball(tip - up(0.05), V(0.036, 0.036, 0.055), k.light);
                    }
                }
                lumps(&mut m, 3 * stage as i32, patina);
            }
        }
    }
    let h = [0.62, 0.56, 0.36][stage];
    match style {
        Style::Meridian => {
            // The post carries a ring, the Compact's mark, about its lamp.
            m.cone(up(0.0), up(0.12), 0.215, 0.185, dark);
            // A square pylon, the owner's plate on two of its sides.
            m.taper(
                V(-0.115, -0.115, 0.10),
                V(0.23, 0.23, h - 0.20),
                [0.035, 0.035, 0.035, 0.035],
                steel.dim(0.85),
            );
            for (x, y) in [(1.0, 0.0), (0.0, 1.0)] {
                m.taper(
                    V(0.080 * x - 0.055, 0.080 * y - 0.055, 0.16),
                    V(0.11, 0.11, h - 0.34),
                    [0.012, 0.012, 0.012, 0.012],
                    HOUSE,
                );
            }
            if stage < 2 {
                m.rod(up(h - 0.12), up(h - 0.04), 0.135, dark);
                crate::buildings::ring(
                    &mut m,
                    up(h + 0.06),
                    (V(0.7071, -0.7071, 0.0), V(0.0, 0.0, 1.0)),
                    0.125,
                    0.034,
                    steel,
                );
                m.ball(
                    up(h + 0.06),
                    V(0.070, 0.070, 0.070),
                    if stage == 0 { k.light } else { k.dark },
                );
            }
        }
        Style::Kiln => {
            m.slab(V(-0.17, -0.17, 0.0), V(0.34, 0.34, 0.09), dark);
            m.slab(V(-0.14, -0.14, 0.0), V(0.28, 0.28, h), k.wall);
            if stage < 2 {
                m.slab(V(-0.17, -0.17, h), V(0.34, 0.34, 0.05), k.trim);
                m.wedge(
                    V(-0.13, -0.13, h + 0.05),
                    V(0.26, 0.26, 0.12),
                    0.13,
                    0.13,
                    HOUSE,
                );
            } else {
                m.slab(V(-0.14, -0.14, h), V(0.15, 0.28, 0.12), k.wall);
                m.slab(V(-0.14, -0.14, h), V(0.28, 0.12, 0.06), k.wall);
            }
        }
        Style::Choir => {
            m.cone(up(0.0), up(0.06), 0.20, 0.18, footing);
            m.ball(up(0.14), V(0.185, 0.185, 0.17), patina);
            m.rod(up(0.20), up(0.25), 0.170, brass);
            m.ball(up(0.27), V(0.145, 0.145, 0.11), HOUSE);
            let bend = [up(0.2), V(0.05, 0.02, h * 0.7), V(-0.03, 0.04, h * 1.25)];
            limb(&mut m, &bend, 0.07, 0.012, patina);
            if stage == 0 {
                m.ball(bend[2], V(0.040, 0.040, 0.055), k.light);
            }
        }
    }
    if stage == 0 {
        return m;
    }
    let mut m = m.charred(1.0 - 0.10 * stage as f32);
    // What powers it still sputters in the breach: stumps of the light bars,
    // embers in the brick, sap run out of the claws.
    for (bit, d) in ways {
        if bits & bit == 0 {
            continue;
        }
        let n = |j: i32| noise(j, bit, 47 + stage as i32);
        for i in 0..2 {
            let p = d.times(0.30 + 0.45 * i as f32 + 0.15 * n(i));
            match style {
                Style::Meridian => {
                    let z = [0.27, 0.49][i as usize] - 0.10 * (stage - 1) as f32;
                    let long = 0.16 + 0.14 * n(i + 5);
                    m.rod(p + up(z), p + d.times(long) + up(z - 0.03), 0.026, k.light);
                }
                Style::Kiln => {
                    let out = V(d.1.abs(), d.0.abs(), 0.0).times(0.10);
                    m.ball(
                        p + out + up(0.10 + 0.08 * n(i)),
                        V(0.05, 0.05, 0.035),
                        k.light,
                    );
                }
                Style::Choir => {
                    let out = V(d.1.abs(), d.0.abs(), 0.0).times(0.17);
                    m.ball(p + out + up(0.03), V(0.09, 0.07, 0.02), k.light);
                }
            }
        }
    }
    m
}

/// The crates: on land, a wooden one, and afloat.
pub fn crate_box(kind: usize) -> Vec<u8> {
    crate_box_scaled(kind, 1)
}

/// Scaled variant of [`crate_box`] for `glasnost-hd.mix`.
pub fn crate_box_scaled(kind: usize, scale: i32) -> Vec<u8> {
    let mut m = Model::new();
    let wood = soft(0.62, 0.44, 0.24).with(Pattern::Ribs(0.08));
    let steel = soft(0.52, 0.56, 0.62).with(Pattern::Panels(0.14));
    let band = soft(0.90, 0.72, 0.12);
    let tone = if kind == 1 { wood } else { steel };
    if kind == 2 {
        for s in [-0.2, 0.2] {
            m.rod(V(-0.24, s, 0.04), V(0.24, s, 0.04), 0.08, band);
        }
    }
    m.slab(V(-0.19, -0.19, 0.02), V(0.38, 0.38, 0.32), tone);
    m.slab(V(-0.20, -0.05, 0.02), V(0.40, 0.10, 0.33), band);
    m.slab(V(-0.05, -0.20, 0.02), V(0.10, 0.40, 0.33), band);
    still_scaled(&m, 60, 60, scale)
}

/// A crater or scorch over `n` cells a side.
pub fn smudge(th: Theater, n: i32, scorch: bool, k: i32) -> Vec<u8> {
    smudge_scaled(th, n, scorch, k, 1)
}

/// Scaled variant of [`smudge`] for `glasnost-hd.mix`.
pub fn smudge_scaled(th: Theater, n: i32, scorch: bool, k: i32, scale_factor: i32) -> Vec<u8> {
    let sf = scale_factor.clamp(1, 4);
    let (w, h) = (60 * n * sf, 30 * n * sf);
    let mut frames = Vec::new();
    let mut p = Picture::new(w, h);
    let base = th.ground(Ground::Clear, 0.5, 0.5, 0);
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (
                (x - w / 2) as f32 / (30.0 * sf as f32),
                (y - h / 2) as f32 / (15.0 * sf as f32),
            );
            let (u, v) = ((sx + sy) / 2.0, (sy - sx) / 2.0);
            let r = 0.40 * n as f32;
            let a = v.atan2(u);
            let edge = 1.0
                + 0.22 * (wrap(a / TAU + 0.5, 0.3, 7, 700 + k) - 0.5)
                + 0.12 * (wrap(a / TAU + 0.5, 0.7, 17, 710 + k) - 0.5);
            let d = (u * u + v * v).sqrt() / (r * edge);
            let grit = 0.80 + 0.4 * noise(x, y, 720 + k);
            let c = if scorch {
                (d < 1.0 && noise(x, y, 730 + k) > d * d * 0.95)
                    .then(|| scale(base, (0.26 + 0.30 * d) * grit))
            } else if d < 0.72 {
                // Dark on the lit side, bright on the far side.
                Some(scale(base, (0.52 + 0.30 * (u - v) / r) * grit))
            } else if d < 1.0 {
                Some(scale(base, (1.0 - 0.28 * (u - v) / r) * grit))
            } else {
                (d < 1.5 && noise(x, y, 740 + k) > 0.55 + 0.45 * (d - 1.0) / 0.5)
                    .then(|| scale(base, 0.70 * grit))
            };
            if let Some(c) = c {
                p.set(x, y, palette::nearest(c));
            }
        }
    }
    frames.push(p);
    sprite::shp_scaled(&frames, sf)
}

/// The edge and corner neighbours each cover picture shows covered, as bits:
/// N 1, E 2, S 4, W 8, NW 16, NE 32, SE 64, SW 128.
// spec: S-0110 T1 (cover pictures)
fn cover(frame: usize) -> u8 {
    const NW: u8 = 16;
    const NE: u8 = 32;
    const SE: u8 = 64;
    const SW: u8 = 128;
    const T: [u8; 31] = [
        1 | SE,
        2 | SW,
        1 | 2 | SW,
        4 | NW,
        2 | 4 | NW,
        8 | NE,
        1 | 8 | SE,
        4 | 8 | NE,
        1 | SW,
        2 | NW,
        4 | NE,
        8 | SE,
        1 | SE | SW,
        2 | NW | SW,
        4 | NW | NE,
        8 | NE | SE,
        NW,
        NE,
        SE,
        SW,
        NW | NE,
        NE | SE,
        SE | SW,
        NW | SW,
        NW | NE | SE,
        NE | SE | SW,
        NW | SE | SW,
        NW | NE | SW,
        NW | SE,
        NE | SW,
        NW | NE | SE | SW,
    ];
    if frame < 16 {
        frame as u8
    } else {
        T[frame - 16]
    }
}

/// The 47 cover pictures of the shroud or the fog: how much light each
/// pixel lets through, 127 for all of it.
// spec: S-0110 (light values; the shroud's transparent value 254)
pub fn shroud(fog: bool) -> Vec<u8> {
    let frames: Vec<Picture> = (0..47)
        .map(|f| {
            let c = cover(f);
            let on = |b: u8| c & b != 0;
            let mut p = Picture::new(60, 30);
            p.fill(0, 0, 60, 30, if fog { 127 } else { 254 });
            for y in 0..30 {
                for x in 0..60 {
                    let (sx, sy) = ((x as f32 + 0.5 - 30.0) / 30.0, (y as f32 + 0.5) / 15.0);
                    let (u, v) = ((sy + sx) / 2.0, (sy - sx) / 2.0);
                    if !(-0.02..=1.02).contains(&u) || !(-0.02..=1.02).contains(&v) {
                        continue;
                    }
                    // Distance to the nearest covered side or corner.
                    let mut d = 1.0f32;
                    for (b, q) in [(1, v), (2, 1.0 - u), (4, 1.0 - v), (8, u)] {
                        if on(b) {
                            d = d.min(q);
                        }
                    }
                    for (b, q, r) in [
                        (16, u, v),
                        (32, 1.0 - u, v),
                        (64, 1.0 - u, 1.0 - v),
                        (128, u, 1.0 - v),
                    ] {
                        if on(b) {
                            d = d.min((q * q + r * r).sqrt());
                        }
                    }
                    let t = if c == 15 {
                        0.0
                    } else {
                        (d / 0.62).clamp(0.0, 1.0)
                    };
                    let t = t * t * (3.0 - 2.0 * t);
                    let v = if fog { 76.0 + 51.0 * t } else { 127.0 * t };
                    let v = (v as u8).min(127);
                    // Index 0 is a hole in the file, so black is 1.
                    p.set(x, y, if v == 127 && !fog { 254 } else { v.max(1) });
                }
            }
            p
        })
        .collect();
    sprite::shp(&frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_fmt::tmp::Tmp;

    #[test]
    fn tile_lit_pair_produces_exact_1x_and_aligned_2x_tmp() {
        let th = Theater::Temperate;
        let paint = |u: f32, v: f32| th.ground(Ground::Clear, u, v, 0);
        // Flat tile (no extra image) and raised ramp tile (with extra image).
        for shape in [0usize, 1] {
            let (lo, hi) = tile_lit_pair(shape, 0, None, &paint, 2);
            let solo = tile_lit_pair(shape, 0, None, &paint, 1).0;
            assert_eq!(
                lo, solo,
                "1x tile output changed when generating 2x pair (shape {shape})"
            );
            let hi = hi.expect("expected 2x TMP output");
            let t1 = Tmp::parse(&lo).unwrap();
            let t2 = Tmp::parse(&hi).unwrap();
            assert_eq!((t1.tile_width, t1.tile_height), (60, 30));
            assert_eq!((t2.tile_width, t2.tile_height), (120, 60));
            assert_eq!(t1.tiles.len(), t2.tiles.len());
            let c1 = t1.tiles[0].as_ref().unwrap();
            let c2 = t2.tiles[0].as_ref().unwrap();
            assert_eq!(c1.extra_width > 0, c2.extra_width > 0);
            assert_eq!(c2.extra_width, c1.extra_width * 2);
            assert_eq!(c2.extra_height, c1.extra_height * 2);
        }
    }
}
