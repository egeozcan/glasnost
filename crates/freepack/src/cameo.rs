//! The sidebar icons: small film posters of every unit, building and power.
//!
//! In the field a unit is a miniature seen from above. Here it is the star:
//! a perspective camera close to the ground, a warm key light and a cool rim,
//! mirrored skies in the metal, weather and explosions behind. The pictures
//! are traced in linear light, developed like film, and reduced to a palette
//! of their own that is fitted to all of them together.

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

use glasnost_fmt::image::{Palette, Rgb8};
use glasnost_fmt::pal::Palette6;

use crate::buildings::{Civil, HAZARD, HOUSE, ORE, Role, Style, crystals, limb, ring};
use crate::font::{tiny, tiny_width};
use crate::palette::Rgb;
use crate::portrait::{self, Flesh};
use crate::rules::{self, SIDES};
use crate::solid::{Mat, Model, Pattern, Picture, V, glow, mat, noise, smooth, soft};
use crate::units;

/// The size of an icon.
pub const W: i32 = 60;
/// The height of an icon.
pub const H: i32 = 48;
/// Rays per pixel along each side.
const RAYS: i32 = 4;

/// The sky behind a subject.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sky {
    /// Low sun under burning clouds.
    Dusk,
    /// Overcast with factory smoke, a fire far off.
    Soot,
    /// A cold front with lightning in it.
    Storm,
    /// Pale gold over cold blue.
    Dawn,
    /// Fire on the horizon and black smoke.
    Inferno,
    /// Searchlights in the dark.
    Night,
    /// High sun over a field of cloud.
    High,
    /// Green murk with a pale disc in it.
    Murk,
    /// Copper light through poisoned cloud.
    Verdigris,
    /// Inside a foundry: tall windows, girders and shafts of dusty light.
    Forge,
    /// Inside a hangar: ribs of light that run off into the distance.
    Hangar,
    /// Inside a vault: pointed windows of green glass between pipes.
    Vault,
}

/// What the subject stands on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Floor {
    /// Churned earth.
    Earth,
    /// Wet concrete.
    Deck,
    /// The sea.
    Water,
    /// Nothing: it flies, or the frame ends above it.
    None,
}

/// What stands along the horizon.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Skyline {
    None,
    Works,
    Towers,
    Spires,
    Ruins,
    /// Bare ridges.
    Hills,
    /// Ridges under columns of smoke.
    Smoke,
}

/// The light and weather of a picture.
#[derive(Clone, Copy, Debug)]
struct Air {
    zenith: Rgb,
    horizon: Rgb,
    /// Lit and shaded cloud.
    cloud: [Rgb; 2],
    /// How much of the sky the clouds cover.
    cover: f32,
    sun: Rgb,
    /// Where the sun stands: to the side of the view and above the horizon.
    at: (f32, f32),
    key: Rgb,
    rim: Rgb,
    ground: Rgb,
    /// How strongly rays spread from the sun, as on a poster.
    rays: f32,
}

impl Sky {
    fn air(self) -> Air {
        match self {
            Sky::Dusk => Air {
                zenith: [0.025, 0.035, 0.100],
                horizon: [0.620, 0.220, 0.045],
                cloud: [[0.800, 0.300, 0.090], [0.055, 0.030, 0.055]],
                cover: 0.74,
                sun: [1.500, 0.750, 0.220],
                at: (0.30, 0.10),
                key: [1.750, 1.360, 0.980],
                rim: [0.400, 0.700, 1.350],
                ground: [0.095, 0.075, 0.060],
                rays: 0.30,
            },
            Sky::Soot => Air {
                zenith: [0.022, 0.028, 0.038],
                horizon: [0.340, 0.190, 0.100],
                cloud: [[0.260, 0.220, 0.200], [0.020, 0.020, 0.024]],
                cover: 0.80,
                sun: [0.600, 0.280, 0.090],
                at: (-0.20, 0.05),
                key: [1.750, 1.500, 1.200],
                rim: [0.550, 0.800, 1.150],
                ground: [0.080, 0.070, 0.062],
                rays: 0.00,
            },
            Sky::Storm => Air {
                zenith: [0.008, 0.018, 0.040],
                horizon: [0.130, 0.220, 0.300],
                cloud: [[0.240, 0.340, 0.420], [0.012, 0.022, 0.042]],
                cover: 0.76,
                sun: [0.220, 0.340, 0.460],
                at: (-0.35, 0.22),
                key: [1.750, 1.620, 1.420],
                rim: [0.300, 0.850, 1.450],
                ground: [0.062, 0.070, 0.080],
                rays: 0.00,
            },
            Sky::Dawn => Air {
                zenith: [0.012, 0.050, 0.170],
                horizon: [0.500, 0.340, 0.200],
                cloud: [[0.620, 0.480, 0.340], [0.040, 0.075, 0.150]],
                cover: 0.52,
                sun: [1.300, 0.950, 0.500],
                at: (-0.32, 0.12),
                key: [1.800, 1.550, 1.180],
                rim: [0.350, 0.800, 1.450],
                ground: [0.080, 0.082, 0.088],
                rays: 0.32,
            },
            Sky::Inferno => Air {
                zenith: [0.016, 0.009, 0.010],
                horizon: [0.520, 0.115, 0.018],
                cloud: [[0.270, 0.085, 0.025], [0.012, 0.009, 0.010]],
                cover: 0.80,
                sun: [0.800, 0.280, 0.050],
                at: (0.12, 0.05),
                key: [1.750, 1.350, 0.950],
                rim: [1.350, 0.500, 0.130],
                ground: [0.075, 0.052, 0.040],
                rays: 0.00,
            },
            Sky::Night => Air {
                zenith: [0.004, 0.009, 0.030],
                horizon: [0.040, 0.090, 0.190],
                cloud: [[0.060, 0.115, 0.200], [0.006, 0.011, 0.028]],
                cover: 0.58,
                sun: [0.000, 0.000, 0.000],
                at: (0.50, 0.40),
                key: [1.700, 1.520, 1.250],
                rim: [0.280, 0.720, 1.600],
                ground: [0.048, 0.056, 0.070],
                rays: 0.00,
            },
            Sky::High => Air {
                zenith: [0.006, 0.045, 0.200],
                horizon: [0.150, 0.290, 0.460],
                cloud: [[0.800, 0.760, 0.700], [0.080, 0.130, 0.220]],
                cover: 0.46,
                sun: [1.100, 0.950, 0.680],
                at: (-0.45, 0.40),
                key: [1.950, 1.780, 1.450],
                rim: [0.400, 0.720, 1.250],
                ground: [0.100, 0.100, 0.090],
                rays: 0.12,
            },
            Sky::Murk => Air {
                zenith: [0.005, 0.012, 0.022],
                horizon: [0.085, 0.140, 0.120],
                cloud: [[0.120, 0.180, 0.150], [0.005, 0.016, 0.016]],
                cover: 0.66,
                sun: [0.340, 0.460, 0.220],
                at: (0.30, 0.34),
                key: [1.750, 1.420, 1.020],
                rim: [0.300, 1.050, 0.620],
                ground: [0.058, 0.062, 0.048],
                rays: 0.16,
            },
            Sky::Verdigris => Air {
                zenith: [0.007, 0.026, 0.036],
                horizon: [0.420, 0.235, 0.070],
                cloud: [[0.400, 0.270, 0.115], [0.014, 0.036, 0.038]],
                cover: 0.66,
                sun: [1.000, 0.620, 0.200],
                at: (-0.30, 0.10),
                key: [1.800, 1.420, 0.980],
                rim: [0.280, 0.950, 0.720],
                ground: [0.072, 0.066, 0.050],
                rays: 0.34,
            },
            Sky::Forge => Air {
                zenith: [0.020, 0.012, 0.010],
                horizon: [0.230, 0.090, 0.030],
                cloud: [[0.200, 0.120, 0.070], [0.014, 0.010, 0.010]],
                cover: 0.0,
                sun: [0.300, 0.110, 0.025],
                at: (0.10, -0.10),
                key: [1.800, 1.420, 1.000],
                rim: [1.500, 0.620, 0.160],
                ground: [0.075, 0.055, 0.042],
                rays: 0.00,
            },
            Sky::Hangar => Air {
                zenith: [0.008, 0.018, 0.040],
                horizon: [0.060, 0.150, 0.240],
                cloud: [[0.100, 0.180, 0.260], [0.006, 0.014, 0.030]],
                cover: 0.0,
                sun: [0.120, 0.300, 0.420],
                at: (0.05, 0.02),
                key: [1.800, 1.600, 1.320],
                rim: [0.300, 0.850, 1.500],
                ground: [0.052, 0.062, 0.078],
                rays: 0.00,
            },
            Sky::Vault => Air {
                zenith: [0.008, 0.018, 0.014],
                horizon: [0.070, 0.110, 0.050],
                cloud: [[0.100, 0.160, 0.080], [0.006, 0.014, 0.010]],
                cover: 0.0,
                sun: [0.120, 0.200, 0.060],
                at: (0.00, 0.05),
                key: [1.800, 1.400, 0.960],
                rim: [0.420, 1.200, 0.420],
                ground: [0.055, 0.060, 0.044],
                rays: 0.00,
            },
        }
    }
}

/// A fireball in the picture: its middle, radius and age from 0 (white hot)
/// to 1 (black smoke).
type Blast = (f32, f32, f32, f32);

/// Scenes are framed around a point of interest, vehicles by silhouette,
/// and portraits at a fixed distance from the eyes, even under a mask.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Framing {
    Scene,
    Vehicle,
    Portrait,
}

/// How a picture is staged.
#[derive(Clone, Debug)]
struct Shot {
    sky: Sky,
    floor: Floor,
    skyline: Skyline,
    /// A great work in the distance: which, where across the frame, how big.
    mark: Option<(i32, f32, f32)>,
    /// The camera's bearing from straight ahead of the subject, and its
    /// height over the subject's middle, as angles.
    bearing: f32,
    height: f32,
    /// How far the camera is tilted sideways.
    roll: f32,
    /// How far the subject outgrows the frame; 1 just fits.
    tight: f32,
    /// How far the camera stands off, in spans: the nearer, the more the
    /// subject towers.
    off: f32,
    /// The box that the frame is fitted to, if not the whole subject.
    focus: Option<(V, V)>,
    /// Behind the subject.
    blasts: Vec<Blast>,
    /// In front of it: a glow at a muzzle or a fire below the frame.
    flares: Vec<(f32, f32, f32, Rgb)>,
    /// The owner's paint in this picture.
    paint: Rgb,
    /// Smoke or dust that rises from the lower edge.
    dust: f32,
    /// Lightning, by the number of the bolt; 0 is none.
    bolt: i32,
    seed: i32,
    framing: Framing,
    /// What fills the upper corners of the picture.
    place: Place,
}

/// A place that a picture is set in, told by a few bold shapes that are
/// still there at the size of a stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Only weather.
    Open,
    /// Towers gone black before their own fire.
    Burning,
    /// Searchlights, and bombers in them.
    Raid,
    /// Snow peaks with the sun on one flank.
    Alps,
    /// A great moon between torn clouds.
    Moon,
    /// Barrage balloons on their cables.
    Balloons,
    /// Cranes along a quay.
    Quay,
    /// Red buttes in evening light.
    Mesa,
}

/// The bold paint that stands for the owner's colour in a side's pictures.
fn paint(style: Style) -> Rgb {
    match style {
        Style::Meridian => [0.012, 0.095, 0.48],
        Style::Kiln => [0.50, 0.018, 0.012],
        Style::Choir => [0.250, 0.085, 0.028],
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}
fn plus(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + b[i] * k)
}
fn by(a: Rgb, b: Rgb) -> Rgb {
    [0, 1, 2].map(|i| a[i] * b[i])
}
fn scaled(a: Rgb, k: f32) -> Rgb {
    a.map(|v| v * k)
}
fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Noise of several sizes, from 0 to 1.
fn fbm(x: f32, y: f32, seed: i32) -> f32 {
    let (mut sum, mut k, mut f) = (0.0, 0.5, 1.0);
    for i in 0..5 {
        sum += k * smooth(x * f + 61.0 * i as f32, y * f + 17.0 * i as f32, seed + i);
        k *= 0.5;
        f *= 2.07;
    }
    sum / 0.96875
}

/// The colour of fire and its smoke at heat `t`: 1 white hot, 0 black.
fn heat(t: f32) -> Rgb {
    const K: [Rgb; 6] = [
        [0.012, 0.010, 0.010],
        [0.060, 0.030, 0.022],
        [0.60, 0.075, 0.010],
        [2.0, 0.52, 0.045],
        [3.4, 1.75, 0.30],
        [4.6, 4.0, 2.4],
    ];
    let t = t.clamp(0.0, 0.9999) * 5.0;
    let i = t as usize;
    mix(K[i], K[i + 1], t.fract())
}

/// The sky seen `az` to the right of the view and `el` above the horizon.
/// `sharp` adds what a mirror need not show.
fn sky(air: &Air, shot: &Shot, az: f32, el: f32, sharp: bool) -> Rgb {
    if sharp && matches!(shot.sky, Sky::Forge | Sky::Hangar | Sky::Vault) {
        return hall(air, shot, az, el);
    }
    let up = el.max(0.0);
    let mut c = mix(air.horizon, air.zenith, (up / 0.62).powf(0.55));
    let (dx, dy) = (az - air.at.0, el - air.at.1);
    let away = (dx * dx + dy * dy).sqrt();
    if sharp {
        // Heaped clouds: folds of noise, lit on the side of the sun and
        // dark below, in banks that thin out overhead.
        let d = |x: f32, y: f32| {
            let warp = 0.5 * fbm(x * 0.8 + 9.0, y * 0.8 + 4.0, shot.seed + 40);
            let n = fbm(x + warp, y + 30.0, shot.seed + 50);
            let fold =
                1.0 - (2.0 * smooth(x * 2.6 + 70.0, y * 2.6 + 70.0, shot.seed + 57) - 1.0).abs();
            0.80 * n + 0.20 * fold
        };
        let (x, y) = (az * 3.4 + 20.0, el * 6.2 + 20.0);
        let here = d(x, y);
        let (tx, ty) = (dx / (away + 0.05), dy / (away + 0.05));
        let toward = d(x - 0.20 * tx, y - 0.26 * ty + 0.05);
        let lit = (0.40 + 5.5 * (here - toward) + 0.6 * (-away * 2.0).exp()).clamp(0.0, 1.0);
        let edge = 0.86 - 0.52 * air.cover + 0.16 * step(0.10, 0.60, up);
        let thick = step(edge - 0.10, edge + 0.06, here);
        c = mix(c, mix(air.cloud[1], air.cloud[0], lit), thick);
        if air.rays > 0.0 {
            let a = dy.atan2(dx) * 7.0;
            let beam = step(0.35, 0.65, 0.5 + 0.5 * (a * 2.0).sin());
            c = scaled(
                c,
                1.0 + air.rays * (beam - 0.45) * (1.0 - (-away * 7.0).exp()),
            );
        }
        if shot.sky == Sky::Night {
            // Searchlights cross behind the subject.
            for (x0, lean) in [(-0.42, 0.55), (0.10, -0.62), (0.52, -0.25)] {
                let off = (az - x0 - lean * (el + 0.05)).abs();
                let w = 0.018 + 0.09 * up;
                if el > -0.02 {
                    let k = (1.0 - off / w).max(0.0) * (0.9 - 0.9 * up).max(0.0);
                    c = plus(c, [0.55, 0.85, 1.25], k * 0.8);
                }
            }
        }
        if shot.sky == Sky::Murk {
            // A pale disc.
            let disc = 1.0 - step(0.115, 0.130, away);
            let face = 0.35 + 0.65 * fbm(dx * 22.0 + 30.0, dy * 22.0 + 30.0, 77);
            c = mix(c, [0.55, 0.62, 0.36], disc * 0.8 * face);
        }
    }
    c = plus(c, air.sun, (-away * 9.0).exp() + 0.28 * (-away * 3.0).exp());
    c
}

/// The inside of a hall, seen from its floor.
fn hall(air: &Air, shot: &Shot, az: f32, el: f32) -> Rgb {
    let base = mix(air.horizon, air.zenith, (el.max(0.0) / 0.5).powf(0.6));
    let grit = 0.75 + 0.5 * fbm(az * 14.0 + 40.0, el * 14.0 + 40.0, shot.seed);
    let mut c = scaled(base, grit);
    match shot.sky {
        Sky::Hangar => {
            // Ribs of the roof with their lamps, one behind another, about
            // the bright mouth of the hall.
            let (x, y) = (az - 0.10, (el - 0.02) * 1.15);
            let d = x.hypot(y);
            let mouth = 1.0 - step(0.095, 0.110, d);
            for i in 0..5 {
                let r = 0.13 * 1.50f32.powi(i);
                let w = 0.10 * r;
                let k = 1.0 - ((d - r).abs() / w).min(1.0);
                c = mix(
                    c,
                    scaled(air.horizon, 1.6 - 0.2 * i as f32),
                    step(0.0, 0.5, k) * 0.8,
                );
                let turn = (y.atan2(x) / 0.26 + 0.5 * (i % 2) as f32).rem_euclid(1.0);
                if (0.32..0.68).contains(&turn) {
                    c = plus(c, [0.55, 1.05, 1.35], step(0.45, 0.8, k));
                }
            }
            c = plus(c, [0.35, 0.75, 1.0], (-d * 7.0).exp() * 0.9);
            mix(c, [0.75, 1.15, 1.30], mouth)
        }
        _ => {
            let forge = shot.sky == Sky::Forge;
            // Tall windows between piers.
            let w = if forge { 0.42 } else { 0.33 };
            let x = ((az + 0.07) / w).rem_euclid(1.0) - 0.5;
            let half = 0.31;
            let t = (x.abs() / half).min(1.0);
            let arch = if forge {
                0.30 + 0.07 * (1.0 - t * t).sqrt()
            } else {
                0.24 + 0.17 * (1.0 - t).powf(0.7)
            };
            let glass = if forge {
                [1.55, 0.80, 0.24]
            } else {
                [0.42, 0.85, 0.20]
            };
            if t < 1.0 && (-0.04..arch).contains(&el) {
                let (n, m) = if forge { (3.0, 0.075) } else { (2.0, 0.11) };
                let bar = |v: f32| (v - v.round()).abs() < 0.10;
                let lead = bar((x / half + 1.0) * n / 2.0) || bar((el + 0.04) / m);
                let pane = noise(
                    ((x / half + 1.0) * n / 2.0) as i32 + 9 * (az / w) as i32,
                    ((el + 0.04) / m) as i32,
                    shot.seed + 5,
                );
                let k = if pane > 0.88 {
                    0.12
                } else {
                    0.45 + 0.55 * pane
                };
                let k = k * (0.75 + 0.8 * fbm(az * 9.0 + 9.0, el * 9.0 + 9.0, 31));
                c = if lead {
                    scaled(glass, 0.05)
                } else {
                    scaled(glass, k)
                };
            } else if t > 1.12 {
                // Piers, or a rank of pipes, with an edge of light.
                let p = ((x.abs() - half * 1.12) / (0.5 - half * 1.12)).min(1.0);
                let round = if forge { p } else { (p * 2.0).fract() };
                c = plus(
                    scaled(c, 0.55),
                    glass,
                    0.16 * (1.0 - (round * 3.0 - 0.6).abs()).max(0.0),
                );
            }
            // Light falls from the windows in slanting shafts.
            let s = (az + 0.8 * el + 0.07) / w;
            let s = (s.rem_euclid(1.0) - 0.5).abs();
            let shaft = (1.0 - step(0.14, 0.36, s)) * step(0.55, 0.0, el);
            c = plus(c, glass, 0.13 * shaft * grit);
            if forge {
                // A girder with its braces crosses the hall overhead.
                let (y, k) = (el - 0.385 - 0.10 * az, 0.050);
                let brace = ((az / 0.11).rem_euclid(1.0) * 2.0 - 1.0).abs();
                let on = (y.abs() - k).abs() < 0.013
                    || (y.abs() < k && ((y / k + 1.0) / 2.0 - brace).abs() < 0.17);
                if on {
                    c = plus([0.010, 0.008, 0.008], glass, if y > k { 0.10 } else { 0.0 });
                }
                // Sparks.
                let (i, j) = ((az * 85.0).floor() as i32, (el * 85.0).floor() as i32);
                if noise(i, j, shot.seed + 6) > 0.991 {
                    c = plus(c, [2.4, 1.0, 0.20], 1.0);
                }
            }
            c
        }
    }
}

/// How high the skyline stands at a bearing.
fn skyline(kind: Skyline, az: f32, seed: i32) -> f32 {
    let column = |w: f32, k: i32| {
        let i = (az / w).floor() as i32;
        (noise(i, k, seed), (az / w).rem_euclid(1.0))
    };
    match kind {
        Skyline::None => -1.0,
        Skyline::Works => {
            let (a, x) = column(0.115, 1);
            let hall = 0.03 + 0.05 * a + 0.025 * (x * 3.0).rem_euclid(1.0);
            let (b, y) = column(0.075, 2);
            let stack = if b > 0.45 && (0.30..0.56 + 0.1 * a).contains(&y) {
                0.10 + 0.20 * b
            } else {
                0.0
            };
            hall.max(stack)
        }
        Skyline::Towers => {
            let (a, x) = column(0.062, 3);
            let (b, y) = column(0.028, 4);
            let t = if (0.08..0.92).contains(&x) {
                0.05 + 0.21 * a * a
            } else {
                0.02
            };
            let mast = if (0.42..0.58).contains(&y) {
                t + 0.05 * b
            } else {
                0.0
            };
            t.max(mast)
        }
        Skyline::Spires => {
            let (a, x) = column(0.13, 5);
            let k = 1.0 - (x - 0.5).abs() * 2.0;
            let (b, y) = column(0.052, 6);
            let j = 1.0 - (y - 0.5).abs() * 2.0;
            (0.04 + 0.30 * a * k.powf(2.2)).max(0.02 + 0.12 * b * j.powf(0.5))
        }
        Skyline::Hills | Skyline::Smoke => {
            0.02 + 0.22 * (fbm(az * 2.2 + 30.0, 3.0, seed + 9) - 0.25).max(0.0)
        }
        Skyline::Ruins => {
            let (a, x) = column(0.085, 7);
            let bite = 0.05 * smooth(az * 60.0 + 400.0, 3.0, seed + 8);
            if (0.10..0.86).contains(&x) {
                0.03 + 0.17 * a - bite
            } else {
                0.018 + 0.3 * bite
            }
        }
    }
}

/// The skin of a machine: seams between plates, their bevels, rows of rivets
/// and streaks of rust under them. `u` is about a pixel of the picture. Gives
/// the tilted normal and a brightness.
fn plates(p: V, n: V, u: f32) -> (V, f32) {
    let s = 9.5 * u;
    let (x, y, a, b) = if n.2.abs() > 0.72 {
        (p.0, p.1, V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0))
    } else {
        let a = V(-n.1, n.0, 0.0).unit();
        (p.dot(a), p.2, a, V(0.0, 0.0, 1.0))
    };
    let row = (y / s).floor();
    let wide = x + 0.5 * s * row;
    let own = noise((wide / s).floor() as i32 + 40, row as i32 + 40, 15);
    let (x, y) = (wide.rem_euclid(s), y.rem_euclid(s));
    let (dx, dy) = (x.min(s - x), y.min(s - y));
    let near = dx.min(dy);
    if near < 0.30 * u {
        return (n, 0.34);
    }
    // Plates curve away at their rims.
    let k = 0.60 * (1.0 - ((near - 0.30 * u) / (1.1 * u)).min(1.0));
    let tilt = if dx < dy {
        a.times(if x < s / 2.0 { -k } else { k })
    } else {
        b.times(if y < s / 2.0 { -k } else { k })
    };
    let bolt = |w: f32| (w.rem_euclid(s / 3.0) - s / 6.0).abs();
    let in_ = 1.5 * u;
    let (r, side) = if dx < dy {
        ((dx - in_).hypot(bolt(y)), dx - in_)
    } else {
        ((dy - in_).hypot(bolt(x)), dy - in_)
    };
    if own > 0.35 && r < 0.48 * u {
        return ((n + b.times(-side / u)).unit(), 1.6);
    }
    // Water runs down from the upper seam and leaves its mark.
    let drip = smooth(wide / (0.8 * u) + 200.0, 7.5, 16);
    let run = (drip - 0.62).max(0.0) * 0.7 * (y / s) * f32::from(u8::from(n.2.abs() < 0.72));
    // Here and there the paint is scratched to the metal.
    let scar = smooth(wide / (2.2 * u) + 90.0, y / (0.7 * u) + 90.0, 17);
    let scar = if scar > 0.86 { 1.45 } else { 1.0 };
    ((n + tilt).unit(), (0.80 + 0.36 * own) * (1.0 - run) * scar)
}

/// The great works that stand behind a side's subjects, three to a side.
/// `x` runs from the middle of the thing to the right, `y` from 0 at its foot
/// to about 1.
fn landmark(kind: i32, x: f32, y: f32) -> bool {
    let far = |a: f32, b: f32| (x - a).hypot(y - b);
    if y < 0.0 {
        return false;
    }
    match kind {
        // A mast that carries a ring about a ball.
        0 => {
            x.abs() < 0.045 + 0.16 * (0.22 - y).max(0.0) && y < 0.60
                || (far(0.0, 0.78) - 0.205).abs() < 0.045
                || far(0.0, 0.78) < 0.085
                || x.abs() < 0.25 && y < 0.07
        }
        // A great dome with an aerial, a small one leaning on it.
        1 => {
            far(0.0, 0.10) < 0.42 && y > 0.10
                || x.abs() < 0.46 && y < 0.12
                || x.abs() < 0.018 && y < 0.82
                || (y - 0.66).abs() < 0.016 && x.abs() < 0.09
                || far(0.46, 0.05) < 0.17
        }
        // A dish on a lattice.
        2 => {
            let (u, v) = (0.8 * x + 0.6 * (y - 0.72), 0.8 * (y - 0.72) - 0.6 * x);
            let leg = 0.17 * (1.0 - y / 0.75);
            (u / 0.36).powi(2) + (v / 0.10).powi(2) < 1.0
                || u.abs() < 0.02 && (0.0..0.24).contains(&v)
                || y < 0.66
                    && ((x.abs() - leg).abs() < 0.026 || (y * 7.0).fract() < 0.18 && x.abs() < leg)
        }
        // Three stacks behind a saw-toothed hall.
        3 => {
            let stack = [(-0.20, 0.72), (0.02, 0.98), (0.24, 0.60)]
                .iter()
                .any(|&(c, h)| {
                    let w = 0.060 - 0.020 * y + if y > h - 0.07 { 0.018 } else { 0.0 };
                    (x - c).abs() < w && y < h
                });
            stack || x.abs() < 0.44 && y < 0.15 + 0.10 * (x * 4.5 + 9.0).fract()
        }
        // A gantry crane with its load.
        4 => {
            (x + 0.16).abs() < 0.040 && y < 0.92
                || (y - 0.78).abs() < 0.030 && (-0.40..0.46).contains(&x)
                || (y - 0.92 + 0.42 * (x + 0.16).abs()).abs() < 0.014 && y > 0.78
                || (x - 0.34).abs() < 0.011 && (0.48..0.78).contains(&y)
                || (x - 0.34).abs() < 0.09 && (0.36..0.49).contains(&y)
                || (x + 0.34).abs() < 0.07 && (0.64..0.78).contains(&y)
                || (x + 0.16).abs() < 0.13 && y < 0.08
        }
        // A blast furnace and its downcomer.
        5 => {
            x.abs() < 0.20 - 0.13 * y && y < 0.78
                || x.abs() < 0.13 && (0.74..0.84).contains(&y)
                || (y - 0.86 + 0.95 * (x - 0.08)).abs() < 0.045 && (0.08..0.48).contains(&x)
                || (x - 0.44).abs() < 0.075 && y < 0.52
                || (x + 0.34).abs() < 0.045 && y < 0.66
        }
        // A rank of organ pipes.
        6 => {
            let i = (x / 0.115).round();
            let h = 0.98 - 0.13 * i.abs();
            i.abs() < 3.5 && ((x / 0.115 - i).abs() < 0.36 && y < h || y < 0.14)
        }
        // A copper dome like an onion, with a spike.
        7 => {
            let w = if y < 0.30 {
                0.20
            } else if y < 0.72 {
                0.20 + 0.11 * ((y - 0.30) / 0.42 * PI).sin() - 0.20 * ((y - 0.30) / 0.42).powi(3)
            } else {
                0.022
            };
            x.abs() < w && y < 0.98
                || (x.abs() - 0.38).abs() < 0.05 && y < 0.40
                || (x.abs() - 0.38).abs() < 0.012 && y < 0.56
        }
        // A vat striding on three legs.
        _ => {
            let leg = |a: f32, b: f32| {
                let knee = if y > 0.38 {
                    a + (b - a) * (0.62 - y) / 0.24
                } else {
                    b
                };
                (x - knee).abs() < 0.024 && y < 0.62
            };
            (x / 0.27).powi(2) + ((y - 0.72) / 0.15).powi(2) < 1.0
                || x.abs() < 0.07 && (0.72..0.95).contains(&y)
                || leg(-0.16, -0.36)
                || leg(0.0, 0.07)
                || leg(0.16, 0.38)
        }
    }
}

/// Everything behind the subject, seen at an angle and a place in the frame.
fn backdrop(air: &Air, shot: &Shot, az: f32, el: f32, u: f32, v: f32) -> Rgb {
    let mut c = sky(air, shot, az, el, true);
    let (x, y) = (u - 0.62, v - 0.42);
    c = scaled(c, 1.0 - 0.38 * (-(x * x + y * y) * 9.0).exp());
    if shot.bolt > 0 {
        c = plus(c, [1.0, 1.5, 2.2], lightning(shot.bolt, u, v));
    }
    c = scenery(c, air, shot, u, v);
    if let Some((kind, x0, size)) = shot.mark {
        // Smoke leans from its stacks, and it stands in the haze of its
        // distance with the last light along one flank.
        let turn = shot.roll * 0.8;
        let (a, b) = (u - x0, 0.74 - v);
        let (x, y) = ((a + b * turn) / size, (b - a * turn) / size);
        if matches!(kind, 3 | 5) && y > 0.55 {
            let rise = y - if kind == 3 { 0.98 } else { 0.70 };
            let foot = if kind == 3 { 0.02 } else { -0.34 };
            let d = (x - foot - 0.75 * rise.max(0.0)).abs() / (0.05 + 0.32 * rise.max(0.0));
            let puff = fbm(u * 11.0 + 40.0, v * 11.0 + 40.0, shot.seed + 65);
            let k = (1.0 - step(0.70, 1.15, d + 1.4 * (0.5 - puff))) * step(-0.02, 0.05, rise);
            c = mix(
                c,
                scaled(plus(air.cloud[1], air.horizon, 0.22), 0.5 + 1.1 * puff),
                0.92 * k,
            );
        }
        if el > -0.01 && landmark(kind, x, y) {
            let dark = scaled(mix(air.zenith, air.ground, 0.4), 0.55);
            let body = mix(dark, air.horizon, 0.04 + 0.12 * (1.0 - y).clamp(0.0, 1.0));
            let side = if air.at.0 > 0.0 { 0.05 } else { -0.05 };
            let open = !landmark(kind, x + side, y + 0.02);
            c = if open {
                plus(body, mix(air.horizon, air.sun, 0.4), 0.55)
            } else {
                body
            };
        }
    }
    for &b in shot.blasts.iter() {
        c = burst(c, b, u, v, shot.seed);
    }
    if shot.skyline == Skyline::Smoke {
        // Three columns lean with the wind and swell as they rise.
        for i in 0..3 {
            let q = |k: i32| noise(shot.seed, k + 7 * i, 61);
            let x0 = -0.55 + 0.5 * i as f32 + 0.25 * q(1);
            let lean = (0.35 + 0.3 * q(2)) * el.max(0.0).powf(1.3);
            let wide = 0.025 + (0.14 + 0.10 * q(3)) * el.max(0.0);
            let puff = fbm(az * 9.0 + 40.0, el * 9.0 + 40.0, shot.seed + 65 + i);
            let d = (az - x0 - lean).abs() / wide + 1.5 * (0.5 - puff);
            let k = (1.0 - step(0.75, 1.10, d)) * step(-0.01, 0.02, el);
            let glow = (-el.max(0.0) * 9.0).exp();
            let tone = plus(
                scaled(air.cloud[1], 0.8 + 1.6 * puff),
                [0.9, 0.30, 0.05],
                glow * puff,
            );
            c = mix(c, tone, 0.9 * k);
        }
    }
    for (kind, k, veil) in [(shot.skyline, 1.0, 0.45), (shot.skyline, 0.62, 0.16)] {
        let seed = shot.seed + (k * 100.0) as i32;
        if el < k * skyline(kind, az + k, seed) {
            let dark = scaled(mix(air.zenith, air.ground, 0.5), 0.5);
            c = mix(
                dark,
                scaled(air.horizon, 0.8),
                veil * (1.0 - 2.0 * el.max(0.0)),
            );
            let (i, j) = ((az * 190.0).floor(), (el * 150.0).floor());
            if kind == Skyline::Towers && noise(i as i32, j as i32, seed + 3) > 0.975 {
                c = plus(c, [0.9, 0.55, 0.20], 0.35);
            }
        }
    }
    c
}

/// The place of the picture, laid over the sky `c`. `u` runs from 0 to 1.25
/// across the frame and `v` from 0 at its top to 1.
fn scenery(c: Rgb, air: &Air, shot: &Shot, u: f32, v: f32) -> Rgb {
    let own = |k: i32| noise(shot.seed, k, 120);
    let night = scaled(mix(air.zenith, air.ground, 0.4), 0.30);
    // Which way the subject leaves the sky open.
    let flip = shot.bearing > 0.0;
    let x = if flip { u } else { 1.25 - u };
    match shot.place {
        Place::Open => c,
        Place::Burning => {
            let fire = step(0.05, 0.80, v);
            let roll = fbm(u * 5.0 + 9.0, v * 5.0 + 20.0, shot.seed + 3);
            let mut c = mix(
                scaled(c, 0.45),
                [2.6, 0.62, 0.06],
                fire * (0.35 + 0.9 * roll),
            );
            for (w, far, k) in [(0.17, 0.55, 3), (0.24, 0.0, 4)] {
                let i = ((u + 0.1 * own(k)) / w).floor();
                let f = ((u + 0.1 * own(k)) / w).fract();
                let h = 0.12 + 0.30 * noise(i as i32, k, shot.seed) + 0.16 * far;
                // Broken crowns, a floor or two gone.
                let bite = 0.10 * (noise((u / 0.045).floor() as i32, k, shot.seed) - 0.3).max(0.0);
                if (0.06..0.90).contains(&f) && v > h + bite {
                    c = mix([0.012, 0.010, 0.016], [0.75, 0.16, 0.02], 0.55 * far);
                    let (a, b) = ((u / 0.038).floor() as i32, (v / 0.052).floor() as i32);
                    if noise(a, b, shot.seed + k) > 0.80 && (v / 0.052).fract() < 0.6 {
                        c = [2.2, 0.80, 0.10];
                    }
                }
            }
            c
        }
        Place::Raid => {
            let mut c = scaled(c, 0.55);
            for (x0, lean, k) in [(0.10, 0.62, 1.0), (0.62, -0.42, 0.8), (1.12, -0.10, 0.9)] {
                let up = 0.95 - v;
                let d = (u - x0 - lean * up).abs() / (0.018 + 0.085 * up);
                c = plus(c, [0.75, 1.0, 1.25], 0.75 * k * (1.0 - step(0.55, 1.0, d)));
            }
            // Bombers go over in echelon.
            for i in 0..3 {
                let at = (0.86 - 0.20 * i as f32, 0.10 + 0.085 * i as f32);
                let (a, b) = ((x - at.0) / 0.095, (v - at.1) / 0.095);
                let wing = (b - 0.42 * a.abs()).abs() < 0.13 && a.abs() < 1.0;
                let body = a.abs() < 0.11 && (-0.42..0.95).contains(&b);
                let tail = (b - 0.86).abs() < 0.09 && a.abs() < 0.36;
                if wing || body || tail {
                    c = [0.008, 0.010, 0.016];
                }
            }
            c
        }
        Place::Alps => {
            let mut c = c;
            for (k, foot, tall) in [(1, 0.46, 0.40), (2, 0.66, 0.46)] {
                for i in 0..3 {
                    let q = |n: i32| noise(i, n + 10 * k, shot.seed);
                    let mid = 0.08 + 0.52 * i as f32 + 0.26 * (q(1) - 0.5) + 0.2 * (k - 1) as f32;
                    let top = foot - tall * (0.65 + 0.35 * q(2));
                    let slope = 0.95 + 0.5 * q(3);
                    let rough = 0.05 * (fbm(u * 16.0, v * 16.0, shot.seed + i) - 0.5);
                    let edge = top + slope * (u - mid).abs() + rough;
                    if v > edge {
                        // The ridge winds down; one flank has the sun.
                        let ridge = mid + 0.10 * (smooth(v * 13.0, i as f32, 121) - 0.5);
                        let lit = (u > ridge) == (air.at.0 > 0.0);
                        let rock = fbm(u * 21.0, v * 12.0, shot.seed + 7) > 0.56 + 0.3 * (edge - v);
                        let snow = if lit {
                            [1.35, 1.12, 0.95]
                        } else {
                            [0.10, 0.17, 0.34]
                        };
                        c = if rock { scaled(snow, 0.28) } else { snow };
                        c = mix(c, air.horizon, 0.45 * step(top, foot + 0.2, v));
                    }
                }
            }
            c
        }
        Place::Moon => {
            let (dx, dy) = ((x - 0.93) / 0.27, (v - 0.27) / 0.27);
            let d = dx.hypot(dy);
            let sea = fbm(dx * 1.7 + 30.0, dy * 1.7 + 30.0, 77);
            let mut c = plus(scaled(c, 0.60), [0.45, 0.50, 0.42], 0.55 * (-d * 1.4).exp());
            if d < 1.0 {
                let k = (0.35 + 1.0 * step(0.38, 0.60, sea)) * (1.0 - 0.35 * d * d);
                c = scaled([1.10, 1.05, 0.74], k);
            }
            // Bars of cloud drift across it.
            let bar = fbm(u * 2.4 + 9.0, v * 11.0 + 9.0, shot.seed + 5);
            let low = 0.10 * step(0.10, -0.40, dy);
            mix(
                c,
                scaled(air.cloud[1], 0.8),
                0.9 * step(0.57, 0.62, bar - low),
            )
        }
        Place::Balloons => {
            let mut c = c;
            for (at, r) in [
                ((0.99, 0.16), 0.165),
                ((0.30, 0.13), 0.105),
                ((0.66, 0.08), 0.060),
            ] {
                let (a, b) = ((x - at.0) / r, (v - at.1) / r);
                if (a + 0.10 * b).abs() < 0.07 && b > 0.0 {
                    c = night;
                }
                let hull = (a / 1.05).powi(2) + (b / 0.50).powi(2);
                let fin = (0.62..1.30).contains(&a) && b.abs() < 0.62 * (a - 0.35) && a > 0.62
                    || (0.55..1.15).contains(&a) && (0.0..0.75).contains(&b);
                if hull < 1.0 || fin {
                    // Silver cloth, lit from over the camera's shoulder.
                    let seam = (a * 4.0).fract() < 0.16;
                    let lit = (0.55 - 1.05 * b - 0.18 * a).clamp(0.06, 1.0);
                    let k = if fin && hull >= 1.0 { 0.30 } else { 0.95 };
                    c = scaled(
                        mix(air.key, [0.8; 3], 0.4),
                        k * lit * if seam { 0.55 } else { 1.0 },
                    );
                }
            }
            c
        }
        Place::Quay => {
            let glow = step(0.0, 0.7, v);
            let mut c = mix(c, air.horizon, 0.55 * glow);
            for (at, s) in [(1.04, 1.0), (0.44, 0.74), (0.76, 0.56)] {
                let (a, b) = ((x - at) / s, (0.74 - v) / s);
                // Portal legs, a tower, a luffing jib and its stay.
                let leg = (a.abs() - 0.02 - 0.16 * (0.36 - b).max(0.0)).abs() < 0.022 && b < 0.40;
                let house = a.abs() < 0.085 && (0.36..0.47).contains(&b);
                let jib = (b - 0.44 + 0.62 * a).abs() < 0.026 && (-0.42..0.10).contains(&a);
                let stay = (b - 0.60 + 0.24 * a).abs() < 0.012 && (-0.42..0.02).contains(&a);
                let mast = (a - 0.02).abs() < 0.014 && (0.44..0.60).contains(&b);
                let rope = (a + 0.41).abs() < 0.010 && (0.42..0.70).contains(&b);
                if leg || house || jib || stay || mast || rope {
                    c = mix(night, air.horizon, 0.5 * (1.0 - s));
                }
            }
            c
        }
        Place::Mesa => {
            let mut c = c;
            for (mid, wide, top) in [(1.02, 0.20, 0.13), (0.24, 0.15, 0.22), (0.62, 0.11, 0.34)] {
                let own = 0.030 * (fbm(u * 24.0, v * 5.0, shot.seed + 2) - 0.5);
                let half = wide + 0.30 * (v - top - 0.25).max(0.0) + own;
                let lid = top + 0.05 * (fbm(u * 9.0, 2.0, shot.seed) - 0.5);
                if (x - mid).abs() < half && v > lid {
                    let bed = (v * 21.0 + 2.0 * own).fract() < 0.30;
                    let side = (x - mid) / half;
                    let lit = (side * if flip { 1.0 } else { -1.0 } * air.at.0.signum()) > -0.15;
                    let k = if lit { 1.0 } else { 0.16 } * if bed { 0.62 } else { 1.0 };
                    c = mix(scaled([1.25, 0.36, 0.10], k), air.horizon, 0.22);
                }
            }
            c
        }
    }
}

/// A fireball that boils up through its own smoke, laid over `c`.
fn burst(c: Rgb, (x, y, r, age): Blast, u: f32, v: f32, seed: i32) -> Rgb {
    let (dx, dy) = ((u - x) / r, (v - y) / r);
    // Rolling lumps: folds of noise that push the edge about.
    let n = fbm(dx * 1.9 + 20.0, dy * 1.9 + 20.0, seed + 70);
    let m = fbm(dx * 4.2 + 50.0 + 2.0 * n, dy * 4.2 + 20.0, seed + 80);
    let d = (dx * dx + (dy * 1.05).powi(2)).sqrt() + 1.15 * (0.5 - n) + 0.45 * (0.5 - m);
    let cover = 1.0 - step(0.82, 1.02, d);
    if cover <= 0.0 {
        return c;
    }
    // Light from the core shows through where the folds part.
    let t = 1.10 - 0.72 * d - 0.62 * age - 0.85 * (0.52 - m).max(-0.2) + 0.10 * dy;
    let lump = (0.5 - m) * 0.8 - 0.35 * dy;
    let smoke = scaled([0.075, 0.065, 0.062], (0.7 + lump * 2.0).max(0.15));
    mix(c, plus(heat(t), smoke, 1.0 - step(0.15, 0.5, t)), cover)
}

/// The brightness of a bolt of lightning at a place in the frame.
fn lightning(bolt: i32, u: f32, v: f32) -> f32 {
    let mut out = 0.0f32;
    for k in 0..2 + bolt.min(3) {
        let s = bolt * 31 + k * 7;
        let x0 = 0.12 + 1.05 * noise(s, 1, 90);
        let path = |v: f32| {
            x0 + 0.34 * (smooth(v * 5.0 + 9.0, s as f32, 91) - 0.5)
                + 0.12 * (smooth(v * 17.0 + 9.0, s as f32, 92) - 0.5)
        };
        let d = (u - path(v)).abs();
        out += (1.0 - d / 0.013).max(0.0) * 2.6 + 0.12 * (-d * 16.0).exp();
        // A branch.
        let from = 0.25 + 0.3 * noise(s, 2, 90);
        if v > from {
            let lean = if noise(s, 3, 90) > 0.5 { 0.5 } else { -0.5 };
            let d = (u - path(v) - lean * (v - from)).abs();
            out += (1.0 - d / 0.010).max(0.0) * 1.3 * (1.0 - 1.6 * (v - from)).max(0.0);
        }
    }
    out
}

/// The subject: hard parts, and flesh for those who show their faces.
pub struct Star {
    /// Hard surfaces.
    pub model: Model,
    /// A face.
    pub flesh: Option<Flesh>,
}

struct Stage<'a> {
    /// The ways to the fires behind the subject, and their strengths.
    fires: Vec<(V, f32)>,
    star: &'a Star,
    balls: Vec<(V, f32)>,
    lamps: Vec<(V, V, Rgb)>,
    shot: &'a Shot,
    air: Air,
    /// Toward the key and rim lights.
    key: V,
    rim: V,
    /// The view's axes: ahead and right.
    ahead: V,
    right: V,
    eye: V,
    ground: f32,
    /// The size of the subject.
    span: f32,
}

impl Stage<'_> {
    fn meet(&self, o: V, d: V) -> Option<(f32, V, Mat)> {
        let a = self.star.model.trace(&self.balls, o, d);
        let b = self.star.flesh.as_ref().and_then(|f| f.march(o, d));
        match (a, b) {
            (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    fn blocked(&self, o: V, d: V) -> bool {
        self.star.model.blocked(&self.balls, o, d)
            || self
                .star
                .flesh
                .as_ref()
                .is_some_and(|f| f.march(o, d).is_some())
    }

    /// How open the space over a point is.
    fn open(&self, p: V, n: V, spin: f32) -> f32 {
        let reach = 0.16 * self.span;
        let side = if n.2.abs() < 0.9 {
            V(0.0, 0.0, 1.0)
        } else {
            V(1.0, 0.0, 0.0)
        };
        let a = side.cross(n).unit();
        let b = n.cross(a);
        let from = p + n.times(0.004 * self.span);
        let mut free = 0.0;
        for k in 0..4 {
            let t = (k as f32 + spin) * TAU / 4.0;
            let d = (n.times(0.7) + a.times(t.cos()) + b.times(t.sin())).unit();
            let mut way = reach;
            if d.2 < 0.0 && self.shot.floor != Floor::None {
                way = way.min((self.ground - from.2) / d.2);
            }
            if let Some(h) = self.star.model.trace(&self.balls, from, d) {
                way = way.min(h.0);
            }
            free += (way / reach).clamp(0.0, 1.0);
        }
        free / 4.0
    }

    /// The bearing and height of a direction as the sky counts them.
    fn angles(&self, d: V) -> (f32, f32) {
        let flat = V(self.ahead.0, self.ahead.1, 0.0).unit();
        (
            d.dot(self.right).atan2(d.dot(flat)),
            d.2.clamp(-1.0, 1.0).asin(),
        )
    }

    /// What a mirror sees in direction `d`: the classic chrome of a bright
    /// horizon between a dark ground and a deep sky.
    fn mirrored(&self, d: V) -> Rgb {
        let c = self.surroundings(d);
        let l = 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
        // The tint is held back, so that steel stays steel under any sky.
        mix(c, [l * 1.02, l, l * 0.98], 0.45)
    }

    fn surroundings(&self, d: V) -> Rgb {
        let (az, el) = self.angles(d);
        let a = &self.air;
        if el < 0.0 {
            let c = mix(
                scaled(a.horizon, 0.35),
                scaled(a.ground, 0.45),
                (-el * 5.0).min(1.0),
            );
            return plus(c, a.key, 0.025);
        }
        let mut c = mix(
            scaled(a.horizon, 1.25),
            scaled(a.zenith, 1.1),
            (el / 0.9).powf(0.6),
        );
        // A bank of cloud lights the upper sky in patches.
        let n = smooth(az * 2.6 + 30.0, el * 5.0 + 30.0, self.shot.seed);
        c = plus(c, a.cloud[0], 0.75 * step(0.50, 0.75, n));
        // Two studio lights: a broad warm one and a cool strip.
        let k = d.dot(self.key).max(0.0);
        c = plus(c, a.key, 1.1 * step(0.80, 0.95, k));
        let r = d.dot(self.rim).max(0.0);
        plus(c, a.rim, 0.9 * step(0.78, 0.92, r))
    }

    /// The light that a surface sends to the camera.
    fn shade(&self, p: V, n: V, m: Mat, d: V, spin: f32) -> Rgb {
        let shot = self.shot;
        let bright = 0.30 * m.rgb[0] + 0.55 * m.rgb[1] + 0.15 * m.rgb[2];
        let facing = (-d.dot(n)).clamp(0.0, 1.0);
        let (detail, window) = m.detail(p, n);
        if m.glow || window {
            let pane = m.pane(p, n).unwrap_or(0.0);
            if pane <= 0.0 {
                return scaled(self.air.horizon, 0.05);
            } else if pane < 1.0 {
                let c = scaled(m.rgb.map(|v| v.powf(2.4)), 0.06 + 1.7 * pane.powf(2.3));
                // The brightest glass burns out toward white.
                return plus(c, [1.0; 3], 0.55 * step(0.84, 1.0, pane) + 0.015);
            }
            let c = if window { [1.0, 0.80, 0.42] } else { m.rgb };
            let c = c.map(|v| v.powf(2.4));
            // The glow drifts inside its glass, and sinks toward the rim.
            let q = 9.0 / self.span;
            let drift = fbm(
                (p.0 + 0.5 * p.2) * q + 40.0,
                (p.1 - 0.7 * p.2) * q + 40.0,
                9,
            );
            let core = facing.powf(2.0) * (0.45 + 1.1 * drift).min(1.15);
            return plus(scaled(c, 0.45 + 2.4 * core), [1.0; 3], 0.9 * core.powi(3));
        }
        let mut base = if m.house {
            scaled(shot.paint, bright / 0.75)
        } else {
            m.rgb.map(|v| v.powf(1.95))
        };
        // Painted armour reflects the sky softly. Leave the hard
        // highlights to the polished edges and machined fittings.
        let gloss = if shot.framing == Framing::Vehicle {
            m.polish() * if m.house { 0.35 } else { 0.59 }
        } else {
            m.polish()
        };
        // Wear: grime gathers low down, and paint is chipped.
        let q = 5.0 / self.span;
        let a = fbm(
            (p.0 + 0.7 * p.2) * q + 40.0,
            (p.1 - 0.6 * p.2) * q + 40.0,
            6,
        );
        base = scaled(base, detail * (0.74 + 0.52 * a));
        // Cloth has folds, and even plate is never quite flat.
        let f = if gloss < 0.05 { 11.0 } else { 6.0 } / self.span;
        let g = |k: i32| smooth((p.0 + p.2) * f + 50.0, (p.1 - 0.5 * p.2) * f + 50.0, k) - 0.5;
        // Skin is told by its trace of gloss; shaded or not, it has no folds.
        let k = if (0.015..0.05).contains(&m.metal) || (m.rgb[0] > 0.6 && gloss < 0.05) {
            0.05
        } else if gloss < 0.05 {
            0.55
        } else {
            0.10
        };
        let n = (n + V(g(11), g(12), g(13)).times(k)).unit();
        let (n, plate) = if shot.framing == Framing::Vehicle {
            // Rivets on every surface would break up a gun barrel or a
            // pane of glass. Leave the shallow seams to broad hull panels.
            if matches!(m.pattern, Pattern::Hull(_)) {
                let (tilt, tone) = plates(p, n, 0.048 * self.span / shot.tight);
                ((n + tilt).unit(), 0.35 + 0.65 * tone)
            } else {
                (n, 1.0)
            }
        } else if self.star.flesh.is_none()
            && gloss > 0.10
            && !matches!(m.pattern, Pattern::Hazard(_))
        {
            plates(p, n, 0.028 * self.span / shot.tight.max(0.7))
        } else {
            (n, 1.0)
        };
        base = scaled(base, plate);
        let from = p + n.times(0.004 * self.span);
        let air = &self.air;
        let sun = n.dot(self.key).max(0.0);
        let sunny = if sun <= 0.0 {
            0.0
        } else if self.star.flesh.is_some() {
            // A broad lamp for a portrait: its shadows are soft and never
            // black.
            let n = (0..4).filter(|i| {
                let a = (*i as f32 + spin) * TAU / 4.0;
                let off = V(0.0, 0.17 * a.cos(), 0.17 * a.sin());
                !self.blocked(from, (self.key + off).unit())
            });
            0.30 + 0.175 * n.count() as f32
        } else if self.blocked(from, self.key) {
            0.0
        } else {
            1.0
        };
        let back = n.dot(self.rim).max(0.0);
        let backlit = if back > 0.0 && !self.blocked(from, self.rim) {
            1.0
        } else {
            0.0
        };
        let open = self.open(p, n, spin);
        let dome = mix(
            scaled(mix(air.ground, air.horizon, 0.18), 0.55),
            mix(air.zenith, air.horizon, 0.22),
            0.5 + 0.5 * n.2,
        );
        let fill = if self.star.flesh.is_some() {
            0.46
        } else {
            0.85
        };
        let mut light = scaled(plus(dome, [0.05, 0.055, 0.065], 1.0), open * open * fill);
        light = plus(light, air.key, sun * sunny);
        light = plus(light, air.rim, 1.05 * back * backlit);
        light = plus(light, self.star.model.shine(&self.lamps, p, n), 1.5);
        // What burns behind it lights its flank.
        for &(way, k) in &self.fires {
            let warm = (n.dot(way) + 0.15).max(0.0) * k * open;
            light = plus(light, [2.3, 0.85, 0.20], warm);
        }
        let mut c = scaled(by(base, light), 1.0 - 0.60 * gloss);
        // Polish: tinted by the metal itself, and white at grazing angles.
        let r = d - n.times(2.0 * d.dot(n));
        let fresnel = (1.0 - facing).powi(4);
        if gloss > 0.02 {
            let own = mix(
                plus(scaled(base, 1.5), [0.03; 3], 1.0),
                [0.9; 3],
                fresnel * 0.7,
            );
            c = plus(c, by(own, self.mirrored(r)), gloss * (0.30 + 0.70 * open));
        }
        let hot = r.dot(self.key).max(0.0);
        // Skin is matt: only hard things glint.
        let matt = if self.star.flesh.is_some() && gloss < 0.05 {
            0.25
        } else {
            1.0
        };
        let shine = matt * (0.10 * hot.powi(9) + (0.15 + 1.9 * gloss) * hot.powi(48));
        c = plus(c, air.key, shine * sunny);
        c = plus(
            c,
            air.rim,
            (0.2 + 1.2 * gloss) * r.dot(self.rim).max(0.0).powi(22) * backlit,
        );
        // An edge of cool light parts the subject from its background; what
        // is black as a pit takes none.
        let body = ((base[0] + base[1] + base[2]) / 0.012).min(1.0);
        plus(
            c,
            air.rim,
            0.62 * body * (1.0 - facing).powi(3) * open * (0.35 + 0.65 * back),
        )
    }

    fn floor(&self, d: V, t: f32, spin: f32) -> Rgb {
        let p = self.eye + d.times(t);
        let air = &self.air;
        let s = self.span;
        let (x, y) = (p.0 / s, p.1 / s);
        let far = 1.0 - (-t / (7.0 * s)).exp();
        let mut c;
        if self.shot.floor == Floor::Water {
            let w = |k: i32| {
                fbm(x * 7.0 + 30.0, y * 7.0 + 30.0, k)
                    + 0.5 * fbm(x * 20.0 + 60.0, y * 20.0 + 60.0, k)
                    - 0.75
            };
            let n = V(w(21) * 0.9, w(22) * 0.9, 1.0).unit();
            let r = d - n.times(2.0 * d.dot(n));
            let from = V(p.0, p.1, self.ground + 0.002 * s);
            let r = V(r.0, r.1, r.2.abs());
            let seen = match self.star.model.trace(&self.balls, from, r) {
                Some((_, _, m)) => scaled(m.rgb.map(|v| v * v), 0.25),
                None => self.mirrored(r),
            };
            let f = 0.10 + 0.65 * (1.0 + d.dot(n)).clamp(0.0, 1.0).powi(3);
            c = plus(
                scaled(mix(air.zenith, [0.010, 0.05, 0.065], 0.6), 0.8),
                seen,
                f,
            );
            // Foam where the hull cuts the water, and on the crests.
            let near = (0..6).fold(9.0f32, |a, k| {
                let t = (k as f32 + spin) * TAU / 6.0;
                let ray = V(t.cos(), t.sin(), 0.12).unit();
                self.star
                    .model
                    .trace(&self.balls, from, ray)
                    .map_or(a, |h| a.min(h.0))
            });
            let foam = (1.0 - near / (0.10 * s)).max(0.0) + step(0.36, 0.62, w(23) + 0.05);
            let k = foam * step(0.30, 0.62, fbm(x * 16.0 + 9.0, y * 16.0 + 9.0, 24));
            c = mix(c, scaled(plus(air.key, air.horizon, 1.0), 0.33), k * 0.85);
            if self.shot.framing == Framing::Vehicle {
                // A bright broken bow wave and longer, diverging streaks
                // of churned water astern. The hull's shadow falls in the
                // trough between the two runs of foam.
                let trail = 0.48 - x;
                let wake = (y.abs() - 0.164 - 0.315 * trail).abs();
                let edge = (1.0 - step(0.012, 0.12, wake))
                    * step(0.0, 0.31, trail)
                    * (1.0 - step(0.75, 1.92, trail));
                let swell = fbm(x * 14.0 + 62.0, y * 26.0 + 55.0, 28);
                let froth = (edge + (1.0 - step(0.01, 0.147 * s, near)) * step(-0.15, 0.52, x))
                    * step(0.27, 0.72, swell);
                c = mix(c, [0.025, 0.146, 0.214], 0.30);
                if self.blocked(from, self.key) {
                    c = scaled(c, 0.51);
                }
                c = mix(c, [0.81, 0.92, 1.05], froth.clamp(0.0, 0.95));
            }
        } else {
            let n = fbm(x * 5.0 + 40.0, y * 5.0 + 40.0, 25);
            let rut = fbm(x * 19.0 + 40.0, y * 19.0 + 40.0, 26);
            let wet = self.shot.floor == Floor::Deck;
            let mut tone = 0.50 + 0.9 * n * n + 0.9 * (rut - 0.5);
            if wet {
                let seam = |v: f32| (v * 3.4).rem_euclid(1.0) < 0.035;
                tone = if seam(x) || seam(y) {
                    0.4
                } else {
                    0.8 + 0.5 * n
                };
            }
            let from = V(p.0, p.1, self.ground + 0.003 * s);
            let lit = if self.blocked(from, self.key) {
                0.0
            } else {
                self.key.2
            };
            let open = self.open(from, V(0.0, 0.0, 1.0), spin);
            let light = plus(
                scaled(mix(air.zenith, air.horizon, 0.4), open * open),
                air.key,
                lit,
            );
            c = by(scaled(air.ground, tone * 1.5), light);
            if wet {
                let r = V(d.0 + 0.06 * (n - 0.5), d.1 + 0.06 * (rut - 0.5), -d.2);
                let seen = match self.meet(from, r.unit()) {
                    Some((h, n, m)) => {
                        let _ = h;
                        let l = 0.25 + 0.75 * n.dot(self.key).max(0.0);
                        let own = if m.house {
                            self.shot.paint
                        } else {
                            m.rgb.map(|v| v * v)
                        };
                        scaled(own, l)
                    }
                    None => self.mirrored(r),
                };
                c = plus(c, seen, 0.28 + 0.4 * (1.0 + d.2).powi(6).min(1.0) * 0.5);
            }
        }
        mix(c, scaled(air.horizon, 0.62), far * far)
    }
}

/// Traces a picture in linear light.
fn film(star: &Star, shot: &Shot, caption_top: i32) -> (Vec<Rgb>, Vec<f32>) {
    let air = shot.sky.air();
    let (lo, hi) = star
        .model
        .bounds()
        .unwrap_or((V(-0.5, -0.5, 0.0), V(0.5, 0.5, 1.0)));
    let face = shot.framing == Framing::Portrait;
    let vehicle = shot.framing == Framing::Vehicle;
    let (span, mid) = if face {
        (2.6, V(0.05, 0.0, -0.30))
    } else {
        ((hi - lo).len() * 0.62, (lo + hi).times(0.5))
    };
    // Models face x; the camera stands ahead of them and to one side.
    let (sb, cb) = shot.bearing.sin_cos();
    let (sh, ch) = shot.height.sin_cos();
    let back = V(cb * ch, sb * ch, sh);
    let eye = mid + back.times(if face { 5.4 } else { shot.off * span });
    let ahead = back.times(-1.0);
    // The axes of the models are left-handed, like the map's.
    let right = V(0.0, 0.0, 1.0).cross(ahead).unit();
    let up = ahead.cross(right).unit();
    // What the tilted film calls right and up.
    let (sr, cr) = shot.roll.sin_cos();
    let (right, up) = (
        right.times(cr) + up.times(sr),
        up.times(cr) - right.times(sr),
    );
    let toward =
        |r: f32, u: f32, b: f32| (right.times(r) + V(0.0, 0.0, u) + V(cb, sb, 0.0).times(b)).unit();
    let fires = shot
        .blasts
        .iter()
        .filter(|b| b.3 < 0.7)
        .map(|&(x, y, r, age)| {
            let way = toward(1.6 * (x - 0.62), 0.9 * (0.45 - y), -0.35);
            (way, (6.0 * r * (1.0 - age)).min(1.6))
        })
        .collect();
    let stage = Stage {
        star,
        fires,
        balls: star.model.balls(),
        lamps: star.model.lamps(),
        shot,
        air,
        key: toward(-0.72, 0.62, 0.62),
        rim: toward(0.80, 0.42, -0.62),
        ahead,
        right,
        eye,
        ground: lo.2.max(if star.flesh.is_none() { 0.0 } else { lo.2 }),
        span,
    };
    // Fit the subject's outline into the frame by shifting the film.
    let (mut zoom, mut ox, mut oy) = (0.0245, 0.0, 0.0);
    if face {
        zoom = if star.flesh.is_some() { 0.0086 } else { 0.0098 } / shot.tight;
    } else {
        // Discard the thinnest extremities by area. Keep more of a
        // vehicle's silhouette so that even a narrow barrel reads.
        let crop = if vehicle { 0 } else { 22 };
        let (mut across, mut down) = ([0u32; 120], [0u32; 120]);
        let grid = 0.030 / shot.off;
        for y in -60..60 {
            for x in -60..60 {
                let (x, y) = (x as f32, y as f32);
                // Each sample represents the square around it. Survey its
                // centre so that a narrow tip keeps the same margin on
                // the left and right of the finished icon.
                let d = ahead + right.times((x + 0.5) * grid) - up.times((y + 0.5) * grid);
                let d = d.unit();
                if let Some((t, _, _)) = stage.meet(eye, d)
                    && shot.focus.is_none_or(|(a, b)| {
                        let p = eye + d.times(t);
                        (a.0..b.0).contains(&p.0)
                            && (a.1..b.1).contains(&p.1)
                            && (a.2..b.2).contains(&p.2)
                    })
                {
                    across[(x + 60.0) as usize] += 1;
                    down[(y + 60.0) as usize] += 1;
                }
            }
        }
        let ends = |n: &[u32; 120]| {
            let all: u32 = n.iter().sum();
            let edge = |back: bool| {
                let mut sum = 0;
                let mut way = (0..120).map(|k| if back { 119 - k } else { k });
                way.find(|&k| {
                    sum += n[k];
                    sum * 1000 > all * crop
                })
                .unwrap_or(60)
            };
            let (a, b) = (edge(false), edge(true));
            (a as f32 - 60.0, b as f32 - 59.0)
        };
        let ((x0, x1), (y0, y1)) = (ends(&across), ends(&down));
        if x1 > x0 {
            // Reserve both lines when the name wraps. The first and last
            // columns of the picture belong to the bevel.
            let room = (caption_top - 3) as f32;
            let k = ((x1 - x0) / (W - 4) as f32).max((y1 - y0) / room);
            zoom = grid * k / shot.tight;
            ox = (x0 + x1) / 2.0 * grid;
            let centre = room / 2.0 + if vehicle { 2.0 } else { 1.0 };
            oy = (y0 + y1) / 2.0 * grid - zoom * (centre - H as f32 / 2.0);
        }
    }
    // A land vehicle crests a ridge. The ground falls away behind it,
    // leaving a strip of sky even when we look down into a hopper.
    let rise = if vehicle && shot.floor == Floor::Earth {
        0.75 * shot.height.max(0.0)
    } else {
        0.0
    };
    // The subject and what lies behind it, each with its share of the rays.
    let mut star = vec![([0.0f32; 3], 0.0f32); (W * H) as usize];
    let mut far = star.clone();
    for py in 0..H {
        for px in 0..W {
            let i = (py * W + px) as usize;
            for k in 0..RAYS * RAYS {
                let spin = noise(px * 8 + k, py, 33);
                let jx = (k % RAYS) as f32 + noise(px * 8 + k, py, 31);
                let jy = (k / RAYS) as f32 + noise(px * 8 + k, py, 32);
                let x = px as f32 + jx / RAYS as f32;
                let y = py as f32 + jy / RAYS as f32;
                let (u, v) = (x / H as f32, y / H as f32);
                let d = (ahead
                    + right.times(ox + (x - 30.0) * zoom)
                    + up.times(-oy - (y - 24.0) * zoom))
                .unit();
                let (az, el) = stage.angles(d);
                // The way to the ground, which hides what lies under it.
                let low = if shot.floor != Floor::None && d.2 < -0.004 {
                    (stage.ground - eye.2) / d.2
                } else {
                    f32::MAX
                };
                match stage.meet(eye, d) {
                    Some((t, n, m)) if t < low => {
                        let n = if n.dot(d) > 0.0 { n.times(-1.0) } else { n };
                        let c = stage.shade(eye + d.times(t), n, m, d, spin);
                        star[i].0 = plus(star[i].0, c, 1.0);
                        star[i].1 += 1.0;
                    }
                    _ if low < f32::MAX && el + rise < -0.004 => {
                        far[i].0 = plus(far[i].0, stage.floor(d, low, spin), 1.0);
                        far[i].1 += 1.0;
                    }
                    // A long lens spreads the sky less than the frame needs, and
                    // what flies has sky below it too.
                    _ => {
                        let (k, lift) = if face {
                            (1.35, 0.22)
                        } else if vehicle && shot.floor == Floor::None {
                            (1.22, 0.28 + 1.22 * shot.height)
                        } else if shot.floor == Floor::None {
                            (
                                1.0,
                                0.16 - shot.height.min(0.0) + 0.35 * shot.height.max(0.0),
                            )
                        } else if vehicle {
                            (1.42, rise * 1.42)
                        } else {
                            (1.0, 0.0)
                        };
                        let c = backdrop(&air, shot, az * k, el * k + lift, u, v);
                        far[i].0 = plus(far[i].0, c, 1.0);
                        far[i].1 += 1.0;
                    }
                }
            }
        }
    }
    let share = star
        .iter()
        .zip(&far)
        .map(|(s, f)| s.1 / (s.1 + f.1))
        .collect();
    (compose(&star, &far, shot), share)
}

/// Lays the subject over its background. A long lens leaves the background
/// a little out of focus, and air between the two sets a dark subject off
/// against light haze and a bright one against shade.
fn compose(star: &[(Rgb, f32)], far: &[(Rgb, f32)], shot: &Shot) -> Vec<Rgb> {
    let face = shot.framing == Framing::Portrait;
    let place = shot.place != Place::Open;
    let luma = |c: Rgb| 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let around = |v: &[(Rgb, f32)], x: i32, y: i32, r: i32, wide: f32| {
        let (mut sum, mut n, mut way) = ([0.0f32; 3], 0.0f32, 0.0f32);
        for j in -r..=r {
            for i in -r..=r {
                let (a, b) = (x + i, y + j);
                if (0..W).contains(&a) && (0..H).contains(&b) {
                    let k = (-((i * i + j * j) as f32) / wide).exp();
                    let (c, m) = v[(b * W + a) as usize];
                    sum = plus(sum, c, k);
                    n += k * m;
                    way += k * m * (j - i) as f32;
                }
            }
        }
        (sum, n, way)
    };
    // The field keeps out of the subject's way: calmer than it is, and as a
    // whole much darker than a bright machine or much lighter than a dark
    // one.
    let sum = |v: &[(Rgb, f32)]| {
        let all: f32 = v.iter().map(|p| p.1).sum();
        let dark: f32 = v.iter().map(|p| luma(p.0).min(1.2 * p.1)).sum();
        dark / all.max(0.01)
    };
    let (own, field) = (sum(star), sum(far).max(0.02));
    // Contrast and blur of the background. The aerials and barrels of
    // vehicles read best against a wide, soft field.
    let (calm, wide) = match shot.framing {
        Framing::Vehicle => (0.68, 2.45),
        Framing::Portrait => (1.0, if place { 0.30 } else { 1.8 }),
        Framing::Scene if place => (0.95, 0.30),
        Framing::Scene => (0.62, 0.75),
    };
    let aim = if own > 0.21 {
        0.30 * own
    } else {
        2.1 * own + 0.10
    };
    let lift = if face {
        1.0
    } else {
        (aim / field).clamp(if place { 0.65 } else { 0.45 }, 1.9)
    };
    let mut out = Vec::with_capacity(star.len());
    for y in 0..H {
        for x in 0..W {
            let i = (y * W + x) as usize;
            let (c, m) = star[i];
            let all = m + far[i].1;
            let (b, n, _) = around(far, x, y, 3, wide);
            let mut back = if n > 0.0 {
                scaled(b, 1.0 / n)
            } else {
                [0.0; 3]
            };
            if !face && luma(back) < 1.1 {
                let k = (field / luma(back).max(0.004)).powf(1.0 - calm);
                back = scaled(back, k.clamp(0.35, 3.0) * lift);
            }
            // How near the subject is, and how bright beside this point.
            let (s, near, way) = around(star, x, y, 6, 14.0);
            let open = around(far, x, y, 6, 14.0).1;
            if near > 0.0 {
                // The light comes over its shoulder: haze on the upper
                // right, shade on the lower left.
                let turn = 0.5 + 0.5 * (way / near / 2.5).clamp(-1.0, 1.0);
                let share = (2.0 * near / (near + open)).min(1.0);
                let (own, sky) = (luma(scaled(s, 1.0 / near)), luma(back));
                if own < 1.15 * sky + 0.05 {
                    let share = share * turn * turn * turn;
                    back = plus(scaled(back, 1.0 + 1.10 * share), [0.13, 0.12, 0.11], share);
                } else {
                    back = scaled(back, 1.0 - 0.74 * share * (1.20 - 0.4 * turn));
                }
            }
            out.push(plus(scaled(c, 1.0 / all), back, 1.0 - m / all));
        }
    }
    out
}

/// What the subject fires or gives off when its picture is taken.
fn shots(name: &str) -> &'static [(f32, f32, f32, Rgb)] {
    const BLUE: Rgb = [0.3, 1.1, 1.7];
    const LIME: Rgb = [0.35, 1.4, 0.22];
    const FLAME: Rgb = [2.4, 1.0, 0.20];
    match name {
        "Bolt Post" => &[(1.05, 0.38, 0.26, BLUE)],
        "Prism Column" => &[(0.63, 0.14, 0.24, BLUE)],
        "Dart Post" => &[(0.60, 0.80, 0.20, FLAME)],
        "Flak Nest" => &[
            (0.36, 0.05, 0.14, FLAME),
            (0.76, 0.03, 0.11, FLAME),
            (1.00, 0.06, 0.15, FLAME),
        ],
        "Gun Pit" => &[(1.14, 0.33, 0.20, FLAME)],
        "Spit Gun" => &[(1.12, 0.28, 0.18, LIME)],
        "Screamer" => &[(0.64, 0.10, 0.20, LIME)],
        "Slag Thrower" => &[(0.63, 0.08, 0.18, FLAME)],
        _ => &[],
    }
}

/// What the air in front of the subject adds: drifting dust and flares.
fn veil(film: &mut [Rgb], shot: &Shot, name: &str) {
    let flares: Vec<_> = shot.flares.iter().chain(shots(name)).copied().collect();
    let air = shot.sky.air();
    for py in 0..H {
        for px in 0..W {
            let (u, v) = ((px as f32 + 0.5) / H as f32, (py as f32 + 0.5) / H as f32);
            let c = &mut film[(py * W + px) as usize];
            if shot.dust > 0.0 {
                let n = fbm(u * 4.0 + 8.0, v * 6.0 + 8.0, shot.seed + 90);
                let k = step(0.52, 1.0, v + 0.9 * (n - 0.5)) * shot.dust;
                let tone = mix(scaled(air.horizon, 0.40), scaled(air.key, 0.16), n);
                *c = mix(*c, tone, k);
            }
            // Sparks from a fresh fire blow across the frame.
            if let Some(b) = shot.blasts.iter().find(|b| b.3 < 0.7) {
                for i in 0..8 {
                    let q = |k: i32| noise(shot.seed + i, k, 95);
                    let far = 0.15 + 0.75 * q(1);
                    let turn = -2.6 + 3.4 * q(2) + if b.0 < 0.6 { 1.4 } else { 0.0 };
                    let (dx, dy) = (turn.cos(), turn.sin());
                    let (x, y) = (b.0 + dx * far, b.1 + dy * far * 0.8);
                    let along = (u - x) * dx + (v - y) * dy;
                    let off = (u - x) * dy - (v - y) * dx;
                    let k = (-(along / 0.030).powi(2) - (off / 0.010).powi(2)).exp();
                    *c = plus(*c, [2.6, 1.1, 0.25], 0.9 * k * (1.1 - far));
                }
            }
            for &(x, y, r, tint) in &flares {
                let d = ((u - x).powi(2) + (v - y).powi(2)).sqrt() / r;
                let spike = (1.0 - ((u - x).abs().min((v - y).abs())) / (0.10 * r)).max(0.0);
                let k = 1.7 * (-d * d * 9.0).exp() + 0.32 * (-d * 2.2).exp();
                *c = plus(*c, tint, k + 0.7 * spike * (1.0 - d).max(0.0).powi(2));
            }
        }
    }
}

/// Develops the film: bloom, the shoulder and toe of the emulsion, a dark
/// edge, sharpening for the small size, and grain. Gives display colours.
fn develop(film: &[Rgb], share: &[f32], seed: i32) -> Vec<Rgb> {
    let at = |v: &[Rgb], x: i32, y: i32| v[(y.clamp(0, H - 1) * W + x.clamp(0, W - 1)) as usize];
    let hot: Vec<Rgb> = film
        .iter()
        .map(|c| c.map(|v| (v - 1.1).clamp(0.0, 3.0)))
        .collect();
    let mut tones = Vec::with_capacity(film.len());
    for y in 0..H {
        for x in 0..W {
            let mut c = film[(y * W + x) as usize];
            let (mut glare, mut all) = ([0.0; 3], 0.0);
            for j in -5..=5 {
                for i in -5..=5 {
                    let k = (-((i * i + j * j) as f32) / 9.0).exp();
                    glare = plus(glare, at(&hot, x + i, y + j), k);
                    all += k;
                }
            }
            c = plus(c, glare, 0.365 / all);
            let (u, v) = ((x as f32 - 29.5) / 34.0, (y as f32 - 21.0) / 30.0);
            c = scaled(c, 1.0 - 0.42 * step(0.55, 1.25, (u * u + v * v).sqrt()));
            // Compress bright highlights and hold back the saturation.
            let l = 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            let c = c.map(|v| (l + (v - l) * 0.967).max(0.0) * 0.802);
            tones.push(c.map(|x| {
                let y = x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14);
                y.clamp(0.0, 1.0).powf(1.0 / 2.15)
            }));
        }
    }
    let mut out = Vec::with_capacity(tones.len());
    for y in 0..H {
        for x in 0..W {
            let c = at(&tones, x, y);
            let mut soft = [0.0; 3];
            for (i, j) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                soft = plus(soft, at(&tones, x + i, y + j), 0.25);
            }
            // The subject is sharp and clean before a softer, grainy field.
            let own = share[(y * W + x) as usize];
            let grain = (0.029 - 0.023 * own) * (noise(x, y, seed + 7) - 0.5);
            let edge = 0.08 + 0.27 * own;
            out.push([0, 1, 2].map(|k| (c[k] + edge * (c[k] - soft[k]) + grain).clamp(0.0, 1.0)));
        }
    }
    out
}

/// The camera and the lettering must agree on the available height.
struct Title<'a> {
    upper: &'a str,
    lower: &'a str,
}

impl<'a> Title<'a> {
    fn new(name: &'a str) -> Self {
        let name = name.trim_start_matches("The ");
        if tiny_width(name) > W - 2
            && let Some((upper, lower)) = name.split_once(' ')
        {
            Self { upper, lower }
        } else {
            Self {
                upper: "",
                lower: name,
            }
        }
    }

    fn top(&self) -> i32 {
        if self.upper.is_empty() { H - 7 } else { H - 14 }
    }
}

/// Lays the name over the foot of the picture and a bevel around it.
fn caption(p: &mut [Rgb], title: &Title<'_>) {
    let mut ink = Picture::new(W, H);
    if !title.lower.is_empty() {
        let top = title.top();
        for y in top - 3..H {
            let k = 1.0 - 0.69 * step(-3.0, 0.0, (y - top) as f32);
            for x in 0..W {
                let i = (y * W + x) as usize;
                p[i] = scaled(p[i], k);
            }
        }
        for (line, y) in [(title.upper, H - 14), (title.lower, H - 7)] {
            let width = tiny_width(line);
            assert!(width <= W - 2, "caption too wide: {line}");
            tiny(&mut ink, (W - width) / 2, y, line, 1);
        }
    }
    for y in 0..H {
        for x in 0..W {
            let i = (y * W + x) as usize;
            if ink.get(x, y) != 0 {
                p[i] = mix(
                    [1.0, 1.0, 1.0],
                    [0.84, 0.865, 0.89],
                    ((y - title.top()) % 7) as f32 / 5.0,
                );
            } else if (-1..=1).any(|j| (-1..=1).any(|i| ink.get(x + i, y + j) != 0)) {
                p[i] = [0.0; 3];
            }
            if x == 0 || y == 0 {
                p[i] = mix(p[i], [0.80, 0.82, 0.84], 0.42);
            } else if x == W - 1 || y == H - 1 {
                p[i] = scaled(p[i], 0.35);
            }
        }
    }
}

/// Takes a picture of a star.
fn take(star: &Star, shot: &Shot, name: &str) -> Vec<Rgb> {
    let title = Title::new(name);
    let (mut f, share) = film(star, shot, title.top());
    veil(&mut f, shot, name);
    let mut p = develop(&f, &share, shot.seed);
    caption(&mut p, &title);
    p
}

/// A number for a name, so that every picture has its own weather.
fn seed_of(id: &str) -> i32 {
    id.bytes().fold(7i32, |a, b| (a * 31 + i32::from(b)) % 9973)
}

/// The staging that a side favours; `k` picks among its moods.
fn mood(style: Style, k: usize) -> Shot {
    let (sky, skyline) = match style {
        Style::Meridian => [
            (Sky::Dawn, Skyline::Towers),
            (Sky::Storm, Skyline::Towers),
            (Sky::High, Skyline::None),
            (Sky::Night, Skyline::Towers),
            (Sky::Dusk, Skyline::Hills),
        ][k % 5],
        Style::Kiln => [
            (Sky::Dusk, Skyline::Works),
            (Sky::Soot, Skyline::Ruins),
            (Sky::Inferno, Skyline::Ruins),
            (Sky::Soot, Skyline::Works),
            (Sky::Storm, Skyline::Works),
        ][k % 5],
        Style::Choir => [
            (Sky::Murk, Skyline::Spires),
            (Sky::Verdigris, Skyline::Spires),
            (Sky::Verdigris, Skyline::Ruins),
            (Sky::Murk, Skyline::Ruins),
            (Sky::Dusk, Skyline::Spires),
        ][k % 5],
    };
    Shot {
        sky,
        floor: Floor::Earth,
        skyline,
        mark: None,
        bearing: 0.60,
        height: 0.015,
        roll: 0.0,
        tight: 1.0,
        off: 1.7,
        focus: None,
        blasts: Vec::new(),
        flares: Vec::new(),
        paint: paint(style),
        dust: 0.0,
        bolt: 0,
        seed: 0,
        framing: Framing::Scene,
        place: Place::Open,
    }
}

const WARM: Rgb = [3.0, 1.35, 0.32];

/// Picks one of a side's great works for a picture and the side of the frame
/// where it stands.
fn far_works(style: Style, k: usize, right: bool) -> Option<(i32, f32, f32)> {
    let first = match style {
        Style::Meridian => 0,
        Style::Kiln => 3,
        Style::Choir => 6,
    };
    let x = if right { 1.02 } else { 0.22 };
    Some((first + k as i32 % 3, x, 0.62))
}

/// Frame the complete machine including its working end. Keep the camera
/// low for armour, clear the decks of the ships, bank with the aircraft.
/// Each row is bearing, elevation, roll, lens distance and magnification.
fn vehicle_shot(id: &str, style: Style, role: usize) -> Shot {
    let mut s = mood(style, role);
    s.seed = seed_of(id);
    s.framing = Framing::Vehicle;
    s.paint = match style {
        Style::Meridian => [0.063, 0.128, 0.236],
        Style::Kiln => [0.261, 0.058, 0.035],
        Style::Choir => [0.117, 0.191, 0.120],
    };
    (s.bearing, s.height, s.roll, s.off, s.tight) = match id {
        "MEFOUND" => (-0.63, 0.138, -0.035, 2.03, 0.978),
        "MEGLEAN" => (0.766, 0.157, -0.035, 1.96, 0.995),
        "MESKIFF" => (-0.80, 0.183, -0.088, 1.61, 0.986),
        "MEHALO" => (0.419, 0.193, -0.026, 1.83, 0.987),
        "MEVIGIL" => (0.758, 0.131, -0.068, 1.95, 0.981),
        "MELENS" => (-0.594, 0.119, -0.024, 1.593, 1.01),
        "MEBARGE" => (-0.805, 0.202, -0.066, 2.29, 1.006),
        "MEKEEL" => (0.832, 0.143, 0.012, 1.66, 0.995),
        "MESPIRE" => (-0.96, 0.204, -0.028, 1.775, 0.973),
        "MESWIFT" => (0.702, 0.307, 0.36, 1.874, 0.988),
        "MEKITE" => (-0.623, 0.451, -0.24, 1.67, 1.006),
        "KIWORKS" => (1.162, 0.123, 0.065, 2.36, 0.973),
        "KIHAUL" => (-0.857, 0.176, 0.038, 2.19, 0.985),
        "KIRIVET" => (0.793, 0.062, 0.081, 1.83, 0.998),
        "KIANVIL" => (0.687, 0.118, -0.067, 1.68, 0.981),
        "KIRATTLE" => (-0.879, 0.169, 0.05, 1.621, 0.982),
        "KITHUMP" => (0.655, 0.154, -0.027, 2.168, 1.006),
        "KICRATE" => (0.736, 0.213, 0.04, 1.829, 0.991),
        "KITUG" => (-0.79, 0.13, 0.03, 1.89, 0.985),
        "KIDREAD" => (0.643, 0.183, 0.055, 1.864, 1.004),
        "KIBOMB" => (-0.867, 0.464, -0.312, 1.85, 0.987),
        "KIGYRO" => (0.806, 0.18, 0.129, 1.612, 0.983),
        "VCMOTHER" => (0.89, 0.091, -0.037, 2.51, 1.004),
        "VCGRAZE" => (0.786, 0.148, 0.066, 2.148, 0.995),
        "VCBEETLE" => (0.585, 0.224, 0.098, 1.75, 1.006),
        "VCBEHEM" => (-0.19, 0.33, -0.054, 1.738, 0.995),
        "VCTHORN" => (0.652, 0.198, 0.063, 1.732, 0.981),
        "VCSNAIL" => (0.935, 0.148, 0.096, 1.942, 1.012),
        "VCLOUSE" => (0.843, 0.116, 0.024, 1.92, 0.995),
        "VCEEL" => (-0.849, 0.164, -0.106, 1.689, 0.991),
        "VCKRAKEN" => (0.723, 0.24, 0.041, 1.655, 1.008),
        "VCMOTH" => (0.732, 0.528, 0.333, 2.08, 0.9987),
        "VCWASP" => (-0.806, 0.402, -0.388, 1.627, 1.01),
        _ => unreachable!("a camera for each unit"),
    };
    (s.sky, s.place) = match id {
        "MEFOUND" => (Sky::Hangar, Place::Open),
        "MEGLEAN" => (Sky::Dawn, Place::Open),
        "MESKIFF" => (Sky::High, Place::Alps),
        "KIDREAD" => (Sky::Storm, Place::Quay),
        "MEHALO" => (Sky::High, Place::Open),
        "KITHUMP" => (Sky::Dawn, Place::Burning),
        "MEVIGIL" | "VCGRAZE" => (Sky::High, Place::Mesa),
        "MELENS" => (Sky::Night, Place::Burning),
        "MEBARGE" | "KIRIVET" => (Sky::High, Place::Alps),
        "MEKEEL" | "MESWIFT" => (Sky::Dusk, Place::Open),
        "MESPIRE" => (Sky::Storm, Place::Open),
        "VCMOTH" | "MEKITE" | "KIBOMB" | "KIGYRO" | "VCKRAKEN" => (Sky::High, Place::Open),
        "KIWORKS" | "KIHAUL" | "VCSNAIL" => (Sky::Dawn, Place::Open),
        "KIANVIL" | "KITUG" => (Sky::High, Place::Balloons),
        "KIRATTLE" => (Sky::High, Place::Raid),
        "KICRATE" | "VCBEETLE" => (Sky::Dawn, Place::Alps),
        "VCBEHEM" => (Sky::Dawn, Place::Open),
        "VCTHORN" => (Sky::Dawn, Place::Balloons),
        "VCMOTHER" => (Sky::Murk, Place::Open),
        "VCLOUSE" => (Sky::Storm, Place::Open),
        "VCEEL" => (Sky::Storm, Place::Open),
        "VCWASP" => (Sky::Night, Place::Moon),
        _ => unreachable!(),
    };
    match role {
        0..=5 => {
            s.floor = if id == "MEFOUND" {
                Floor::Deck
            } else {
                Floor::Earth
            };
            s.dust = if role == 1 { 0.18 } else { 0.10 };
        }
        6..=8 => s.floor = Floor::Water,
        _ => s.floor = Floor::None,
    }
    if s.place != Place::Open || role >= 6 || matches!(id, "MEFOUND" | "MEHALO" | "VCBEHEM") {
        s.skyline = Skyline::None;
    } else {
        s.mark = far_works(style, role, s.bearing < 0.0);
    }
    // Leave the opposite corner quiet for a barrel, a mast or a rotor.
    s.blasts = match id {
        "KIANVIL" => vec![(0.11, 0.388, 0.184, 0.54)],
        "KIRATTLE" => vec![(1.08, 0.29, 0.18, 0.62)],
        "MEVIGIL" | "VCTHORN" => vec![(0.21, 0.142, 0.16, 0.58), (0.081, 0.29, 0.106, 0.96)],
        "KITHUMP" | "MELENS" | "VCSNAIL" => vec![(0.15, 0.356, 0.224, 0.58)],
        "MESPIRE" => vec![(1.123, 0.341, 0.21, 0.57)],
        "KIDREAD" => vec![(0.089, 0.49, 0.218, 0.51)],
        "KIGYRO" | "KIBOMB" => vec![(0.12, 0.567, 0.252, 0.54), (1.126, 0.195, 0.18, 1.05)],
        "MEKITE" | "MESWIFT" | "VCMOTH" => {
            vec![(0.106, 0.25, 0.178, 1.28), (1.12, 0.51, 0.106, 1.04)]
        }
        _ => Vec::new(),
    };
    s
}

/// The stage for a building.
fn building_shot(id: &str, style: Style, k: usize) -> Shot {
    let mut s = mood(style, k * 3 + 1);
    s.seed = seed_of(id);
    s.floor = if style == Style::Meridian {
        Floor::Deck
    } else {
        Floor::Earth
    };
    // From below and never quite level, first from one side and then from
    // the other.
    s.bearing = [0.80, 0.62, 0.96][k % 3];
    s.off = 1.45;
    s.roll = [0.08, -0.10, 0.12, -0.07][k % 4];
    s.skyline = [s.skyline, Skyline::Hills, s.skyline, Skyline::Smoke][k % 4];
    // Smoke stands over the horizon.
    let q = |k: i32| noise(s.seed, k, 5);
    s.blasts = vec![
        (
            0.05 + 0.25 * q(1),
            0.30 + 0.1 * q(2),
            0.16 + 0.12 * q(3),
            0.80 + 0.35 * q(4),
        ),
        (
            0.98 + 0.25 * q(5),
            0.26 + 0.1 * q(6),
            0.14 + 0.14 * q(7),
            0.35 + 0.8 * q(8),
        ),
    ];
    // Not every place is under fire, nor from both sides.
    match k % 4 {
        0 => drop(s.blasts.remove(0)),
        1 => drop(s.blasts.remove(1)),
        3 => s.blasts.clear(),
        _ => {}
    }
    if k % 4 != 2 {
        s.mark = far_works(style, k, k % 4 == 1);
    }
    s
}

/// The superweapons: each is a scene of its own.
fn power(name: &str) -> (Star, Shot) {
    const CHROME: Mat = mat(0.62, 0.65, 0.67).metal(1.0);
    const IRON: Mat = mat(0.29, 0.28, 0.27).metal(0.8);
    const BRASS: Mat = mat(0.56, 0.43, 0.21).metal(1.0);
    const COPPER: Mat = mat(0.46, 0.25, 0.14).metal(0.9);
    let mut m = Model::new();
    let style = match name {
        "HaloStorm" | "AegisDome" => Style::Meridian,
        "FurnaceRocket" | "SlagPlating" => Style::Kiln,
        _ => Style::Choir,
    };
    let mut s = mood(style, 0);
    s.seed = seed_of(name);
    match name {
        "HaloStorm" => {
            // A ring of light comes down on a city.
            for i in 0..7 {
                let a = i as f32 * 0.9;
                let r = 0.35 + 0.55 * noise(i, 1, 4);
                let h = 0.5 + 0.9 * noise(i, 2, 4);
                m.slab(
                    V(r * a.cos() - 0.11, r * a.sin() - 0.11, 0.0),
                    V(0.22, 0.22, h),
                    mat(0.10, 0.12, 0.16),
                );
            }
            let cyan = glow(0.45, 0.95, 1.0);
            let (x, y) = (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0));
            ring(&mut m, V(0.0, 0.0, 2.15), (x, y), 1.15, 0.055, cyan);
            ring(&mut m, V(0.0, 0.0, 2.30), (x, y), 0.80, 0.030, cyan);
            m.cone(
                V(0.0, 0.0, 0.0),
                V(0.0, 0.0, 2.3),
                0.10,
                0.05,
                glow(0.8, 1.0, 1.0),
            );
            s.sky = Sky::Storm;
            s.skyline = Skyline::Towers;
            s.floor = Floor::Deck;
            s.height = -0.02;
            s.bolt = 5;
            s.flares = vec![(0.625, 0.80, 0.42, [0.25, 0.8, 1.2])];
        }
        "AegisDome" => {
            // A tank sits out a barrage under the field.
            m = units::craft("MEHALO").whole();
            // Panes of light lock together over it, turned to the shells.
            let cyan = glow(0.30, 0.90, 1.0);
            let face = V(0.62, 0.50, 0.60).unit();
            let (x, y) = (
                V(-0.50, 0.62, 0.0).unit(),
                face.cross(V(-0.50, 0.62, 0.0).unit()),
            );
            for i in 0..7 {
                let a = i as f32 * PI / 3.0 + PI / 6.0;
                let r = if i == 6 { 0.0 } else { 0.55 };
                let c = (face + x.times(r * a.cos()) + y.times(r * a.sin())).unit();
                let hub = c.times(1.06);
                let u = x - c.times(x.dot(c));
                let u = u.unit();
                let w = c.cross(u);
                let at = |k: i32| {
                    let b = k as f32 * PI / 3.0;
                    hub + u.times(0.265 * b.cos()) + w.times(0.265 * b.sin())
                };
                for k in 0..6 {
                    m.rod(at(k), at(k + 1), 0.030, cyan);
                }
            }
            s.sky = Sky::Inferno;
            s.floor = Floor::Earth;
            s.focus = Some((V(-0.80, -0.80, 0.0), V(0.80, 0.80, 0.98)));
            s.bearing = 0.62;
            s.height = 0.10;
            s.blasts = vec![(0.10, 0.30, 0.20, 0.25), (1.14, 0.24, 0.22, 0.35)];
            s.flares = vec![(0.625, 0.10, 0.30, [0.08, 0.35, 0.6])];
        }
        "FurnaceRocket" => {
            // Fat and short, it climbs across the picture on its fire.
            let paint = crate::solid::HOUSE.with(Pattern::Hull(0.30));
            let steel = mat(0.60, 0.60, 0.58).metal(0.7);
            let z = |z: f32| V(0.0, 0.0, z);
            m.cone(z(0.40), z(0.75), 0.40, 0.52, steel);
            m.rod(z(0.75), z(1.45), 0.52, steel);
            m.rod(z(0.86), z(1.12), 0.535, paint);
            m.rod(z(1.45), z(1.56), 0.55, BRASS);
            m.cone(z(1.56), z(1.95), 0.51, 0.37, IRON);
            m.cone(z(1.95), z(2.25), 0.37, 0.12, IRON);
            m.rod(z(1.92), z(1.98), 0.385, BRASS);
            m.rod(z(2.24), z(2.46), 0.035, CHROME);
            m.cone(z(0.12), z(0.42), 0.36, 0.22, IRON);
            m.rod(z(0.08), z(0.13), 0.33, glow(1.0, 0.85, 0.45));
            for i in 0..4 {
                let a = i as f32 * PI / 2.0 + 0.5;
                let mut fin = Model::new();
                fin.taper(
                    V(0.36, -0.05, 0.05),
                    V(0.58, 0.10, 0.95),
                    [0.0, 0.48, 0.0, 0.0],
                    paint,
                );
                m.add(&fin.yaw(a));
            }
            // Riveted straps, a hatch and soot about the nozzle: a boiler
            // that happens to fly.
            for h in [0.72, 1.24, 1.50] {
                m.rod(z(h), z(h + 0.06), 0.556, IRON);
                for i in 0..14 {
                    let q = V(0.555, 0.0, h + 0.03).yaw(i as f32 * PI / 7.0);
                    m.ball(q, V(0.028, 0.028, 0.028), CHROME);
                }
            }
            for i in 0..3 {
                let q = V(0.60, 0.0, 0.0).yaw(i as f32 * PI / 1.5 + 0.15);
                m.rod(z(0.55) + q, z(1.62) + q.times(0.80), 0.045, COPPER);
            }
            s.sky = Sky::Storm;
            s.floor = Floor::None;
            s.skyline = Skyline::None;
            s.height = -0.22;
            s.bearing = 0.4;
            s.roll = 0.66;
            s.tight = 0.86;
            s.blasts = vec![(0.14, 0.86, 0.40, 0.12), (0.02, 0.55, 0.30, 0.75)];
            s.flares = vec![(0.24, 0.76, 0.42, WARM)];
        }
        "SlagPlating" => {
            // A tank with its new skin still running.
            let m0 = units::craft("KIANVIL").whole();
            m.add(&m0);
            for i in 0..34 {
                let q = |k: i32| noise(i, k, 19);
                let from = V(q(1) * 1.5 - 0.75, q(2) * 0.9 - 0.45, 3.0);
                let balls = m0.balls();
                if let Some((t, _, _)) = m0.trace(&balls, from, V(0.0, 0.0, -1.0)) {
                    let p = from - V(0.0, 0.0, t);
                    let r = 0.035 + 0.045 * q(3);
                    m.ball(p, V(r * 1.5, r * 1.2, r * 0.5), glow(1.0, 0.42, 0.08));
                }
            }
            s.sky = Sky::Inferno;
            s.height = 0.12;
            s.bearing = 0.5;
            s.tight = 1.08;
            s.blasts = vec![(0.62, 0.20, 0.42, 0.30)];
            s.flares = Vec::new();
        }
        "GrandChorus" => {
            // The organ speaks: a rank of great pipes, light roaring from
            // their throats.
            for i in 0..7 {
                let y = -1.26 + 0.42 * i as f32;
                let tall = [1.05, 1.45, 1.85, 2.20, 1.95, 1.50, 1.10][i];
                let tone = if i % 2 == 0 { COPPER } else { BRASS };
                m.cone(V(0.0, y, -0.2), V(0.0, y, 0.25), 0.05, 0.19, tone);
                m.rod(V(0.0, y, 0.25), V(0.0, y, tall), 0.19, tone);
                m.rod(V(0.0, y, tall - 0.14), V(0.0, y, tall), 0.225, HOUSE);
                m.rod(
                    V(0.0, y, tall),
                    V(0.0, y, tall + 0.02),
                    0.16,
                    glow(0.55, 1.0, 0.35),
                );
                // The mouth, lit from inside, under its lip.
                m.slab(
                    V(0.12, y - 0.11, 0.34),
                    V(0.09, 0.22, 0.17),
                    glow(0.45, 1.0, 0.30),
                );
                m.slab(V(0.13, y - 0.14, 0.50), V(0.11, 0.28, 0.05), tone.dim(1.3));
            }
            m.slab(V(-0.3, -1.6, 0.86), V(0.52, 3.2, 0.10), IRON);
            s.sky = Sky::Murk;
            s.skyline = Skyline::Spires;
            s.bearing = 0.52;
            s.height = -0.10;
            s.tight = 1.12;
            s.bolt = 0;
            s.flares = vec![(0.50, 0.10, 0.42, [0.20, 0.75, 0.18])];
        }
        _ => {
            // Far Whisper: a great ear of copper turned to the pale disc.
            m.cone(
                V(0.0, 0.0, 0.0),
                V(0.0, 0.0, 0.9),
                0.42,
                0.24,
                mat(0.18, 0.31, 0.28),
            );
            m.rod(V(0.0, 0.0, 0.84), V(0.0, 0.0, 0.94), 0.32, BRASS);
            let d = V(0.66, -0.52, 0.50).unit();
            let c = V(0.0, 0.0, 1.05);
            m.ball(c, V(0.24, 0.24, 0.24), BRASS);
            for (a, b, r0, r1) in [
                (0.1, 0.55, 0.10, 0.22),
                (0.5, 0.9, 0.20, 0.50),
                (0.88, 1.12, 0.48, 0.92),
            ] {
                m.cone(c + d.times(a), c + d.times(b), r0, r1, COPPER);
            }
            m.rod(c + d.times(1.11), c + d.times(1.14), 0.97, BRASS);
            m.rod(
                c + d.times(1.135),
                c + d.times(1.15),
                0.84,
                soft(0.02, 0.05, 0.03),
            );
            m.ball(
                c + d.times(1.12),
                V(0.16, 0.16, 0.16),
                glow(0.45, 1.0, 0.30),
            );
            s.sky = Sky::Verdigris;
            s.skyline = Skyline::Ruins;
            s.bearing = 0.20;
            s.height = -0.12;
            s.tight = 0.98;
            s.flares = vec![(0.62, 0.34, 0.30, [0.25, 1.0, 0.20])];
        }
    }
    (
        Star {
            model: m,
            flesh: None,
        },
        s,
    )
}

/// A piece of a side's wall, seen along its length.
fn wall(style: Style) -> Model {
    let mut m = Model::new();
    for i in 0..4 {
        m.add(&crate::terrain::wall_piece(style, 5, 0).at(V(0.0, i as f32, 0.0)));
    }
    m
}

/// Something to photograph.
enum Job {
    Building(usize, Role, usize),
    Wall(usize),
    Soldier(&'static str),
    Vehicle(&'static str, usize, usize),
    Power(String),
    Blank,
}

/// The one part that a crowded works is known by, as a star of its own.
fn close_up(role: &Role, style: Style, shot: &mut Shot) -> Option<Star> {
    let mut m = Model::new();
    let iron = mat(0.24, 0.24, 0.25).metal(0.7);
    let brick = soft(0.50, 0.30, 0.21).with(Pattern::Bricks(0.085));
    let fire = glow(1.0, 0.55, 0.16);
    let gold = mat(0.62, 0.40, 0.13).metal(1.0);
    match (role, style) {
        (Role::Gun, Style::Kiln) => {
            // The gun itself: a barrel like a chimney over a wall of bags.
            let d = V(0.36, -0.86, 0.36).unit();
            let foot = V(-0.35, 0.62, 0.78);
            let at = |k: f32| foot + d.times(k);
            m.rod(at(-0.35), at(0.55), 0.34, iron.dim(1.25));
            m.rod(at(0.50), at(0.66), 0.38, HOUSE);
            m.cone(at(0.60), at(1.75), 0.235, 0.185, iron.dim(1.5));
            for k in [0.95, 1.28] {
                m.rod(at(k), at(k + 0.07), 0.25, gold);
            }
            m.rod(at(1.70), at(2.02), 0.285, iron.dim(1.25));
            m.rod(at(2.0), at(2.035), 0.19, iron.dim(0.2));
            // Its shield, with the slit the crew look through.
            m.taper(
                V(-0.55, 0.05, 0.36),
                V(0.42, 1.15, 0.98),
                [0.02, 0.24, 0.10, 0.10],
                HOUSE,
            );
            m.slab(V(-0.32, 0.80, 1.02), V(0.32, 0.26, 0.07), iron.dim(0.2));
            for (y, z) in [(0.22, 0.50), (1.06, 0.50), (0.30, 1.18), (0.96, 1.18)] {
                m.ball(V(-0.10 - 0.14 * (z - 0.4), y, z), V(0.05, 0.05, 0.05), gold);
            }
            let bag = soft(0.42, 0.34, 0.22);
            for i in 0..14 {
                let row = i / 7;
                let y = -1.5 + 0.46 * (i % 7) as f32 + 0.23 * row as f32;
                m.boulder(
                    V(0.62 - 0.05 * row as f32, y, 0.10 + 0.24 * row as f32),
                    V(0.20, 0.26, 0.15),
                    i * 3,
                    bag.dim(0.85 + 0.3 * noise(i, 1, 9)),
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.24, -0.02, 1.0);
            shot.focus = Some((V(-0.2, -1.35, 0.0), V(0.2, 1.30, 1.95)));
            shot.sky = Sky::Storm;
            shot.off = 1.2;
            shot.blasts = vec![(0.16, 0.16, 0.20, 0.7)];
            shot.skyline = Skyline::Ruins;
        }
        (Role::Barracks, Style::Kiln) => {
            // Stokers fall in, masked, their eyes lit by the furnace.
            let coat = soft(0.26, 0.19, 0.14);
            let hose = mat(0.30, 0.31, 0.33).metal(0.7);
            for i in 0..3 {
                let c = V(-0.60 * i as f32, 0.92 * i as f32 - 0.56, 1.0);
                let to = |x: f32, y: f32, z: f32| c + V(x, y, z);
                // The helmet, a deep pot with a brim and a rim of rivets.
                m.ball(to(-0.02, 0.0, 0.16), V(0.44, 0.41, 0.40), HOUSE);
                m.rod(to(0.0, 0.0, 0.10), to(0.0, 0.0, 0.17), 0.50, HOUSE);
                m.block(
                    (to(-0.30, 0.0, 0.50), to(0.30, 0.0, 0.50)),
                    (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0)),
                    (0.04, 0.09),
                    (0.04, 0.09),
                    gold,
                );
                // The mask: two round panes, a snout and its hose.
                m.ball(to(0.04, 0.0, -0.10), V(0.32, 0.30, 0.34), iron.dim(0.9));
                for q in [-1.0, 1.0] {
                    let eye = to(0.29, 0.135 * q, -0.02);
                    m.rod(eye, eye + V(0.08, 0.02 * q, 0.0), 0.120, gold);
                    m.rod(
                        eye + V(0.05, 0.01 * q, 0.0),
                        eye + V(0.10, 0.02 * q, 0.0),
                        0.090,
                        glow(1.0, 0.62, 0.20),
                    );
                }
                m.rod(to(0.24, 0.0, -0.24), to(0.52, 0.0, -0.32), 0.125, hose);
                m.rod(to(0.50, 0.0, -0.31), to(0.56, 0.0, -0.33), 0.150, gold);
                m.ball(to(-0.08, 0.0, -0.78), V(0.46, 0.68, 0.46), coat);
                m.ball(to(-0.02, 0.56, -0.52), V(0.30, 0.25, 0.20), iron.dim(1.3));
                m.ball(to(-0.02, -0.56, -0.52), V(0.30, 0.25, 0.20), iron.dim(1.3));
                // A stoker's shovel stands at the shoulder like a rifle.
                m.rod(
                    to(0.12, -0.52, -1.0),
                    to(0.06, -0.52, 0.30),
                    0.045,
                    soft(0.42, 0.24, 0.12),
                );
                m.taper(
                    to(0.02, -0.68, 0.28),
                    V(0.06, 0.32, 0.46),
                    [0.0, 0.0, 0.09, 0.09],
                    mat(0.62, 0.65, 0.68).metal(1.0),
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.26, -0.06, 1.05);
            shot.focus = Some((V(-1.0, -0.98, 0.46), V(0.4, 1.00, 1.66)));
            (shot.off, shot.roll) = (1.1, 0.07);
            shot.sky = Sky::Dawn;
            shot.place = Place::Balloons;
            (shot.skyline, shot.mark) = (Skyline::None, None);
            shot.blasts.clear();
            shot.floor = Floor::None;
        }
        (Role::Mint, Style::Kiln) => {
            // A pyramid of ingots, the topmost still hot from the mould.
            for i in 0..3 {
                for j in 0..(3 - i) {
                    for d in 0..2 {
                        let at = V(
                            -0.96 + 0.66 * j as f32 + 0.33 * i as f32,
                            -0.66 + 0.68 * d as f32 + 0.02 * i as f32,
                            0.40 * i as f32,
                        );
                        let hot = if i == 2 { fire } else { gold };
                        m.taper(at, V(0.62, 0.60, 0.38), [0.10, 0.10, 0.07, 0.07], hot);
                        if i < 2 {
                            m.slab(at + V(0.17, 0.14, 0.365), V(0.28, 0.32, 0.03), HOUSE);
                        }
                        m.slab(
                            at + V(0.0, 0.0, -0.012),
                            V(0.62, 0.60, 0.016),
                            iron.dim(0.3),
                        );
                    }
                }
            }
            m.cone(V(-1.5, -1.5, 0.0), V(-1.5, -1.5, 3.4), 0.42, 0.30, brick);
            m.rod(V(-1.5, -1.5, 1.2), V(-1.5, -1.5, 1.4), 0.41, HOUSE);
            (shot.bearing, shot.height, shot.tight) = (0.98, 0.04, 1.10);
            shot.focus = Some((V(-0.96, -0.6, 0.12), V(1.0, 0.65, 1.30)));
            shot.sky = Sky::Forge;
            shot.flares = vec![(0.60, 0.16, 0.40, [1.5, 0.62, 0.14])];
            shot.off = 1.3;
        }
        (Role::Refinery, Style::Kiln) => {
            // The ladle tips and white-hot iron runs out over its lip.
            let up = V(0.0, 0.45, 0.89).unit();
            let c = V(0.0, 0.0, 1.10);
            let at = |k: f32| c + up.times(k);
            m.cone(
                at(-0.62),
                at(0.50),
                0.42,
                0.62,
                iron.with(Pattern::Hull(0.30)),
            );
            m.ball(at(-0.62), V(0.41, 0.41, 0.30), iron);
            m.rod(at(0.10), at(0.28), 0.625, HOUSE);
            m.rod(at(0.44), at(0.58), 0.68, iron.dim(1.3));
            m.rod(at(0.50), at(0.592), 0.55, fire);
            let lip = at(0.56) + V(0.0, 0.62, -0.30);
            m.rod(at(0.52) + V(0.0, 0.40, -0.19), lip, 0.16, iron.dim(1.2));
            let pour = [
                at(0.60) + V(0.0, 0.34, -0.14),
                lip + V(0.0, 0.10, 0.08),
                lip + V(0.0, 0.24, -0.35),
                lip + V(0.0, 0.29, -1.5),
            ];
            limb(&mut m, &pour, 0.14, 0.09, fire);
            for s in [-1.0, 1.0] {
                m.rod(at(0.18), at(0.18) + V(0.86 * s, 0.0, 0.0), 0.13, iron);
                m.rod(
                    at(0.18) + V(0.82 * s, 0.0, -0.1),
                    at(0.18) + V(0.82 * s, 0.0, 2.0),
                    0.075,
                    HAZARD,
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.72, 0.02, 1.0);
            shot.focus = Some((V(-0.75, -0.55, 0.42), V(0.75, 0.95, 1.95)));
            shot.sky = Sky::Forge;
            shot.off = 1.3;
        }
        (Role::Depot, Style::Choir) => {
            // Three jointed fingers stitch a torn plate with a needle of
            // light.
            let copper = mat(0.56, 0.29, 0.15).metal(1.0);
            let sap = glow(0.45, 1.0, 0.30);
            let shell = mat(0.16, 0.34, 0.30).metal(0.9);
            m.ball(V(-0.1, 0.0, -1.35), V(1.5, 2.0, 1.75), shell);
            for i in 0..5 {
                let y = -0.88 + 0.20 * i as f32;
                let z = 0.40 - 0.42 * y * y;
                m.rod(
                    V(0.10, y, z - 0.02),
                    V(0.52, y + 0.05, z - 0.10),
                    0.045,
                    gold,
                );
            }
            for i in 0..14 {
                let y = -1.0 + 0.085 * i as f32;
                m.ball(V(0.34, y, 0.375 - 0.42 * y * y), V(0.05, 0.05, 0.035), sap);
            }
            let tip = V(0.35, 0.16, 0.42);
            for (at, elbow) in [
                (V(-0.10, -0.55, 2.10), V(0.42, -0.62, 1.42)),
                (V(-0.20, 0.35, 2.20), V(0.60, 0.20, 1.60)),
                (V(-0.10, 1.05, 2.05), V(0.42, 0.98, 1.36)),
            ] {
                let hold = tip + V(0.02, (elbow.1 - 0.16) * 0.16, 0.50);
                limb(&mut m, &[at, elbow], 0.17, 0.15, copper);
                limb(&mut m, &[elbow, hold], 0.13, 0.055, iron.dim(1.9));
                m.ball(elbow, V(0.20, 0.20, 0.20), HOUSE);
            }
            m.cone(tip + V(0.0, 0.0, 0.80), tip, 0.085, 0.012, sap);
            m.rod(tip + V(0.0, 0.0, 0.62), tip + V(0.0, 0.0, 0.74), 0.13, gold);
            (shot.bearing, shot.height, shot.tight) = (0.24, 0.06, 1.04);
            shot.focus = Some((V(-0.1, -0.70, 0.15), V(0.4, 0.95, 1.62)));
            shot.sky = Sky::Dusk;
            shot.off = 1.2;
            shot.blasts.clear();
            shot.flares = vec![(0.52, 0.66, 0.20, [0.35, 1.1, 0.25])];
        }
        (Role::Depot, Style::Meridian) => {
            // A great jointed arm welds a hull in a shower of blue light.
            let steel = mat(0.46, 0.51, 0.57).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            let plate = steel.dim(0.62).with(Pattern::Hull(0.34));
            m.block(
                (V(0.1, 0.0, -0.30), V(0.1, 0.0, 0.28)),
                (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                (0.9, 1.9),
                (0.7, 1.6),
                plate,
            );
            m.rod(V(0.42, -1.5, 0.29), V(0.42, 0.52, 0.29), 0.035, cyan);
            let (a, b, c, tip) = (
                V(-0.35, -1.25, 0.2),
                V(-0.25, -0.90, 1.62),
                V(0.25, 0.52, 1.36),
                V(0.42, 0.56, 0.42),
            );
            m.rod(a, b, 0.24, steel);
            m.rod(b, c, 0.19, steel);
            m.rod(
                b + V(0.12, 0.08, 0.27),
                c + V(0.02, -0.12, 0.25),
                0.045,
                iron,
            );
            m.cone(c, tip + V(0.0, 0.0, 0.34), 0.17, 0.11, iron.dim(1.4));
            m.cone(tip + V(0.0, 0.0, 0.36), tip, 0.075, 0.025, gold);
            for (p, r) in [(b, 0.34), (c, 0.28)] {
                m.rod(p - V(0.30, 0.0, 0.0), p + V(0.30, 0.0, 0.0), r, HOUSE);
                m.rod(p + V(0.29, 0.0, 0.0), p + V(0.34, 0.0, 0.0), 0.5 * r, steel);
            }
            m.ball(tip, V(0.12, 0.12, 0.10), cyan);
            for i in 0..16 {
                let q = |k: i32| noise(i, k, 57);
                let a = PI * (0.06 + 0.88 * q(1));
                let far = 0.24 + 0.62 * q(2);
                let at = tip + V(0.1, a.cos() * far, 0.75 * a.sin() * far);
                m.ball(at, V(0.022, 0.022, 0.022), cyan);
            }
            (shot.bearing, shot.height, shot.tight) = (0.26, 0.05, 1.04);
            shot.focus = Some((V(-0.1, -1.15, 0.02), V(0.4, 1.05, 1.82)));
            shot.sky = Sky::Hangar;
            shot.off = 1.2;
            shot.blasts.clear();
            shot.flares = vec![(0.68, 0.66, 0.34, [0.35, 1.0, 1.3])];
        }
        (Role::Mint, Style::Meridian) => {
            m = role.model(style, 0.1);
            crystals(&mut m, V(0.95, 0.95, 0.42), 1.0, ORE, 9);
            // Current leaps from the hoops into the ore.
            for i in 0..5 {
                let q = |k: i32| noise(i, k, 63);
                let a = i as f32 * 1.35;
                let mut p = V(
                    0.95 + 0.62 * a.cos(),
                    0.95 + 0.62 * a.sin(),
                    1.05 + 0.3 * q(1),
                );
                let end = V(
                    0.95 + 0.10 * a.cos(),
                    0.95 + 0.10 * a.sin(),
                    0.85 + 0.3 * q(2),
                );
                for j in 1..5 {
                    let k = j as f32 / 4.0;
                    let w = 0.16 * (1.0 - k);
                    let n = p
                        + (end - p).times(1.0 / (5 - j) as f32)
                        + V(
                            w * (q(j + 3) - 0.5),
                            w * (q(j + 9) - 0.5),
                            w * (q(j + 15) - 0.5),
                        );
                    m.rod(p, n, 0.020, glow(0.55, 1.0, 1.0));
                    p = n;
                }
            }
            (shot.bearing, shot.height, shot.tight) = (0.66, 0.0, 1.0);
            shot.focus = Some((V(0.45, 0.45, 0.36), V(1.45, 1.45, 1.20)));
            shot.sky = Sky::Night;
            shot.off = 1.2;
        }
        (Role::Refinery, Style::Meridian) => {
            // A round lock stands open on a hoard of ore.
            let steel = mat(0.46, 0.51, 0.57).metal(1.0);
            let hub = |x: f32| V(x, 0.0, 1.0);
            let round = |r: f32, a: f32| V(0.0, r * a.cos(), r * a.sin());
            m.rod(hub(-0.75), hub(-0.45), 1.02, iron.dim(0.35));
            ring(
                &mut m,
                hub(0.0),
                (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0)),
                1.06,
                0.20,
                steel,
            );
            ring(
                &mut m,
                hub(0.19),
                (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0)),
                1.04,
                0.085,
                HOUSE,
            );
            ring(
                &mut m,
                hub(0.10),
                (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0)),
                0.86,
                0.035,
                glow(0.35, 1.0, 0.95),
            );
            for i in 0..12 {
                let at = hub(0.16) + round(1.19, i as f32 * TAU / 12.0);
                m.ball(at, V(0.075, 0.075, 0.075), iron);
            }
            crystals(&mut m, V(0.25, -0.05, 0.25), 1.60, ORE.dim(1.25), 9);
            crystals(&mut m, V(0.45, 0.40, 0.05), 1.0, ORE.dim(1.25), 4);
            // The hoard shines from within.
            m.ball(
                V(-0.42, -0.1, 0.75),
                V(0.06, 0.62, 0.62),
                glow(1.0, 0.72, 0.25),
            );
            // Its door, swung aside.
            m.rod(
                V(0.62, 1.30, 1.0),
                V(0.78, 1.36, 1.0),
                0.86,
                steel.with(Pattern::Hull(0.40)),
            );
            m.rod(V(0.76, 1.355, 1.0), V(0.86, 1.39, 1.0), 0.30, HOUSE);
            (shot.bearing, shot.height, shot.tight) = (0.20, 0.0, 1.06);
            shot.focus = Some((V(-0.1, -0.95, 0.10), V(0.2, 1.10, 1.95)));
            shot.sky = Sky::Storm;
            shot.off = 1.2;
            shot.blasts.clear();
        }
        (Role::Refinery, Style::Choir) => {
            // One great retort, and what drips from its beak.
            let copper = mat(0.56, 0.29, 0.15).metal(1.0);
            let sap = glow(0.45, 1.0, 0.30);
            m.ball(V(0.0, -0.35, 1.15), V(0.68, 0.68, 0.66), copper);
            for k in [-0.24, 0.24] {
                m.rod(
                    V(0.0, -0.35, 1.13 + k),
                    V(0.0, -0.35, 1.19 + k),
                    0.665,
                    gold.dim(0.8),
                );
            }
            m.rod(V(0.0, -0.35, 1.05), V(0.0, -0.35, 1.25), 0.70, HOUSE);
            limb(
                &mut m,
                &[
                    V(0.0, -0.30, 1.70),
                    V(0.05, 0.10, 2.02),
                    V(0.10, 0.62, 1.72),
                    V(0.12, 0.98, 1.10),
                ],
                0.34,
                0.12,
                copper,
            );
            m.rod(V(0.12, 0.98, 0.98), V(0.12, 0.98, 1.10), 0.16, gold);
            m.rod(V(0.12, 0.98, 0.62), V(0.12, 0.98, 1.0), 0.055, sap);
            m.ball(V(0.12, 0.98, 0.34), V(0.36, 0.36, 0.34), sap);
            m.rod(V(0.12, 0.98, 0.30), V(0.12, 0.98, 0.36), 0.375, gold);
            m.cone(V(0.0, -0.35, 0.0), V(0.0, -0.35, 0.60), 0.50, 0.40, iron);
            m.ball(V(0.42, -0.30, 0.42), V(0.20, 0.20, 0.20), fire);
            (shot.bearing, shot.height, shot.tight) = (0.28, 0.0, 1.06);
            shot.focus = Some((V(-0.2, -0.90, 0.25), V(0.2, 1.20, 2.05)));
            shot.sky = Sky::Vault;
            shot.off = 1.2;
            shot.blasts.clear();
        }
        (Role::Dock, Style::Kiln) => {
            // The hook of the great crane, as big as a boat, with the
            // chain that carries it.
            let dark = iron.dim(1.35);
            let y = |y: f32, z: f32| V(0.0, y, z);
            for q in [-0.30, 0.30] {
                m.rod(y(q, 2.0), y(q * 0.8, 4.2), 0.045, dark);
                m.rod(y(q * 0.4, 2.0), y(q * 0.3, 4.2), 0.045, dark);
            }
            // The block with its two wheels.
            m.slab(V(-0.20, -0.52, 1.52), V(0.40, 1.04, 0.62), HOUSE);
            m.slab(V(-0.215, -0.54, 1.46), V(0.43, 1.08, 0.14), HAZARD);
            m.rod(V(-0.26, 0.0, 1.86), V(0.26, 0.0, 1.86), 0.26, dark);
            m.rod(V(-0.29, 0.0, 1.86), V(0.29, 0.0, 1.86), 0.10, gold);
            m.rod(y(0.0, 1.10), y(0.0, 1.50), 0.13, dark);
            m.rod(y(0.0, 1.22), y(0.0, 1.32), 0.20, gold);
            limb(
                &mut m,
                &[
                    y(0.0, 1.12),
                    y(0.05, 0.92),
                    y(0.30, 0.70),
                    y(0.38, 0.42),
                    y(0.22, 0.14),
                    y(-0.08, 0.05),
                    y(-0.36, 0.16),
                    y(-0.47, 0.42),
                ],
                0.20,
                0.12,
                iron.dim(1.7),
            );
            m.cone(y(-0.47, 0.42), y(-0.50, 0.68), 0.12, 0.02, iron.dim(1.7));
            // The warship it fits out lies behind it.
            let ship = units::craft("KIDREAD").scale(1.7).whole().yaw(0.95);
            m.add(&ship.at(V(-1.75, 0.15, 0.02)));
            (shot.bearing, shot.height, shot.tight) = (0.42, 0.02, 1.02);
            shot.focus = Some((V(-0.2, -0.75, 0.0), V(0.2, 0.75, 2.05)));
            shot.floor = Floor::Water;
            shot.sky = Sky::Dawn;
            shot.off = 1.2;
            shot.blasts.clear();
        }
        (Role::Dock, Style::Meridian) => {
            // An anchor as tall as a house comes up out of the sea.
            let steel = mat(0.50, 0.55, 0.61).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            let (y, z) = (V(0.0, 1.0, 0.0), V(0.0, 0.0, 1.0));
            m.cone(z.times(0.30), z.times(1.62), 0.17, 0.12, steel);
            m.rod(z.times(0.62), z.times(0.92), 0.19, HOUSE);
            for q in [-1.0, 1.0] {
                // The arms sweep up to their flukes.
                let arm: Vec<V> = (0..=9)
                    .map(|i| {
                        let a = i as f32 / 9.0 * 1.25;
                        V(0.0, q * 0.98 * a.sin(), 1.16 - 0.96 * a.cos())
                    })
                    .collect();
                limb(&mut m, &arm, 0.17, 0.12, steel);
                let tip = arm[9];
                m.block(
                    (tip - z.times(0.26) - y.times(0.10 * q), tip + z.times(0.40)),
                    (V(1.0, 0.0, 0.0), y),
                    (0.30, 0.10),
                    (0.03, 0.03),
                    HOUSE,
                );
            }
            m.rod(
                z.times(1.42) - y.times(0.58),
                z.times(1.42) + y.times(0.58),
                0.085,
                steel,
            );
            for q in [-1.0, 1.0] {
                m.ball(z.times(1.42) + y.times(0.58 * q), V(0.13, 0.13, 0.13), cyan);
            }
            ring(&mut m, z.times(1.84), (y, z), 0.24, 0.070, steel);
            for i in 0..5 {
                let c = z.times(2.16 + 0.30 * i as f32);
                let x = if i % 2 == 0 { V(1.0, 0.0, 0.0) } else { y };
                ring(&mut m, c, (x, z), 0.17, 0.062, iron.dim(1.5));
            }
            (shot.bearing, shot.height, shot.tight) = (0.42, -0.02, 1.04);
            shot.focus = Some((V(-0.2, -1.00, -0.10), V(0.2, 1.00, 2.06)));
            shot.floor = Floor::Water;
            shot.sky = Sky::Dawn;
            (shot.off, shot.roll) = (1.2, -0.12);
            shot.blasts.clear();
        }
        (Role::Radar, Style::Kiln) => {
            m = role.model(style, 0.1);
            (shot.bearing, shot.height, shot.tight) = (1.20, -0.06, 1.05);
            // The slotted array and the head of its mast.
            shot.focus = Some((V(0.72, 0.15, 1.16), V(1.98, 1.25, 2.02)));
            shot.sky = Sky::Dusk;
            shot.off = 1.2;
        }
        (Role::Factory, Style::Kiln) => {
            // The turret comes down on its chains to a hull still hot from
            // the furnace.
            let craft = units::craft("KIANVIL").scale(1.25);
            for part in &craft.body {
                m.add(&part.model);
            }
            let chain = mat(0.50, 0.50, 0.52).metal(1.0);
            let up = V(-0.06, 0.0, 0.34);
            for part in [&craft.turret, &craft.barrel].into_iter().flatten() {
                m.add(&part.clone().at(up));
            }
            let hook = V(-0.05, 0.0, 2.30);
            for (x, y) in [(-0.42, -0.36), (-0.42, 0.36), (0.32, -0.32), (0.32, 0.32)] {
                m.rod(V(x, y, 1.05), hook, 0.030, chain);
            }
            m.slab(hook + V(-0.22, -0.26, 0.0), V(0.44, 0.52, 0.34), HOUSE);
            // The glow of the open ring under it.
            m.rod(
                V(-0.08, 0.0, 0.55),
                V(-0.08, 0.0, 0.63),
                0.36,
                glow(1.0, 0.56, 0.16),
            );
            for i in 0..18 {
                let q = |k: i32| noise(i, k, 57);
                let a = TAU * q(1);
                let far = 0.45 + 0.45 * q(2);
                m.ball(
                    V(-0.08 + a.cos() * far, a.sin() * far, 0.70 + 0.34 * q(3)),
                    V(0.020, 0.020, 0.020),
                    glow(1.0, 0.85, 0.45),
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.50, 0.0, 1.02);
            shot.focus = Some((V(-0.20, -0.66, 0.02), V(1.00, 0.66, 1.34)));
            (shot.sky, shot.skyline) = (Sky::Dawn, Skyline::Works);
            shot.off = 1.3;
            shot.blasts.clear();
            shot.flares.clear();
        }
        (Role::Factory, Style::Meridian) => {
            // Arms of steel weld the armour of a tank that already floats.
            let steel = mat(0.52, 0.57, 0.63).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            let tank = units::craft("MEHALO").scale(1.30).whole();
            m.add(&tank.at(V(0.0, 0.0, 0.10)));
            let at = |x: f32, y: f32, h: f32| V(x, y, h + 0.10);
            let (a, b, c) = (
                at(-0.55, 1.25, 1.95),
                at(-0.05, 0.98, 1.30),
                at(0.22, 0.48, 0.84),
            );
            m.rod(a, b, 0.20, HOUSE);
            m.ball(b, V(0.27, 0.27, 0.27), steel);
            m.cone(b, c + (b - c).times(0.22), 0.17, 0.12, steel);
            m.cone(c + (b - c).times(0.24), c, 0.13, 0.02, iron.dim(1.4));
            m.ball(c, V(0.07, 0.07, 0.07), glow(0.85, 1.0, 1.0));
            m.rod(V(0.0, 0.0, -0.10), V(0.0, 0.0, -0.02), 1.25, steel.dim(0.5));
            m.rod(V(0.0, 0.0, -0.06), V(0.0, 0.0, 0.0), 1.10, cyan);
            m.rod(V(0.0, 0.0, -0.04), V(0.0, 0.0, 0.02), 0.98, steel.dim(0.4));
            (shot.bearing, shot.height, shot.tight) = (0.62, 0.04, 1.04);
            shot.focus = Some((V(-0.45, -0.62, 0.10), V(0.85, 0.95, 1.52)));
            shot.sky = Sky::Inferno;
            (shot.off, shot.roll) = (1.2, 0.10);
            shot.blasts.clear();
            shot.flares = vec![(0.52, 0.46, 0.26, [0.45, 0.95, 1.1])];
        }
        (Role::Radar, Style::Meridian) => {
            // Its call goes out in rings of light across the night.
            m = role.model(style, 0.1);
            let (lo, hi) = m.bounds().unwrap_or((V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0)));
            let d = V(0.70, -0.30, 0.64).unit();
            let side = V(0.30, 0.70, 0.0).unit();
            let up = V(
                d.1 * side.2 - d.2 * side.1,
                d.2 * side.0 - d.0 * side.2,
                d.0 * side.1 - d.1 * side.0,
            );
            let c = V(
                0.5 * (lo.0 + hi.0),
                0.5 * (lo.1 + hi.1),
                lo.2 + 0.72 * (hi.2 - lo.2),
            );
            for (i, r) in [0.22, 0.40, 0.58].into_iter().enumerate() {
                let at = c + d.times(0.80 + 0.30 * i as f32);
                ring(
                    &mut m,
                    at,
                    (side, up),
                    r,
                    0.038 - 0.006 * i as f32,
                    glow(0.35, 1.0, 0.95),
                );
            }
            shot.sky = Sky::Dusk;
            shot.skyline = Skyline::Hills;
            shot.blasts.clear();
            (shot.bearing, shot.height, shot.tight) = (0.95, -0.10, 1.22);
            shot.focus = Some((c - V(0.75, 0.95, 0.62), c + V(1.15, 0.75, 1.25)));
            shot.off = 1.2;
        }
        (Role::Yard, Style::Meridian) => {
            // The great dome from its forecourt, its gate thrown open.
            let steel = mat(0.52, 0.56, 0.61).metal(1.0);
            let cyan = glow(0.45, 0.95, 1.0);
            let up = V(0.0, 0.0, 1.0);
            m.ball(up.times(0.30), V(1.20, 1.20, 1.16), steel);
            m.rod(up.times(0.04), up.times(0.34), 1.25, steel);
            m.rod(up.times(0.30), up.times(0.42), 1.28, HOUSE);
            for i in 0..12 {
                // Ribs run up the dome to a crown.
                let a = i as f32 * TAU / 12.0 + 0.13;
                let rib: Vec<V> = (1..=8)
                    .map(|k| {
                        let h = k as f32 / 8.0 * 1.42;
                        V(
                            1.22 * a.cos() * h.cos(),
                            1.22 * a.sin() * h.cos(),
                            0.30 + 1.18 * h.sin(),
                        )
                    })
                    .collect();
                limb(&mut m, &rib, 0.040, 0.030, iron.dim(1.3));
            }
            m.rod(up.times(1.42), up.times(1.56), 0.30, HOUSE);
            m.cone(up.times(1.56), up.times(1.95), 0.16, 0.05, steel);
            m.ball(up.times(1.98), V(0.09, 0.09, 0.09), cyan);
            // The gate stands out of it, tall and full of light.
            let x = V(1.0, 0.0, 0.0);
            let axes = (V(0.0, 1.0, 0.0), up);
            let c = up.times(0.30);
            m.rod(c + x.times(0.7), c + x.times(1.30), 0.44, steel);
            ring(&mut m, c + x.times(1.31), axes, 0.42, 0.075, HOUSE);
            ring(&mut m, c + x.times(1.32), axes, 0.32, 0.035, cyan);
            m.rod(c + x.times(1.20), c + x.times(1.305), 0.36, iron.dim(0.35));
            m.ball(c + x.times(1.25), V(0.12, 0.16, 0.16), cyan);
            let _ = gold;
            m.rod(V(0.95, 1.12, -0.1), V(0.95, 1.12, 0.55), 0.10, HOUSE);
            m.ball(V(0.95, 1.12, 0.62), V(0.13, 0.13, 0.13), cyan);
            (shot.bearing, shot.height, shot.tight) = (0.30, 0.02, 1.0);
            shot.focus = Some((V(-0.9, -1.30, -0.10), V(1.3, 1.30, 2.05)));
            (shot.off, shot.roll) = (1.0, 0.0);
            (shot.sky, shot.skyline) = (Sky::Night, Skyline::None);
            shot.blasts.clear();
            shot.flares = vec![(0.62, 0.58, 0.20, [0.12, 0.4, 0.6])];
        }
        (Role::Barracks, Style::Meridian) => {
            // A rank of Wardens, visors lit, rifles at the shoulder.
            let steel = mat(0.56, 0.60, 0.65).metal(1.0);
            let cyan = glow(0.40, 0.95, 1.0);
            let navy = soft(0.16, 0.21, 0.28);
            for i in 0..4 {
                let c = V(-0.62 * i as f32, 0.86 * i as f32 - 0.62, 1.0);
                let to = |x: f32, y: f32, z: f32| c + V(x, y, z);
                m.ball(to(0.0, 0.0, 0.10), V(0.40, 0.36, 0.38), steel);
                m.block(
                    (to(-0.10, 0.0, 0.40), to(-0.02, 0.0, 0.54)),
                    (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                    (0.30, 0.05),
                    (0.16, 0.03),
                    HOUSE,
                );
                m.ball(to(0.03, 0.0, -0.13), V(0.31, 0.27, 0.32), iron.dim(0.8));
                for k in -4..=4 {
                    let a = k as f32 * 0.20;
                    m.ball(
                        to(0.385 * a.cos(), 0.36 * a.sin(), 0.02),
                        V(0.055, 0.075, 0.060),
                        cyan,
                    );
                }
                for q in [-1.0, 1.0] {
                    m.rod(
                        to(0.24, 0.10 * q, -0.22),
                        to(0.42, 0.19 * q, -0.30),
                        0.085,
                        steel,
                    );
                }
                m.ball(to(-0.06, 0.0, -0.72), V(0.42, 0.62, 0.42), navy);
                m.ball(to(-0.02, -0.50, -0.50), V(0.27, 0.24, 0.23), HOUSE);
                m.ball(to(-0.02, 0.50, -0.50), V(0.27, 0.24, 0.23), HOUSE);
                // The rifle stands up before the shoulder.
                m.rod(
                    to(0.24, -0.46, -0.95),
                    to(0.16, -0.46, 0.42),
                    0.070,
                    iron.dim(1.3),
                );
                m.rod(to(0.17, -0.46, 0.30), to(0.15, -0.46, 0.62), 0.042, steel);
                m.ball(to(0.15, -0.46, 0.64), V(0.05, 0.05, 0.07), cyan);
                m.ball(to(0.27, -0.42, -0.42), V(0.12, 0.13, 0.11), iron.dim(0.6));
            }
            (shot.bearing, shot.height, shot.tight) = (0.30, -0.06, 1.05);
            shot.focus = Some((V(-1.2, -1.05, 0.48), V(0.4, 1.05, 1.62)));
            (shot.off, shot.roll) = (1.1, -0.08);
            shot.sky = Sky::Night;
            shot.place = Place::Raid;
            (shot.skyline, shot.mark) = (Skyline::None, None);
            shot.blasts.clear();
            shot.floor = Floor::None;
        }
        (Role::Heavy, Style::Meridian) => {
            // The cut stone itself between its rings, throwing its beam.
            let steel = mat(0.52, 0.56, 0.61).metal(1.0);
            let c = V(0.0, 0.0, 1.0);
            for (k, r, h) in [(0.0f32, 0.46, 0.98), (0.52, 0.42, 0.82)] {
                let (x, y) = (V(k.cos(), k.sin(), 0.0), V(-k.sin(), k.cos(), 0.0));
                let up = V(0.0, 0.0, h);
                let glass = mat(0.30, 0.78, 0.92).metal(0.9);
                m.block((c, c + up), (x, y), (r, r), (0.02, 0.02), glass);
                m.block((c, c - up.times(0.75)), (x, y), (r, r), (0.02, 0.02), glass);
            }
            m.ball(c, V(0.10, 0.10, 0.20), glow(0.75, 1.0, 1.0));
            let (x, y) = (V(1.0, 0.0, 0.22).unit(), V(0.0, 1.0, 0.0));
            ring(&mut m, c, (x, y), 0.92, 0.085, HOUSE);
            ring(&mut m, c, (x, y), 0.80, 0.030, glow(0.4, 0.9, 1.0));
            let (x, y) = (V(0.2, 0.9, 0.42).unit(), V(0.0, -0.42, 0.9).unit());
            ring(&mut m, c, (x, y), 1.12, 0.050, steel);
            for i in 0..4 {
                let a = i as f32 * TAU / 4.0 + 0.6;
                let foot = V(0.62 * a.cos(), 0.62 * a.sin(), -0.35);
                let knee = V(0.86 * a.cos(), 0.86 * a.sin(), 0.42);
                m.rod(foot, knee, 0.085, steel);
                m.rod(knee, V(0.36 * a.cos(), 0.36 * a.sin(), 0.60), 0.060, steel);
                m.ball(knee, V(0.12, 0.12, 0.12), iron.dim(1.4));
            }
            m.cone(V(0.0, 0.0, -1.2), V(0.0, 0.0, 0.30), 0.62, 0.38, steel);
            m.rod(V(0.0, 0.0, 0.02), V(0.0, 0.0, 0.16), 0.47, HOUSE);
            let d = V(0.55, -0.80, 0.34).unit();
            m.rod(c, c + d.times(5.0), 0.085, glow(0.75, 1.0, 1.0));
            (shot.bearing, shot.height, shot.tight) = (0.28, -0.08, 1.04);
            shot.focus = Some((V(-0.4, -0.98, 0.10), V(0.4, 0.98, 1.92)));
            (shot.off, shot.roll) = (1.1, -0.20);
            (shot.sky, shot.skyline) = (Sky::Dusk, Skyline::None);
            shot.mark = None;
            shot.flares = vec![(0.98, 0.20, 0.30, [0.25, 0.8, 1.0])];
            shot.blasts.clear();
        }
        (Role::Depot, Style::Kiln) => {
            // A spanner as long as a truck bites on a glowing nut.
            let steel = mat(0.62, 0.66, 0.70).metal(1.0);
            let c = V(0.0, 0.30, 0.98);
            let d = V(0.0, -0.80, 0.60).unit();
            let n = V(0.0, 0.60, 0.80);
            let front = V(1.0, 0.0, 0.0);
            // The plate it is screwed to, with its rivets.
            m.slab(
                V(-0.62, -2.6, -0.6),
                V(0.40, 5.2, 3.2),
                iron.with(Pattern::Hull(0.7)),
            );
            for i in 0..14 {
                let y = -2.1 + 0.33 * i as f32;
                for z in [0.12, 2.0] {
                    m.ball(V(-0.21, y, z), V(0.05, 0.07, 0.07), steel);
                }
            }
            m.slab(V(-0.24, -2.6, 0.30), V(0.05, 5.2, 0.26), HOUSE);
            // The nut: three boxes across each other make six sides.
            for i in 0..3 {
                let a = i as f32 * PI / 3.0 + 0.92;
                let u = V(0.0, a.cos(), a.sin());
                let w = V(0.0, -a.sin(), a.cos());
                m.block(
                    (c - front.times(0.22), c + front.times(0.14)),
                    (u, w),
                    (0.36, 0.208),
                    (0.36, 0.208),
                    soft(0.98, 0.42, 0.10),
                );
            }
            m.rod(c, c + front.times(0.30), 0.20, iron.dim(1.4));
            // The jaws, the neck and the long handle.
            for q in [-1.0, 1.0] {
                m.block(
                    (
                        c + n.times(0.56 * q) + d.times(0.40),
                        c + n.times(0.54 * q) - d.times(0.44),
                    ),
                    (front, n),
                    (0.15, 0.15),
                    (0.13, 0.11),
                    steel,
                );
            }
            m.block(
                (c + d.times(0.40), c + d.times(0.80)),
                (front, n),
                (0.16, 0.71),
                (0.14, 0.28),
                steel,
            );
            m.block(
                (c + d.times(0.70), c + d.times(3.2)),
                (front, n),
                (0.13, 0.21),
                (0.13, 0.17),
                steel,
            );
            m.block(
                (c + d.times(0.92), c + d.times(1.30)),
                (front, n),
                (0.15, 0.235),
                (0.15, 0.23),
                HOUSE,
            );
            // Sparks jump from the nut.
            for i in 0..22 {
                let q = |k: i32| noise(i, k, 83);
                let a = TAU * q(1);
                let far = 0.45 + 0.60 * q(2);
                m.ball(
                    c + V(0.30 + 0.3 * q(3), a.cos() * far, a.sin() * far),
                    V(0.022, 0.022, 0.022),
                    glow(1.0, 0.85, 0.45),
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.36, -0.10, 1.08);
            shot.focus = Some((V(-0.1, -1.75, 0.10), V(0.2, 0.95, 2.20)));
            (shot.off, shot.roll) = (1.1, 0.06);
            shot.sky = Sky::Inferno;
            shot.blasts.clear();
            shot.flares = vec![(0.42, 0.42, 0.14, [0.5, 0.2, 0.05])];
        }
        (Role::Dock, Style::Choir) => {
            // A brass screw like a flower, at the stern of what is grown here.
            let hull = mat(0.18, 0.33, 0.29).metal(0.8);
            let copper = mat(0.56, 0.31, 0.17).metal(1.0);
            let green = glow(0.42, 1.0, 0.28);
            let c = V(0.0, 0.0, 0.98);
            m.ball(c - V(2.1, 0.0, 0.0), V(2.0, 0.92, 0.86), hull);
            for i in 0..4 {
                let x = -0.75 - 0.42 * i as f32;
                let r = (1.0 - ((x + 2.1) / 2.0).powi(2)).max(0.0).sqrt();
                m.rod(
                    c + V(x - 0.05, 0.0, 0.0),
                    c + V(x + 0.05, 0.0, 0.0),
                    0.93 * r,
                    gold,
                );
            }
            // Fins above and below, lit along the edge.
            for q in [-1.0, 1.0] {
                m.block(
                    (c + V(-1.0, 0.0, 0.30 * q), c + V(-0.72, 0.0, 1.30 * q)),
                    (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                    (0.50, 0.07),
                    (0.22, 0.03),
                    HOUSE,
                );
            }
            m.cone(
                c - V(0.30, 0.0, 0.0),
                c + V(0.02, 0.0, 0.0),
                0.34,
                0.24,
                copper,
            );
            m.rod(c, c + V(0.16, 0.0, 0.0), 0.24, gold);
            m.ball(c + V(0.17, 0.0, 0.0), V(0.15, 0.20, 0.20), copper);
            m.ball(c + V(0.28, 0.0, 0.0), V(0.07, 0.08, 0.08), green);
            for i in 0..5 {
                let a = i as f32 * TAU / 5.0 + 0.35;
                let out = V(0.0, a.cos(), a.sin());
                let turn = V(0.55, -0.83 * a.sin(), 0.83 * a.cos()).unit();
                let thin = V(0.83, 0.55 * a.sin(), -0.55 * a.cos()).unit();
                let at = |k: f32| c + out.times(k) + V(0.06, 0.0, 0.0);
                for (p, q, w0, w1) in [
                    (0.16, 0.46, 0.12, 0.31),
                    (0.46, 0.78, 0.31, 0.34),
                    (0.78, 1.00, 0.34, 0.20),
                ] {
                    m.block((at(p), at(q)), (turn, thin), (w0, 0.035), (w1, 0.028), gold);
                }
            }
            (shot.bearing, shot.height, shot.tight) = (0.34, 0.02, 1.0);
            shot.focus = Some((V(-0.3, -1.06, 0.06), V(0.2, 1.06, 1.94)));
            (shot.off, shot.roll) = (1.1, 0.10);
            shot.sky = Sky::Storm;
            shot.skyline = Skyline::None;
            shot.floor = Floor::Water;
            shot.blasts.clear();
            shot.flares.clear();
        }
        (Role::Pad, Style::Meridian) => {
            // The Swift lifts off the ring on a column of light.
            let steel = mat(0.34, 0.38, 0.43).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            m.rod(V(0.0, 0.0, -0.10), V(0.0, 0.0, 0.0), 1.45, steel.dim(0.7));
            m.rod(V(0.0, 0.0, -0.02), V(0.0, 0.0, 0.03), 1.28, HOUSE);
            m.rod(V(0.0, 0.0, 0.0), V(0.0, 0.0, 0.05), 1.14, cyan);
            m.rod(V(0.0, 0.0, 0.0), V(0.0, 0.0, 0.07), 1.02, steel.dim(0.5));
            for i in 0..10 {
                let a = i as f32 * std::f32::consts::TAU / 10.0;
                let p = V(1.36 * a.cos(), 1.36 * a.sin(), 0.0);
                m.rod(p, p + V(0.0, 0.0, 0.12), 0.07, cyan);
            }
            let craft = units::craft("MESWIFT").scale(1.45).whole();
            m.add(&craft.at(V(0.0, 0.0, 0.42)));
            (shot.bearing, shot.height, shot.tight) = (0.56, 0.10, 1.04);
            shot.focus = Some((V(-0.85, -1.00, 0.35), V(1.05, 1.00, 1.90)));
            shot.off = 1.3;
            shot.flares = vec![(0.50, 0.72, 0.42, [0.10, 0.62, 0.66])];
        }
        (Role::Gun, Style::Meridian) => {
            // The bolt gun swings its muzzle past the camera and fires.
            let steel = mat(0.46, 0.50, 0.55).metal(0.9);
            let dark = mat(0.13, 0.15, 0.18).metal(0.7);
            let cyan = glow(0.45, 1.0, 1.0);
            let aim = V(1.0, -0.05, 0.10).unit();
            let at = |x: f32| V(0.0, 0.0, 1.0) + aim.times(x);
            m.cone(V(0.0, 0.0, -0.5), V(0.0, 0.0, 0.45), 0.95, 0.62, steel);
            m.rod(V(0.0, 0.0, 0.42), V(0.0, 0.0, 0.52), 0.70, cyan);
            for s in [-1.0, 1.0] {
                m.slab(V(-0.42, 0.50 * s - 0.11, 0.45), V(0.72, 0.22, 0.75), HOUSE);
                m.rod(
                    V(-0.05, 0.58 * s, 1.0),
                    V(-0.05, 0.70 * s, 1.0),
                    0.17,
                    steel,
                );
            }
            m.cone(at(-1.0), at(-0.55), 0.26, 0.42, dark);
            m.rod(at(-0.55), at(0.30), 0.42, steel);
            m.rod(at(-0.20), at(0.10), 0.44, HOUSE);
            m.rod(at(0.25), at(1.70), 0.17, cyan);
            for i in 0..4 {
                let x = 0.40 + 0.33 * i as f32;
                m.rod(at(x), at(x + 0.19), 0.40 - 0.025 * i as f32, dark);
                m.rod(at(x + 0.19), at(x + 0.23), 0.36 - 0.025 * i as f32, steel);
            }
            m.cone(at(1.66), at(1.84), 0.27, 0.36, steel);
            m.rod(at(1.83), at(1.86), 0.25, cyan);
            (shot.bearing, shot.height, shot.tight) = (0.62, -0.06, 1.10);
            shot.focus = Some((V(-0.70, -0.60, 0.42), V(1.80, 0.60, 1.62)));
            (shot.off, shot.roll) = (1.15, -0.10);
            (shot.sky, shot.skyline, shot.mark) = (Sky::Night, Skyline::None, None);
            shot.place = Place::Raid;
            shot.blasts.clear();
        }
        (Role::Flak, Style::Meridian) => {
            // One dart leaps from the rack; its sisters wait their turn.
            let shell = mat(0.66, 0.69, 0.72).metal(0.6);
            let dark = mat(0.13, 0.15, 0.18).metal(0.7);
            let up = V(0.36, -0.28, 0.90).unit();
            let side = V(0.0, 1.0, 0.0).cross(up).unit();
            let dart = |m: &mut Model, foot: V, k: f32| {
                let at = |x: f32| foot + up.times(x * k);
                m.rod(at(0.0), at(1.35), 0.17 * k, shell);
                m.rod(at(0.22), at(0.50), 0.18 * k, HOUSE);
                m.rod(at(1.05), at(1.12), 0.18 * k, dark);
                m.cone(at(1.34), at(1.86), 0.17 * k, 0.02, HOUSE);
                m.ball(
                    at(1.84),
                    V(0.055, 0.055, 0.055).times(k),
                    glow(0.5, 1.0, 1.0),
                );
                for d in [side, side.times(-1.0), side.cross(up), up.cross(side)] {
                    m.cone(
                        at(0.34) + d.times(0.12 * k),
                        at(-0.10) + d.times(0.42 * k),
                        0.03,
                        0.05,
                        dark,
                    );
                    m.cone(
                        at(0.10) + d.times(0.12 * k),
                        at(-0.10) + d.times(0.42 * k),
                        0.03,
                        0.05,
                        dark,
                    );
                }
            };
            for (y, x) in [(-0.62, -0.30), (0.95, -0.30)] {
                let foot = V(x, y, 0.0);
                dart(&mut m, foot, 0.92);
                m.rod(foot - up.times(0.4), foot + up.times(0.62), 0.27, dark);
                m.rod(foot + up.times(0.52), foot + up.times(0.64), 0.30, HOUSE);
            }
            let first = V(0.30, 0.18, 0.62);
            dart(&mut m, first, 1.12);
            m.cone(
                first,
                first - up.times(1.0),
                0.15,
                0.03,
                glow(1.0, 0.85, 0.45),
            );
            (shot.bearing, shot.height, shot.tight) = (0.10, -0.06, 0.96);
            shot.focus = Some((V(-0.3, -1.05, 0.75), V(0.6, 0.95, 3.15)));
            (shot.off, shot.roll) = (1.9, 0.0);
            (shot.sky, shot.skyline, shot.mark) = (Sky::Storm, Skyline::None, None);
            shot.blasts.clear();
        }
        (Role::Flak, Style::Choir) => {
            // A crown of quills, drawn back and glowing, with one let fly.
            let brass = mat(0.60, 0.44, 0.20).metal(1.0);
            let shell = mat(0.17, 0.36, 0.32).metal(0.9);
            let horn = mat(0.62, 0.60, 0.50).metal(0.5);
            let sap = glow(0.45, 1.0, 0.30);
            m.ball(V(0.0, 0.0, 0.05), V(0.80, 0.80, 0.55), shell);
            for i in 0..8 {
                let a = i as f32 * 0.7854;
                let d = V(a.cos(), a.sin(), 0.0);
                m.cone(
                    d.times(0.55) + V(0.0, 0.0, -0.2),
                    d.times(0.36) + V(0.0, 0.0, 0.55),
                    0.09,
                    0.05,
                    brass,
                );
            }
            m.rod(V(0.0, 0.0, 0.42), V(0.0, 0.0, 0.62), 0.42, HOUSE);
            for (n, tilt, long) in [(8, 0.62, 1.35), (5, 0.30, 1.55), (1, 0.0, 1.70)] {
                for i in 0..n {
                    let a = i as f32 * TAU / n as f32 + 0.3;
                    let d = V(tilt * a.cos() + 0.16, tilt * a.sin(), 1.0).unit();
                    let foot = V(0.0, 0.0, 0.52) + V(d.0, d.1, 0.0).times(0.42);
                    m.rod(foot, foot + d.times(0.34 * long), 0.075, brass);
                    m.ball(foot + d.times(0.40 * long), V(0.080, 0.080, 0.080), sap);
                    m.cone(
                        foot + d.times(0.40 * long),
                        foot + d.times(long),
                        0.062,
                        0.006,
                        horn,
                    );
                }
            }
            (shot.bearing, shot.height, shot.tight) = (0.30, 0.04, 1.04);
            shot.focus = Some((V(-0.4, -0.85, 0.20), V(0.4, 0.85, 1.95)));
            (shot.off, shot.roll) = (1.2, 0.10);
            (shot.sky, shot.skyline, shot.mark) = (Sky::Dusk, Skyline::None, None);
            shot.blasts.clear();
        }
        (Role::Pad, Style::Kiln) => {
            // A bomber chained to a deck of iron plates over the furnaces.
            m.slab(
                V(-1.5, -1.7, -0.22),
                V(3.0, 3.4, 0.22),
                iron.dim(1.1).with(Pattern::Hull(0.42)),
            );
            m.slab(V(1.5, -1.7, -0.24), V(0.06, 3.4, 0.24), HAZARD);
            for (x, y) in [(1.36, -1.3), (1.36, 0.0), (1.36, 1.3)] {
                m.rod(V(x, y, 0.0), V(x, y, 0.16), 0.08, iron);
                m.ball(V(x, y, 0.20), V(0.09, 0.09, 0.09), fire);
            }
            let craft = units::craft("KIBOMB").scale(1.45).whole();
            m.add(&craft.at(V(-0.1, 0.0, 0.16)));
            (shot.bearing, shot.height, shot.tight) = (0.44, 0.08, 1.04);
            shot.focus = Some((V(-0.95, -1.05, 0.30), V(1.0, 1.05, 1.80)));
            shot.off = 1.25;
            (shot.sky, shot.place) = (Sky::Storm, Place::Balloons);
            shot.mark = None;
        }
        (Role::Mint, Style::Choir) => {
            // Ore grown in a flower: a nugget as big as a cart lies in petals
            // of copper, and sap feeds it.
            let copper = mat(0.56, 0.29, 0.15).metal(1.0);
            let sap = glow(0.45, 1.0, 0.30);
            let ore = mat(0.90, 0.60, 0.13).metal(0.8);
            let vine = mat(0.17, 0.36, 0.30).metal(0.8);
            m.cone(V(0.0, 0.0, -0.8), V(0.0, 0.0, 0.42), 0.20, 0.34, vine);
            for z in [-0.30, -0.05, 0.20] {
                m.rod(V(0.0, 0.0, z), V(0.0, 0.0, z + 0.07), 0.36, copper);
            }
            for i in 0..8 {
                let a = (i as f32 + 0.5) * std::f32::consts::TAU / 8.0;
                let at = |r: f32, z: f32| V(r * a.cos(), r * a.sin(), z);
                let petal = if i % 2 == 0 { copper } else { vine };
                m.cone(at(0.22, 0.36), at(0.72, 0.52), 0.15, 0.24, petal);
                m.cone(at(0.72, 0.52), at(1.06, 0.98), 0.24, 0.05, petal);
                m.ball(at(1.08, 1.02), V(0.06, 0.06, 0.06), sap);
            }
            m.boulder(V(0.0, 0.0, 0.98), V(0.60, 0.62, 0.60), 11, ore);
            m.boulder(V(0.30, -0.44, 0.72), V(0.26, 0.26, 0.24), 14, ore);
            m.boulder(V(0.34, 0.42, 0.70), V(0.22, 0.24, 0.22), 17, ore);
            for s in [-1.0, 1.0] {
                limb(
                    &mut m,
                    &[
                        V(-0.5, 1.30 * s, -0.3),
                        V(-0.4, 1.25 * s, 1.3),
                        V(-0.1, 0.70 * s, 1.75),
                    ],
                    0.10,
                    0.08,
                    gold,
                );
                m.cone(
                    V(-0.1, 0.70 * s, 1.80),
                    V(0.0, 0.52 * s, 1.56),
                    0.15,
                    0.05,
                    HOUSE,
                );
                m.cone(
                    V(0.0, 0.52 * s, 1.56),
                    V(0.05, 0.42 * s, 1.34),
                    0.035,
                    0.05,
                    sap,
                );
            }
            (shot.bearing, shot.height, shot.tight) = (0.20, 0.10, 1.04);
            shot.focus = Some((V(-0.5, -1.05, 0.05), V(0.6, 1.05, 1.78)));
            shot.off = 1.25;
            shot.blasts.clear();
            shot.flares = vec![(0.50, 0.92, 0.30, [0.25, 0.8, 0.18])];
        }
        (Role::Pad, Style::Choir) => {
            // A moth sits on a hoop of copper over the glow of the vat.
            let copper = mat(0.56, 0.29, 0.15).metal(1.0);
            let sap = glow(0.45, 1.0, 0.30);
            let shell = mat(0.16, 0.34, 0.30).metal(0.9);
            m.rod(V(0.0, 0.0, -0.5), V(0.0, 0.0, -0.06), 1.20, shell);
            m.rod(V(0.0, 0.0, -0.2), V(0.0, 0.0, 0.0), 1.26, copper);
            m.rod(V(0.0, 0.0, -0.1), V(0.0, 0.0, 0.012), 1.10, shell.dim(0.4));
            m.rod(V(0.0, 0.0, -0.1), V(0.0, 0.0, 0.020), 0.44, sap.dim(0.75));
            m.rod(V(0.0, 0.0, -0.1), V(0.0, 0.0, 0.016), 0.62, shell.dim(0.8));
            for i in 0..14 {
                let a = i as f32 * std::f32::consts::TAU / 14.0;
                m.ball(
                    V(0.80 * a.cos(), 0.80 * a.sin(), 0.02),
                    V(0.05, 0.05, 0.05),
                    sap,
                );
            }
            for i in 0..7 {
                let a = i as f32 * std::f32::consts::TAU / 7.0;
                let (c, z) = (a.cos(), a.sin());
                m.rod(
                    V(1.22 * c, 1.22 * z, 0.0),
                    V(0.35 * c, 0.35 * z, 0.05),
                    0.05,
                    copper,
                );
            }
            let craft = units::craft("VCMOTH").scale(1.45).whole();
            m.add(&craft.at(V(0.0, 0.0, 0.55)));
            (shot.bearing, shot.height, shot.tight) = (0.16, 0.50, 1.10);
            shot.focus = Some((V(-1.0, -1.05, 0.30), V(1.35, 1.05, 1.90)));
            shot.off = 1.3;
            shot.sky = Sky::Dawn;
            shot.skyline = Skyline::None;
            shot.blasts.clear();
        }
        (Role::Lab, Style::Meridian) => {
            // The great glass stares down at you like an eye.
            let steel = mat(0.40, 0.44, 0.49).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            let d = V(0.80, -0.34, 0.34).unit();
            let c = V(-0.5, 0.25, 0.85);
            let at = |k: f32| c + d.times(k);
            m.cone(at(-0.7), at(0.55), 0.34, 0.50, steel);
            m.rod(at(0.0), at(0.18), 0.46, HOUSE);
            m.cone(at(0.50), at(1.10), 0.58, 0.72, steel);
            m.rod(at(1.04), at(1.20), 0.78, steel.dim(1.15));
            m.rod(at(1.10), at(1.206), 0.66, mat(0.02, 0.05, 0.10).metal(1.0));
            m.rod(at(1.15), at(1.215), 0.44, HOUSE.dim(0.6));
            m.rod(at(1.16), at(1.225), 0.34, cyan.dim(0.7));
            m.rod(at(1.17), at(1.235), 0.17, mat(0.01, 0.03, 0.06).metal(1.0));
            let side = d.cross(V(0.0, 0.0, 1.0)).unit();
            for i in 0..12 {
                let a = i as f32 * std::f32::consts::TAU / 12.0;
                let up = side.cross(d).unit();
                let p = at(1.21) + side.times(0.72 * a.cos()) + up.times(0.72 * a.sin());
                m.ball(p, V(0.04, 0.04, 0.04), steel.dim(0.35));
            }
            // It hangs in a fork over its dome.
            for s in [-1.0, 1.0] {
                let p = at(0.10) + side.times(0.56 * s);
                m.rod(p, p + side.times(0.16 * s), 0.17, HOUSE);
                limb(
                    &mut m,
                    &[
                        p + side.times(0.10 * s),
                        V(-0.5, 0.25, -0.55) + side.times(0.5 * s),
                    ],
                    0.12,
                    0.17,
                    steel.dim(0.75),
                );
            }
            m.ball(V(-0.5, 0.25, -0.75), V(1.5, 1.7, 0.75), HOUSE.dim(0.8));
            (shot.bearing, shot.height, shot.tight) = (0.02, -0.06, 1.04);
            shot.focus = Some((V(-0.5, -0.95, 0.05), V(0.5, 0.85, 1.95)));
            shot.sky = Sky::Night;
            shot.off = 1.2;
            shot.blasts.clear();
            shot.flares = vec![(0.44, 0.36, 0.34, [0.06, 0.40, 0.44])];
        }
        (Role::Support, Style::Meridian) => {
            // A dome of light over the works, with shells bursting on it.
            let steel = mat(0.40, 0.44, 0.49).metal(1.0);
            let cyan = glow(0.35, 1.0, 0.95);
            let on = |a: f32, h: f32| {
                V(
                    1.25 * a.cos() * h.cos(),
                    1.25 * a.sin() * h.cos(),
                    1.30 * h.sin(),
                )
            };
            let turn = std::f32::consts::TAU;
            for i in 0..12 {
                let a = i as f32 * turn / 12.0;
                let rib: Vec<V> = (0..9).map(|k| on(a, k as f32 * turn / 32.0)).collect();
                limb(&mut m, &rib, 0.022, 0.022, cyan);
            }
            for h in [0.0, 0.42, 0.84, 1.20] {
                let hoop: Vec<V> = (0..=36).map(|k| on(k as f32 * turn / 36.0, h)).collect();
                limb(&mut m, &hoop, 0.022, 0.022, cyan);
            }
            m.rod(V(0.0, 0.0, -0.2), V(0.0, 0.0, 0.0), 1.45, steel.dim(0.55));
            m.rod(V(0.0, 0.0, -0.16), V(0.0, 0.0, -0.06), 1.47, HOUSE);
            // The projector in the middle, a ring on a pylon.
            m.cone(V(0.0, 0.0, 0.0), V(0.0, 0.0, 0.42), 0.40, 0.20, steel);
            m.rod(V(0.0, 0.0, 0.16), V(0.0, 0.0, 0.26), 0.36, HOUSE);
            let hoop: Vec<V> = (0..=20)
                .map(|k| {
                    let a = k as f32 * turn / 20.0;
                    V(0.0, 0.30 * a.cos(), 0.72 + 0.30 * a.sin())
                })
                .collect();
            limb(&mut m, &hoop, 0.075, 0.075, steel);
            m.ball(V(0.0, 0.0, 0.72), V(0.16, 0.16, 0.16), cyan);
            (shot.bearing, shot.height, shot.tight) = (0.13, 0.04, 1.04);
            shot.focus = Some((V(-0.2, -1.20, -0.12), V(0.2, 1.20, 1.36)));
            shot.sky = Sky::Inferno;
            shot.off = 1.4;
            shot.blasts = vec![(0.12, 0.22, 0.24, 1.0), (0.86, 0.14, 0.26, 1.0)];
            shot.flares = vec![(0.24, 0.24, 0.22, [1.3, 0.62, 0.16])];
        }
        (Role::Lab, Style::Kiln) => {
            // Great cogs turn against each other before a furnace.
            let steel = mat(0.70, 0.73, 0.77).metal(0.9);
            let mut cog = |c: V, r: f32, teeth: i32, turn: f32, body: Mat, rim: Mat| {
                let front = V(1.0, 0.0, 0.0);
                m.rod(c - front.times(0.16), c + front.times(0.10), r * 0.84, body);
                m.rod(c, c + front.times(0.17), r * 0.90, rim);
                m.rod(c, c + front.times(0.18), r * 0.66, body.dim(0.55));
                for i in 0..teeth {
                    let a = (i as f32 + turn) * TAU / teeth as f32;
                    let d = V(0.0, a.cos(), a.sin());
                    let w = V(0.0, -a.sin(), a.cos());
                    m.block(
                        (c + d.times(r * 0.82), c + d.times(r * 1.10)),
                        (front, w),
                        (0.15, 0.96 * r / teeth as f32 * 1.75),
                        (0.15, 0.96 * r / teeth as f32 * 1.10),
                        rim,
                    );
                }
                for i in 0..5 {
                    let a = (i as f32 + turn) * TAU / 5.0;
                    let d = V(0.0, a.cos(), a.sin());
                    let w = V(0.0, -a.sin(), a.cos());
                    m.block(
                        (c + d.times(r * 0.15), c + d.times(r * 0.75)),
                        (front, w),
                        (0.22, r * 0.12),
                        (0.22, r * 0.08),
                        rim,
                    );
                }
                m.rod(c, c + front.times(0.30), r * 0.26, HOUSE);
                m.rod(c, c + front.times(0.36), r * 0.12, gold);
            };
            cog(V(0.0, -0.10, 1.05), 0.98, 12, 0.0, iron, steel);
            cog(V(-0.30, 1.42, 1.80), 0.72, 10, 0.32, HOUSE, HOUSE);
            cog(V(-0.30, -1.42, 0.40), 0.66, 10, 0.1, gold, gold);
            (shot.bearing, shot.height, shot.tight) = (0.30, -0.08, 1.0);
            shot.focus = Some((V(-0.1, -1.05, -0.15), V(0.2, 1.05, 2.05)));
            shot.sky = Sky::Dawn;
            (shot.off, shot.roll) = (1.1, 0.06);
            (shot.skyline, shot.mark) = (Skyline::None, None);
            shot.floor = Floor::None;
            shot.blasts.clear();
        }
        _ => return None,
    }
    Some(Star {
        model: m,
        flesh: None,
    })
}

fn stage_job(id: &str, job: &Job) -> Option<(Star, Shot, &'static str)> {
    let side = |i: usize| SIDES[i].2;
    match job {
        Job::Building(s, role, k) => {
            let st = side(*s);
            let mut m = role.model(st, 0.1);
            // A gun post shows its gun, which the game draws as a unit.
            let gun = match role {
                Role::Gun => Some(format!("{}TURR", SIDES[*s].0)),
                Role::Flak => Some(format!("{}FLAKT", SIDES[*s].0)),
                _ => None,
            };
            let mut shot = building_shot(id, st, *k);
            // What a crowded works is known by fills the picture alone.
            if let Some(star) = close_up(role, st, &mut shot) {
                return Some((star, shot, rules::name_of(id)));
            }
            let mut deck = 0.0;
            if let Some(g) = gun {
                // It turns its muzzle past the camera's shoulder.
                let gun = units::craft(&g).whole().yaw(shot.bearing - 0.50);
                deck = m.bounds().map_or(0.0, |b| b.1.2);
                let z = |m: &Model, top: bool| {
                    m.bounds().map_or(0.0, |b| if top { b.1.2 } else { b.0.2 })
                };
                m.add(&gun.at(V(0.0, 0.0, z(&m, true) - z(&gun, false) - 0.05)));
                shot.blasts = vec![(1.02, 0.20, 0.16, 0.3)];
            }
            // Pads, pits and harbours show what they are for.
            if (role, st) == (&Role::Flak, Style::Choir) {
                (shot.bearing, shot.sky) = (0.36, Sky::Night);
            }
            let guest = |place: usize, at: V, yaw: f32| {
                let mut mine = units::IDS.iter().filter(|u| u.starts_with(SIDES[*s].0));
                mine.nth(place).map(|u| {
                    let c = units::craft(u).whole().yaw(yaw);
                    let low = c.bounds().map_or(0.0, |b| b.0.2);
                    c.at(at - V(0.0, 0.0, low))
                })
            };
            let on = match role {
                Role::Pad => guest(10, V(1.0, 1.0, 0.46), 0.45),
                Role::Depot if st == Style::Meridian => guest(3, V(1.5, 1.5, 0.16), 0.35),
                Role::Depot if st == Style::Kiln => guest(3, V(1.6, 1.5, 0.16), 0.50),
                Role::Depot => guest(3, V(1.5, 1.5, 0.16), 0.30),
                Role::Dock if st == Style::Kiln => guest(8, V(2.3, 2.2, -0.05), 0.68),
                Role::Dock => guest(7, V(2.2, 2.2, -0.05), 0.40),
                _ => None,
            };
            // The camera lies on the ground and looks up at what matters.
            let (lo, hi) = m.bounds().unwrap_or((V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0)));
            let (tall, long) = (hi.2, (hi - lo).len() * 0.62);
            let look = |z: f32| {
                ((z - tall / 2.0) / (shot.off * long))
                    .clamp(-0.9, 0.9)
                    .asin()
            };
            shot.height = look(0.16 * long.min(1.6 * tall));
            shot.tight = 1.12;
            shot.focus = Some((lo - V(1.0, 1.0, 1.0), hi + V(1.0, 1.0, 1.0)));
            if let Some((a, _)) = shot.focus.as_mut() {
                // Its foot may leave the frame.
                a.2 = 0.22 * tall;
                // At a gun post the gun is what counts.
                match role {
                    Role::Gun | Role::Flak => {
                        a.2 = deck + if *role == Role::Flak { 0.10 } else { -0.10 };
                        shot.height = look(deck + 0.30 * (tall - deck));
                    }
                    // The mast's head towers over the camera.
                    Role::Radar => a.2 = 0.48 * tall,
                    _ => {}
                }
            }
            if let Some(g) = on {
                // The craft shows what the place is for: it is the star, and
                // the place its stage.
                if let Some((a, b)) = g.bounds() {
                    let (room, foot, head) = match role {
                        Role::Pad if st == Style::Meridian => (-0.30, 0.34, b.2),
                        Role::Pad => (-0.10, 0.22, b.2),
                        Role::Depot => (-0.05, 0.05, b.2 + 0.25),
                        _ => (0.0, 0.10, b.2 + 0.30),
                    };
                    let room = V(room, room, 0.0);
                    shot.focus = Some((V(a.0, a.1, foot) - room, V(b.0, b.1, head) + room));
                    shot.off = 1.9;
                }
                m.add(&g);
            }
            match (role, st) {
                (Role::Heavy, Style::Meridian) => {
                    // It fires: a hard beam over the camera's shoulder.
                    let (lo, hi) = m.bounds().unwrap_or((V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0)));
                    let c = (lo + hi).times(0.5);
                    let a = shot.bearing + 0.5 * PI - 0.35;
                    let top = V(c.0, c.1, hi.2 - 0.16);
                    let far = top + V(3.2 * a.cos(), 3.2 * a.sin(), 0.35);
                    m.rod(top, far, 0.055, glow(0.7, 1.0, 1.0));
                    (shot.height, shot.roll, shot.tight) = (-0.04, -0.16, 1.02);
                    let up = V(0.0, 0.0, 0.45 * hi.2);
                    let side = V(0.35, 0.35, 0.0);
                    shot.focus = Some((V(c.0, c.1, 0.0) + up - side, V(c.0, c.1, hi.2) + side));
                    shot.sky = Sky::Night;
                }
                (Role::Gun, Style::Meridian) => {
                    (shot.sky, shot.tight, shot.height) = (Sky::Night, 1.0, 0.10);
                    if let Some((a, b)) = shot.focus.as_mut() {
                        *a = V(lo.0, lo.1, deck - 0.05);
                        *b = hi;
                    }
                }
                (Role::Support, Style::Meridian) => {
                    // The ring from the side, so that it is a ring.
                    (shot.bearing, shot.height, shot.tight) = (1.62, 0.04, 1.04);
                    shot.sky = Sky::Dusk;
                    shot.blasts.clear();
                }
                (Role::Lab, Style::Meridian) => {
                    (shot.sky, shot.height) = (Sky::Night, -0.02);
                    shot.blasts.clear();
                }
                (Role::Gun, _) => shot.tight = 1.06,
                (Role::Flak, Style::Choir) => shot.tight = 0.80,
                (Role::Flak, _) => shot.tight = 1.0,
                (Role::Radar, Style::Meridian) => {
                    (shot.bearing, shot.height, shot.tight) = (1.05, -0.05, 1.06);
                    shot.sky = Sky::Dusk;
                }
                (Role::Radar, Style::Kiln) => shot.tight = 1.08,
                (Role::Refinery, Style::Kiln) => {
                    (shot.bearing, shot.height, shot.tight) = (0.62, 0.13, 1.14);
                }
                (Role::Mint, Style::Kiln) => {
                    (shot.bearing, shot.height, shot.tight) = (0.92, 0.16, 1.02);
                }
                (Role::Depot, Style::Choir) => {
                    (shot.bearing, shot.height, shot.tight) = (0.72, 0.02, 1.28);
                }
                (Role::Dock, Style::Kiln) => {
                    (shot.bearing, shot.height, shot.tight) = (0.92, -0.02, 1.22);
                    shot.off = 1.3;
                }
                (Role::Dock, _) => {
                    (shot.bearing, shot.height, shot.tight) = (0.86, 0.06, 1.05);
                }
                (Role::Depot, _) => {
                    (shot.bearing, shot.height, shot.tight) = (0.74, 0.07, 1.02);
                }
                (Role::Pad, Style::Meridian) => {
                    (shot.bearing, shot.height, shot.tight) = (0.42, -0.06, 1.30);
                    shot.sky = Sky::Dusk;
                }
                (Role::Pad, _) => {
                    (shot.bearing, shot.height, shot.tight) = (0.86, 0.05, 1.02);
                }
                (Role::Radar, Style::Choir) => {
                    (shot.bearing, shot.height, shot.tight) = (2.0, 0.05, 1.04);
                }
                (Role::Lab, Style::Kiln) => {
                    (shot.bearing, shot.height, shot.tight) = (0.62, 0.30, 1.04);
                }
                (Role::Refinery, Style::Choir) => {
                    (shot.bearing, shot.height, shot.tight) = (0.80, 0.02, 1.0);
                    shot.focus = Some((V(1.5, 0.6, 0.3), V(3.0, 2.3, 1.5)));
                }
                _ => {}
            }
            // Crowded shapes stand against an empty, lighter sky.
            if matches!(role, Role::Pad | Role::Dock | Role::Depot)
                || (*role == Role::Refinery && st == Style::Choir)
            {
                shot.blasts.clear();
                shot.skyline = Skyline::None;
                if *role == Role::Dock {
                    shot.floor = Floor::Water;
                }
                shot.sky = match (st, role) {
                    (Style::Meridian, Role::Dock) => Sky::Dawn,
                    (Style::Meridian, Role::Depot) => Sky::Dusk,
                    (Style::Meridian, _) => Sky::Dusk,
                    (Style::Kiln, Role::Depot) => Sky::Dawn,
                    (Style::Kiln, Role::Dock) => Sky::Dusk,
                    (Style::Kiln, _) => Sky::Dusk,
                    (Style::Choir, Role::Pad) => Sky::Murk,
                    (Style::Choir, _) => Sky::Dawn,
                };
            } else if st == Style::Meridian
                && matches!(role, Role::Yard | Role::Refinery | Role::Mint)
            {
                // White domes need colour behind them.
                shot.sky = Sky::Dusk;
            } else if (*k % 3 == 0 || *role == Role::Refinery) && st == Style::Kiln {
                shot.sky = Sky::Storm;
            }
            Some((
                Star {
                    model: m,
                    flesh: None,
                },
                shot,
                rules::name_of(id),
            ))
        }
        Job::Wall(s) => {
            let mut shot = building_shot(id, side(*s), 2);
            // Down among the rubble at its foot, fire on the other side.
            shot.bearing = 0.98;
            shot.height = 0.02;
            shot.tight = 1.0;
            shot.off = 1.0;
            shot.focus = Some((V(-0.2, 1.5, 0.10), V(0.2, 3.6, 0.72)));
            shot.sky = if side(*s) == Style::Meridian {
                Sky::Night
            } else {
                Sky::Inferno
            };
            shot.blasts = vec![(0.22, 0.36, 0.26, 0.35)];
            let star = Star {
                model: wall(side(*s)),
                flesh: None,
            };
            Some((star, shot, rules::name_of(id)))
        }
        Job::Soldier(who) => {
            let s = SIDES.iter().position(|s| who.starts_with(s.0)).unwrap_or(0);
            let (star, look) = portrait::sit(who);
            let mut shot = mood(side(s), look.mood);
            shot.seed = seed_of(id);
            shot.floor = Floor::None;
            shot.bearing = look.bearing;
            shot.height = look.height;
            shot.roll = look.roll;
            shot.framing = Framing::Portrait;
            shot.tight = match *who {
                "VCGRAFT" => 0.574,
                "MEAUREL" | "KISTOKE" | "KIFOREM" => 0.624,
                "MEAEGIS" | "MEARC" | "KIBOIL" | "KIBURN" | "VCACOLY" => 0.665,
                "KIFITTER" | "VCSPIT" | "VCCANTOR" => 0.718,
                "VCHOUND" => 0.777,
                _ => 0.742,
            };
            shot.blasts = look.blasts.to_vec();
            shot.flares = look.flares.to_vec();
            shot.skyline = Skyline::None;
            match *who {
                "MEWARD" => shot.skyline = Skyline::Towers,
                "MEWRIGHT" => shot.sky = Sky::Hangar,
                "MEAEGIS" => shot.sky = Sky::Night,
                "KISTOKE" | "KIFOREM" => shot.skyline = Skyline::Works,
                "KIBOIL" => shot.sky = Sky::Storm,
                "KIFITTER" => shot.sky = Sky::Forge,
                "VCACOLY" | "VCGRAFT" => shot.sky = Sky::Vault,
                "VCSPIT" => shot.skyline = Skyline::Ruins,
                "VCHOUND" => shot.sky = Sky::Murk,
                _ => {}
            }
            shot.place = match *who {
                "MEWARD" => Place::Alps,
                "MEARC" | "MEAEGIS" => Place::Raid,
                "KIBURN" => Place::Burning,
                "KIFOREM" => Place::Quay,
                "KIBOIL" => Place::Balloons,
                "VCSPIT" | "VCHOUND" => Place::Moon,
                _ => Place::Open,
            };
            if shot.place != Place::Open {
                shot.skyline = Skyline::None;
            }
            Some((star, shot, rules::name_of(who)))
        }
        Job::Vehicle(who, s, role) => {
            let model = units::craft(who).whole();
            let shot = vehicle_shot(who, side(*s), *role);
            Some((Star { model, flesh: None }, shot, rules::name_of(who)))
        }
        Job::Power(name) => {
            let (star, shot) = power(name);
            Some((star, shot, rules::name_of(name)))
        }
        Job::Blank => None,
    }
}

fn shoot(id: &str, job: &Job) -> Vec<Rgb> {
    if let Some((star, shot, name)) = stage_job(id, job) {
        take(&star, &shot, name)
    } else {
        let mut p = vec![[0.16, 0.17, 0.18]; (W * H) as usize];
        for (i, c) in p.iter_mut().enumerate() {
            let (x, y) = (i as i32 % W, i as i32 / W);
            *c = scaled(*c, 0.7 + 0.5 * noise(0, y, 3) + 0.10 * noise(x, y, 4));
        }
        caption(&mut p, &Title::new(""));
        p
    }
}

/// Stages a capturable neutral tech structure for the site field manual.
fn stage_civil(id: &str, civil: Civil) -> (Star, Shot, &'static str) {
    let model = civil.model(0.1);
    let mut shot = building_shot(id, Style::Kiln, 0);
    shot.sky = match civil {
        Civil::Pump => Sky::Dusk,
        Civil::Infirmary => Sky::Dawn,
        _ => Sky::Storm,
    };
    shot.skyline = Skyline::Hills;
    shot.blasts.clear();
    shot.paint = [0.76, 0.56, 0.18];
    shot.bearing = 0.78;
    shot.height = 0.14;
    shot.tight = 0.96;
    shot.off = 2.0;
    let (lo, hi) = model
        .bounds()
        .unwrap_or((V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0)));
    shot.focus = Some((lo - V(0.2, 0.2, 0.0), hi + V(0.2, 0.2, 0.2)));
    (Star { model, flesh: None }, shot, rules::name_of(id))
}

/// Separable 2D Gaussian blur for `(Rgb, weight)` buffers at arbitrary resolution.
fn blur_weighted(
    src: &[(Rgb, f32)],
    w: i32,
    h: i32,
    r: i32,
    wide: f32,
    track_way: bool,
) -> Vec<(Rgb, f32, f32)> {
    let weights: Vec<f32> = (-r..=r)
        .map(|k| (-((k * k) as f32) / wide).exp())
        .collect();
    let n = (w * h) as usize;
    let mut hx = vec![([0.0f32; 3], 0.0f32, 0.0f32); n];
    for y in 0..h {
        let row = (y * w) as usize;
        for x in 0..w {
            let (mut sum, mut m_sum, mut ix_sum) = ([0.0f32; 3], 0.0f32, 0.0f32);
            for (idx, &k) in weights.iter().enumerate() {
                let i = idx as i32 - r;
                let a = x + i;
                if (0..w).contains(&a) {
                    let (c, m) = src[row + a as usize];
                    sum = plus(sum, c, k);
                    m_sum += k * m;
                    if track_way {
                        ix_sum += k * m * i as f32;
                    }
                }
            }
            hx[row + x as usize] = (sum, m_sum, ix_sum);
        }
    }
    let mut out = vec![([0.0f32; 3], 0.0f32, 0.0f32); n];
    for y in 0..h {
        for x in 0..w {
            let (mut sum, mut m_sum, mut way) = ([0.0f32; 3], 0.0f32, 0.0f32);
            for (idx, &k) in weights.iter().enumerate() {
                let j = idx as i32 - r;
                let b = y + j;
                if (0..h).contains(&b) {
                    let (c, m, ix) = hx[(b * w + x) as usize];
                    sum = plus(sum, c, k);
                    m_sum += k * m;
                    if track_way {
                        way += k * (m * j as f32 - ix);
                    }
                }
            }
            out[(y * w + x) as usize] = (sum, m_sum, way);
        }
    }
    out
}

/// Renders a captionless true-color 24-bit RGB film poster at `(W * scale, H * scale)`.
fn render_poster_rgb(star: &Star, shot: &Shot, name: &str, scale: i32, rays: i32) -> Vec<u8> {
    let (w, h) = (W * scale, H * scale);
    let sf = scale as f32;
    let air = shot.sky.air();
    let (lo, hi) = star
        .model
        .bounds()
        .unwrap_or((V(-0.5, -0.5, 0.0), V(0.5, 0.5, 1.0)));
    let face = shot.framing == Framing::Portrait;
    let vehicle = shot.framing == Framing::Vehicle;
    let (span, mid) = if face {
        (2.6, V(0.05, 0.0, -0.30))
    } else {
        ((hi - lo).len() * 0.62, (lo + hi).times(0.5))
    };
    let (sb, cb) = shot.bearing.sin_cos();
    let (sh, ch) = shot.height.sin_cos();
    let back = V(cb * ch, sb * ch, sh);
    let eye = mid + back.times(if face { 5.4 } else { shot.off * span });
    let ahead = back.times(-1.0);
    let right = V(0.0, 0.0, 1.0).cross(ahead).unit();
    let up = ahead.cross(right).unit();
    let (sr, cr) = shot.roll.sin_cos();
    let (right, up) = (
        right.times(cr) + up.times(sr),
        up.times(cr) - right.times(sr),
    );
    let toward =
        |r: f32, u: f32, b: f32| (right.times(r) + V(0.0, 0.0, u) + V(cb, sb, 0.0).times(b)).unit();
    let fires = shot
        .blasts
        .iter()
        .filter(|b| b.3 < 0.7)
        .map(|&(x, y, r, age)| {
            let way = toward(1.6 * (x - 0.62), 0.9 * (0.45 - y), -0.35);
            (way, (6.0 * r * (1.0 - age)).min(1.6))
        })
        .collect();
    let stage = Stage {
        star,
        fires,
        balls: star.model.balls(),
        lamps: star.model.lamps(),
        shot,
        air,
        key: toward(-0.72, 0.62, 0.62),
        rim: toward(0.80, 0.42, -0.62),
        ahead,
        right,
        eye,
        ground: lo.2.max(if star.flesh.is_none() { 0.0 } else { lo.2 }),
        span,
    };
    let (mut zoom, mut ox, mut oy) = (0.0245, 0.0, 0.0);
    if face {
        zoom = if star.flesh.is_some() { 0.0086 } else { 0.0098 } / shot.tight;
    } else {
        let crop = if vehicle { 0 } else { 22 };
        let (mut across, mut down) = ([0u32; 120], [0u32; 120]);
        let grid = 0.030 / shot.off;
        for y in -60..60 {
            for x in -60..60 {
                let (x, y) = (x as f32, y as f32);
                let d = ahead + right.times((x + 0.5) * grid) - up.times((y + 0.5) * grid);
                let d = d.unit();
                if let Some((t, _, _)) = stage.meet(eye, d)
                    && shot.focus.is_none_or(|(a, b)| {
                        let p = eye + d.times(t);
                        (a.0..b.0).contains(&p.0)
                            && (a.1..b.1).contains(&p.1)
                            && (a.2..b.2).contains(&p.2)
                    })
                {
                    across[(x + 60.0) as usize] += 1;
                    down[(y + 60.0) as usize] += 1;
                }
            }
        }
        let ends = |n: &[u32; 120]| {
            let all: u32 = n.iter().sum();
            let edge = |back: bool| {
                let mut sum = 0;
                let mut way = (0..120).map(|k| if back { 119 - k } else { k });
                way.find(|&k| {
                    sum += n[k];
                    sum * 1000 > all * crop
                })
                .unwrap_or(60)
            };
            let (a, b) = (edge(false), edge(true));
            (a as f32 - 60.0, b as f32 - 59.0)
        };
        let ((x0, x1), (y0, y1)) = (ends(&across), ends(&down));
        if x1 > x0 {
            // Captionless poster uses the full frame height with a clean border margin.
            let room = (H - 4) as f32;
            let k = ((x1 - x0) / (W - 4) as f32).max((y1 - y0) / room);
            zoom = grid * k / shot.tight;
            ox = (x0 + x1) / 2.0 * grid;
            let centre = H as f32 / 2.0;
            oy = (y0 + y1) / 2.0 * grid - zoom * (centre - H as f32 / 2.0);
        }
    }
    let rise = if vehicle && shot.floor == Floor::Earth {
        0.75 * shot.height.max(0.0)
    } else {
        0.0
    };
    let n = (w * h) as usize;
    let mut fg = vec![([0.0f32; 3], 0.0f32); n];
    let mut bg = vec![([0.0f32; 3], 0.0f32); n];
    for py in 0..h {
        for px in 0..w {
            let i = (py * w + px) as usize;
            for k in 0..rays * rays {
                let spin = noise(px * 8 + k, py, 33);
                let jx = (k % rays) as f32 + noise(px * 8 + k, py, 31);
                let jy = (k / rays) as f32 + noise(px * 8 + k, py, 32);
                let vx = (px as f32 + jx / rays as f32) / sf;
                let vy = (py as f32 + jy / rays as f32) / sf;
                let (u, v) = (vx / H as f32, vy / H as f32);
                let d = (ahead
                    + right.times(ox + (vx - 30.0) * zoom)
                    + up.times(-oy - (vy - 24.0) * zoom))
                .unit();
                let (az, el) = stage.angles(d);
                let low = if shot.floor != Floor::None && d.2 < -0.004 {
                    (stage.ground - eye.2) / d.2
                } else {
                    f32::MAX
                };
                match stage.meet(eye, d) {
                    Some((t, nrm, m)) if t < low => {
                        let nrm = if nrm.dot(d) > 0.0 {
                            nrm.times(-1.0)
                        } else {
                            nrm
                        };
                        let c = stage.shade(eye + d.times(t), nrm, m, d, spin);
                        fg[i].0 = plus(fg[i].0, c, 1.0);
                        fg[i].1 += 1.0;
                    }
                    _ if low < f32::MAX && el + rise < -0.004 => {
                        bg[i].0 = plus(bg[i].0, stage.floor(d, low, spin), 1.0);
                        bg[i].1 += 1.0;
                    }
                    _ => {
                        let (k, lift) = if face {
                            (1.35, 0.22)
                        } else if vehicle && shot.floor == Floor::None {
                            (1.22, 0.28 + 1.22 * shot.height)
                        } else if shot.floor == Floor::None {
                            (
                                1.0,
                                0.16 - shot.height.min(0.0) + 0.35 * shot.height.max(0.0),
                            )
                        } else if vehicle {
                            (1.42, rise * 1.42)
                        } else {
                            (1.0, 0.0)
                        };
                        let c = backdrop(&air, shot, az * k, el * k + lift, u, v);
                        bg[i].0 = plus(bg[i].0, c, 1.0);
                        bg[i].1 += 1.0;
                    }
                }
            }
        }
    }
    let share: Vec<f32> = fg.iter().zip(&bg).map(|(s, f)| s.1 / (s.1 + f.1)).collect();

    // Compose foreground and soft background using separable filters.
    let place = shot.place != Place::Open;
    let luma = |c: Rgb| 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let avg_luma = |v: &[(Rgb, f32)]| {
        let all: f32 = v.iter().map(|p| p.1).sum();
        let dark: f32 = v.iter().map(|p| luma(p.0).min(1.2 * p.1)).sum();
        dark / all.max(0.01)
    };
    let (own, field) = (avg_luma(&fg), avg_luma(&bg).max(0.02));
    let (calm, wide) = match shot.framing {
        Framing::Vehicle => (0.68, 2.45),
        Framing::Portrait => (1.0, if place { 0.30 } else { 1.8 }),
        Framing::Scene if place => (0.95, 0.30),
        Framing::Scene => (0.62, 0.75),
    };
    let aim = if own > 0.21 {
        0.30 * own
    } else {
        2.1 * own + 0.10
    };
    let lift = if face {
        1.0
    } else {
        (aim / field).clamp(if place { 0.65 } else { 0.45 }, 1.9)
    };
    let s2 = sf * sf;
    let bg_blur = blur_weighted(&bg, w, h, 3 * scale, wide * s2, false);
    let fg_halo = blur_weighted(&fg, w, h, 6 * scale, 14.0 * s2, true);
    let bg_halo = blur_weighted(&bg, w, h, 6 * scale, 14.0 * s2, false);
    let mut linear = Vec::with_capacity(n);
    for i in 0..n {
        let (c, m) = fg[i];
        let all = m + bg[i].1;
        let (b, bn, _) = bg_blur[i];
        let mut back = if bn > 0.0 {
            scaled(b, 1.0 / bn)
        } else {
            [0.0; 3]
        };
        if !face && luma(back) < 1.1 {
            let k = (field / luma(back).max(0.004)).powf(1.0 - calm);
            back = scaled(back, k.clamp(0.35, 3.0) * lift);
        }
        let (s, near, way) = fg_halo[i];
        let open = bg_halo[i].1;
        if near > 0.0 {
            let turn = 0.5 + 0.5 * (way / (near * sf) / 2.5).clamp(-1.0, 1.0);
            let sh = (2.0 * near / (near + open)).min(1.0);
            let (own_l, sky_l) = (luma(scaled(s, 1.0 / near)), luma(back));
            if own_l < 1.15 * sky_l + 0.05 {
                let sh = sh * turn * turn * turn;
                back = plus(scaled(back, 1.0 + 1.10 * sh), [0.13, 0.12, 0.11], sh);
            } else {
                back = scaled(back, 1.0 - 0.74 * sh * (1.20 - 0.4 * turn));
            }
        }
        linear.push(plus(scaled(c, 1.0 / all), back, 1.0 - m / all));
    }

    // Atmospheric veil (dust, sparks, muzzle flares).
    let flares: Vec<_> = shot.flares.iter().chain(shots(name)).copied().collect();
    for py in 0..h {
        for px in 0..w {
            let (u, v) = (
                (px as f32 + 0.5) / h as f32,
                (py as f32 + 0.5) / h as f32,
            );
            let c = &mut linear[(py * w + px) as usize];
            if shot.dust > 0.0 {
                let nn = fbm(u * 4.0 + 8.0, v * 6.0 + 8.0, shot.seed + 90);
                let k = step(0.52, 1.0, v + 0.9 * (nn - 0.5)) * shot.dust;
                let tone = mix(scaled(air.horizon, 0.40), scaled(air.key, 0.16), nn);
                *c = mix(*c, tone, k);
            }
            if let Some(b) = shot.blasts.iter().find(|b| b.3 < 0.7) {
                for i in 0..8 {
                    let q = |k: i32| noise(shot.seed + i, k, 95);
                    let far = 0.15 + 0.75 * q(1);
                    let turn = -2.6 + 3.4 * q(2) + if b.0 < 0.6 { 1.4 } else { 0.0 };
                    let (dx, dy) = (turn.cos(), turn.sin());
                    let (x, y) = (b.0 + dx * far, b.1 + dy * far * 0.8);
                    let along = (u - x) * dx + (v - y) * dy;
                    let off = (u - x) * dy - (v - y) * dx;
                    let k = (-(along / 0.030).powi(2) - (off / 0.010).powi(2)).exp();
                    *c = plus(*c, [2.6, 1.1, 0.25], 0.9 * k * (1.1 - far));
                }
            }
            for &(x, y, r, tint) in &flares {
                let d = ((u - x).powi(2) + (v - y).powi(2)).sqrt() / r;
                let spike = (1.0 - ((u - x).abs().min((v - y).abs())) / (0.10 * r)).max(0.0);
                let k = 1.7 * (-d * d * 9.0).exp() + 0.32 * (-d * 2.2).exp();
                *c = plus(*c, tint, k + 0.7 * spike * (1.0 - d).max(0.0).powi(2));
            }
        }
    }

    // Filmic bloom, vignette, ACES tone curve and gentle sharpening.
    let hot: Vec<(Rgb, f32)> = linear
        .iter()
        .map(|c| (c.map(|v| (v - 1.1).clamp(0.0, 3.0)), 1.0))
        .collect();
    let bloom = blur_weighted(&hot, w, h, 5 * scale, 9.0 * s2, false);
    let mut tones = Vec::with_capacity(n);
    for py in 0..h {
        for px in 0..w {
            let i = (py * w + px) as usize;
            let mut c = linear[i];
            let (glare, all, _) = bloom[i];
            if all > 0.0 {
                c = plus(c, glare, 0.365 / all);
            }
            let vx = (px as f32 + 0.5) / sf;
            let vy = (py as f32 + 0.5) / sf;
            let (u, v) = ((vx - 29.5) / 34.0, (vy - 21.0) / 30.0);
            c = scaled(c, 1.0 - 0.34 * step(0.60, 1.30, (u * u + v * v).sqrt()));
            let l = 0.30 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            let c = c.map(|v| (l + (v - l) * 0.98).max(0.0) * 0.84);
            tones.push(c.map(|x| {
                let y = x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14);
                y.clamp(0.0, 1.0).powf(1.0 / 2.15)
            }));
        }
    }
    let at = |x: i32, y: i32| tones[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let mut rgb = Vec::with_capacity(n * 3);
    for py in 0..h {
        for px in 0..w {
            let i = (py * w + px) as usize;
            let c = at(px, py);
            let mut soft = [0.0; 3];
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                soft = plus(soft, at(px + dx, py + dy), 0.25);
            }
            let own_s = share[i];
            let grain = (0.014 - 0.010 * own_s) * (noise(px, py, shot.seed + 7) - 0.5);
            let edge = 0.06 + 0.18 * own_s;
            for k in 0..3 {
                let v = (c[k] + edge * (c[k] - soft[k]) + grain).clamp(0.0, 1.0);
                rgb.push((v * 255.0).round() as u8);
            }
        }
    }
    rgb
}

/// A rendered true-color poster for the hosted website.
pub struct SitePoster {
    /// Type or superweapon identifier (e.g. `MEHALO`, `HaloStorm`, `CVPUMP`).
    pub id: String,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Row-major 24-bit RGB pixels.
    pub rgb: Vec<u8>,
}

/// Renders true-color captionless posters for every playable unit, building,
/// wall, superweapon and capturable neutral structure at 4x cameo resolution
/// (`240x192`), plus high-resolution (`600x480`) hero posters for `hero_ids`.
pub fn render_site_posters(hero_ids: &[&str]) -> (Vec<SitePoster>, Vec<SitePoster>) {
    enum SiteJob {
        Standard(Job),
        Civil(Civil),
    }

    let mut jobs: Vec<(String, SiteJob)> = Vec::new();
    for (i, (id, s, role)) in rules::side_buildings().into_iter().enumerate() {
        jobs.push((id, SiteJob::Standard(Job::Building(s, role, i % 16))));
    }
    for (i, s) in SIDES.iter().enumerate() {
        jobs.push((format!("{}WALL", s.0), SiteJob::Standard(Job::Wall(i))));
    }
    for id in crate::infantry::IDS {
        if !id.starts_with("CV") {
            jobs.push((id.to_owned(), SiteJob::Standard(Job::Soldier(id))));
        }
    }
    for (i, s) in SIDES.iter().enumerate() {
        for (role, id) in units::fleet(s.0).enumerate() {
            jobs.push((id.to_owned(), SiteJob::Standard(Job::Vehicle(id, i, role))));
        }
    }
    for (name, _) in rules::super_icons() {
        jobs.push((name.clone(), SiteJob::Standard(Job::Power(name))));
    }
    for (id, civil) in [
        ("CVPUMP", Civil::Pump),
        ("CVINFI", Civil::Infirmary),
        ("CVWORX", Civil::Workshop),
    ] {
        jobs.push((id.to_owned(), SiteJob::Civil(civil)));
    }

    let render_one = |id: &str, job: &SiteJob, scale: i32, rays: i32| -> SitePoster {
        let (star, shot, name) = match job {
            SiteJob::Standard(j) => stage_job(id, j).expect("site job stages a subject"),
            SiteJob::Civil(c) => stage_civil(id, *c),
        };
        let rgb = render_poster_rgb(&star, &shot, name, scale, rays);
        SitePoster {
            id: id.to_owned(),
            width: (W * scale) as u32,
            height: (H * scale) as u32,
            rgb,
        }
    };

    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let units = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..threads)
            .map(|t| {
                let jobs = &jobs;
                scope.spawn(move || {
                    jobs.iter()
                        .skip(t)
                        .step_by(threads)
                        .map(|(id, j)| render_one(id, j, 4, 2))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut piles: Vec<_> = hands
            .into_iter()
            .map(|h| h.join().expect("poster thread").into_iter())
            .collect();
        (0..jobs.len())
            .map(|i| piles[i % threads].next().expect("poster for job"))
            .collect::<Vec<_>>()
    });

    let hero_jobs: Vec<usize> = hero_ids
        .iter()
        .filter_map(|wanted| jobs.iter().position(|(id, _)| id == wanted))
        .collect();
    let heroes = std::thread::scope(|scope| {
        let hands: Vec<_> = (0..threads)
            .map(|t| {
                let jobs = &jobs;
                let hero_jobs = &hero_jobs;
                scope.spawn(move || {
                    hero_jobs
                        .iter()
                        .skip(t)
                        .step_by(threads)
                        .map(|&idx| {
                            let (id, j) = &jobs[idx];
                            render_one(id, j, 10, 2)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut piles: Vec<_> = hands
            .into_iter()
            .map(|h| h.join().expect("hero poster thread").into_iter())
            .collect();
        (0..hero_jobs.len())
            .map(|i| piles[i % threads].next().expect("hero poster"))
            .collect::<Vec<_>>()
    });

    (units, heroes)
}

/// The icons and the palette they share.
pub struct Gallery {
    /// The colours, by index.
    pub colours: [Rgb; 256],
    /// File name and picture of each icon.
    pub icons: Vec<(String, Picture)>,
}

/// Every icon, taken once.
pub fn gallery() -> &'static Gallery {
    static GALLERY: OnceLock<Gallery> = OnceLock::new();
    GALLERY.get_or_init(|| {
        let mut jobs: Vec<(String, Job)> = Vec::new();
        for (i, (id, s, role)) in rules::side_buildings().into_iter().enumerate() {
            jobs.push((id, Job::Building(s, role, i % 16)));
        }
        for (i, s) in SIDES.iter().enumerate() {
            jobs.push((format!("{}WALL", s.0), Job::Wall(i)));
        }
        for id in crate::infantry::IDS {
            if !id.starts_with("CV") {
                jobs.push((id.to_owned(), Job::Soldier(id)));
            }
        }
        for (i, s) in SIDES.iter().enumerate() {
            for (role, id) in units::fleet(s.0).enumerate() {
                jobs.push((id.to_owned(), Job::Vehicle(id, i, role)));
            }
        }
        for j in &mut jobs {
            j.0.push_str("IC");
        }
        for (name, file) in rules::super_icons() {
            jobs.push((file, Job::Power(name)));
        }
        jobs.push(("XXICON".into(), Job::Blank));
        // The pictures do not depend on each other, so any thread may take
        // any of them; the results keep the order of the list.
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let shots: Vec<Vec<Rgb>> = std::thread::scope(|scope| {
            let hands: Vec<_> = (0..threads)
                .map(|t| {
                    let jobs = &jobs;
                    scope.spawn(move || {
                        let mine = jobs.iter().skip(t).step_by(threads);
                        mine.map(|(id, j)| shoot(id.trim_end_matches("IC"), j))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut piles: Vec<_> = hands
                .into_iter()
                .map(|h| h.join().expect("a camera thread").into_iter())
                .collect();
            (0..jobs.len())
                .map(|i| piles[i % threads].next().expect("a picture for every job"))
                .collect()
        });
        let colours = fit(&shots);
        let icons = jobs
            .into_iter()
            .zip(&shots)
            .map(|((id, _), s)| (id, reduce(s, &colours)))
            .collect();
        Gallery { colours, icons }
    })
}

/// The first index that pictures may use: 0 is transparent and 1 is kept
/// free, as in the other palettes.
const FIRST: usize = 2;

/// How far apart two colours look.
fn gap(a: Rgb, b: Rgb) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let l = 0.30 * d[0] + 0.59 * d[1] + 0.11 * d[2];
    0.6 * d[0] * d[0] + 0.8 * d[1] * d[1] + 0.5 * d[2] * d[2] + 1.5 * l * l
}

/// Fits the palette to all pictures: boxes of colours are cut in two until
/// there are enough, then each colour moves to the middle of what it stands
/// for.
fn fit(shots: &[Vec<Rgb>]) -> [Rgb; 256] {
    // Pool the colours in a grid of five bits a component.
    let mut pool = vec![([0.0f64; 3], 0.0f64); 1 << 15];
    for c in shots.iter().flatten() {
        let q = c.map(|v| (v * 31.0 + 0.5) as usize);
        let e = &mut pool[(q[0] << 10) | (q[1] << 5) | q[2]];
        for (all, v) in e.0.iter_mut().zip(c) {
            *all += f64::from(*v);
        }
        e.1 += 1.0;
    }
    let mut pool: Vec<(Rgb, f32)> = pool
        .into_iter()
        .filter(|e| e.1 > 0.0)
        // Rare colours count for more than their share: they are the lamps.
        .map(|e| (e.0.map(|v| (v / e.1) as f32), (e.1 as f32).powf(0.62)))
        .collect();
    let mut boxes = vec![(0, pool.len())];
    while boxes.len() < 256 - FIRST {
        // Cut the box with the widest spread.
        let spread = |&(a, b): &(usize, usize)| {
            let mut best = (0.0f32, 0);
            for k in 0..3 {
                let w: f32 = pool[a..b].iter().map(|p| p.1).sum();
                let mean = pool[a..b].iter().map(|p| p.0[k] * p.1).sum::<f32>() / w;
                let v: f32 = pool[a..b]
                    .iter()
                    .map(|p| (p.0[k] - mean).powi(2) * p.1)
                    .sum();
                if v > best.0 {
                    best = (v, k);
                }
            }
            best
        };
        let Some((i, (v, k))) = boxes
            .iter()
            .map(spread)
            .enumerate()
            .max_by(|a, b| a.1.0.total_cmp(&b.1.0))
        else {
            break;
        };
        if v <= 0.0 {
            break;
        }
        let (a, b) = boxes[i];
        pool[a..b].sort_by(|x, y| x.0[k].total_cmp(&y.0[k]));
        let half: f32 = pool[a..b].iter().map(|p| p.1).sum::<f32>() / 2.0;
        let (mut sum, mut cut) = (0.0, a);
        while cut < b - 1 && (cut == a || sum < half) {
            sum += pool[cut].1;
            cut += 1;
        }
        boxes[i] = (a, cut);
        boxes.push((cut, b));
    }
    let mut out = [[0.0f32; 3]; 256];
    for round in 0..7 {
        let mut sums = vec![([0.0f32; 3], 0.0f32); 256];
        if round == 0 {
            for (i, &(a, b)) in boxes.iter().enumerate() {
                for p in &pool[a..b] {
                    sums[FIRST + i].0 = plus(sums[FIRST + i].0, p.0, p.1);
                    sums[FIRST + i].1 += p.1;
                }
            }
        } else {
            for p in &pool {
                let i = nearest(p.0, &out);
                sums[i].0 = plus(sums[i].0, p.0, p.1);
                sums[i].1 += p.1;
            }
        }
        for (o, s) in out.iter_mut().zip(&sums).skip(FIRST) {
            if s.1 > 0.0 {
                *o = scaled(s.0, 1.0 / s.1);
            }
        }
    }
    // What the file can hold: six bits a component.
    out.map(|c| c.map(|v| (v * 63.0).round() / 63.0))
}

fn nearest(c: Rgb, among: &[Rgb; 256]) -> usize {
    let mut best = (f32::MAX, FIRST);
    for (i, &p) in among.iter().enumerate().skip(FIRST) {
        let d = gap(c, p);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// A picture in the shared colours, with the finest of dithers.
fn reduce(shot: &[Rgb], colours: &[Rgb; 256]) -> Picture {
    const BAYER: [f32; 16] = [
        0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0,
    ];
    let mut p = Picture::new(W, H);
    for y in 0..H {
        for x in 0..W {
            let k = (BAYER[((x & 3) + 4 * (y & 3)) as usize] / 15.0 - 0.5) * 0.012;
            let c = shot[(y * W + x) as usize].map(|v| (v + k).clamp(0.0, 1.0));
            p.set(x, y, nearest(c, colours) as u8);
        }
    }
    p
}

/// The palette file of the icons.
pub fn palette_file() -> Vec<u8> {
    let mut p = Palette {
        colors: [Rgb8::new(0, 0, 0); 256],
    };
    for (o, c) in p.colors.iter_mut().zip(&gallery().colours) {
        let v = c.map(|v| (v * 255.0).round() as u8);
        *o = Rgb8::new(v[0], v[1], v[2]);
    }
    Palette6::from_palette(&p).write()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No aerial, claw or gun should run under the frame or the name.
    /// Test the coverage before the sky and lettering hide any clipping.
    #[test]
    fn vehicles_fit_their_cameos() {
        for (prefix, _, style, _) in SIDES {
            for (role, id) in units::fleet(prefix).enumerate() {
                let top = Title::new(rules::name_of(id)).top();
                let shot = vehicle_shot(id, style, role);
                let star = Star {
                    model: units::craft(id).whole(),
                    flesh: None,
                };
                let (_, coverage) = film(&star, &shot, top);
                let mut visible = false;
                for (i, &share) in coverage.iter().enumerate() {
                    if share >= 0.5 {
                        let (x, y) = (i as i32 % W, i as i32 / W);
                        assert!(
                            (1..W - 1).contains(&x) && (1..top).contains(&y),
                            "{id} cropped at ({x}, {y})"
                        );
                        visible = true;
                    }
                }
                assert!(visible, "{id} missing");
            }
        }
    }
}
