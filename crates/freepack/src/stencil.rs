//! Stencilled numbers and badges, as on the parts of a model kit.
//!
//! A mark lies on the broadest level place that is open to the sky, by
//! preference on the owner's paint.

use crate::solid::{Mat, Model, V, soft};

/// Digits, three dots wide and five high, a row for each three bits.
const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 3, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 2, 2, 2],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

/// The Choir's badge: an eye under a vault.
const HAMMER: [&str; 5] = [
    ".#####.", //
    "######.", //
    "...#...", //
    "...#...", //
    "...#...",
];

/// The Compact's badge: a globe in its ring.
const GLOBE: [&str; 5] = ["..###..", ".#...#.", "#######", ".#...#.", "..###.."];

const EYE: [&str; 5] = ["..###..", ".#...#.", "#..#..#", "#.###.#", "..###.."];

/// A mark as dots, given by column and row.
#[derive(Clone, Debug)]
pub struct Mark {
    dots: Vec<(i32, i32)>,
    size: (i32, i32),
}

impl Mark {
    /// A number of two digits.
    pub fn number(n: usize) -> Self {
        let mut dots = Vec::new();
        for (k, d) in [n / 10 % 10, n % 10].into_iter().enumerate() {
            for (y, row) in DIGITS[d].iter().enumerate() {
                for x in 0..3 {
                    if row >> (2 - x) & 1 == 1 {
                        dots.push((x + 4 * k as i32, y as i32));
                    }
                }
            }
        }
        Self { dots, size: (7, 5) }
    }

    /// A single digit, for small craft.
    pub fn digit(n: usize) -> Self {
        let dots = Self::number(n % 10).dots;
        let dots = dots.into_iter().filter(|d| d.0 > 3);
        Self {
            dots: dots.map(|(x, y)| (x - 4, y)).collect(),
            size: (3, 5),
        }
    }

    /// The badge of the Choir.
    pub fn eye() -> Self {
        Self::badge(&EYE)
    }

    /// The badge of the Compact.
    pub fn globe() -> Self {
        Self::badge(&GLOBE)
    }

    /// The badge of the Kiln.
    pub fn hammer() -> Self {
        Self::badge(&HAMMER)
    }

    fn badge(rows: &[&str; 5]) -> Self {
        let mut dots = Vec::new();
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                if c == b'#' {
                    dots.push((x as i32, y as i32));
                }
            }
        }
        Self { dots, size: (7, 5) }
    }
}

/// Where a mark lies: its middle, the way it reads, its upward side and the
/// width of a dot.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    mid: V,
    along: V,
    up: V,
    dot: f32,
}

/// The highest surface over a point of the ground.
fn top(m: &Model, x: f32, y: f32) -> Option<(V, V, Mat)> {
    let from = V(x, y, 20.0);
    let (t, n, tone) = m.meet(from, V(0.0, 0.0, -1.0))?;
    Some((from - V(0.0, 0.0, t), n, tone))
}

/// Finds the place for `mark` on `m`. `up` is the sign of y that lies
/// upward when x reads to the right: the two kinds of models differ in it.
/// `over` is what stands on the model and would hide a mark, `eye` the way to
/// the viewer.
pub fn place(
    m: &Model,
    over: &[&Model],
    mark: &Mark,
    (up, eye): (f32, V),
    dots: &[f32],
) -> Option<Place> {
    let (lo, hi) = m.bounds()?;
    let mid = (lo + hi).times(0.5);
    let ways = [
        (V(1.0, 0.0, 0.0), V(0.0, up, 0.0)),
        (V(0.0, up, 0.0), V(-1.0, 0.0, 0.0)),
    ];
    for &dot in dots {
        let (w, h) = (
            (mark.size.0 as f32 / 2.0 + 0.6) * dot,
            (mark.size.1 as f32 / 2.0 + 0.6) * dot,
        );
        let mut best: Option<(f32, Place)> = None;
        let step = 0.05;
        let (nx, ny) = (((hi.0 - lo.0) / step) as i32, ((hi.1 - lo.1) / step) as i32);
        for (i, j) in (0..=nx).flat_map(|i| (0..=ny).map(move |j| (i, j))) {
            let (x, y) = (lo.0 + i as f32 * step, lo.1 + j as f32 * step);
            let Some((p, n, tone)) = top(m, x, y) else {
                continue;
            };
            if n.2 < 0.70 || n.dot(eye) < 0.42 || tone.glow || p.2 < 0.25 * hi.2 {
                continue;
            }
            for (along, up) in ways {
                let level = (0..15).all(|k| {
                    let (a, b) = ((k % 5) as f32 / 2.0 - 1.0, (k / 5) as f32 - 1.0);
                    let q = p + along.times(a * w) + up.times(b * h);
                    let bare = over
                        .iter()
                        .all(|o| o.meet(V(q.0, q.1, 20.0), V(0.0, 0.0, -1.0)).is_none());
                    bare && top(m, q.0, q.1).is_some_and(|(r, nn, t)| {
                        nn.dot(n) > 0.985
                            && (r - p).dot(n).abs() < 0.012
                            && t.house == tone.house
                            && !t.glow
                    })
                });
                let hidden = || {
                    [-0.8, 0.0, 0.8].into_iter().any(|a| {
                        let q = p + along.times(a * w) + n.times(0.02);
                        m.meet(q, eye).is_some()
                    })
                };
                if !level || hidden() {
                    continue;
                }
                let off = (V(p.0, p.1, 0.0) - V(mid.0, mid.1, 0.0)).len();
                let score =
                    if tone.house { 1.0 } else { 0.0 } + 0.6 * p.2 / hi.2.max(0.1) - 0.25 * off;
                if best.is_none_or(|b| score > b.0) {
                    let place = Place {
                        mid: p,
                        along,
                        up,
                        dot,
                    };
                    best = Some((score, place));
                }
            }
        }
        if let Some((_, p)) = best {
            return Some(p);
        }
    }
    None
}

/// Paints `mark` on `m` at `at`, pale on dark ground and dark on pale.
pub fn paint(m: &mut Model, mark: &Mark, at: Place) {
    let Some((_, _, ground)) = top(m, at.mid.0, at.mid.1) else {
        return;
    };
    let c = ground.rgb;
    let tone = if !ground.house && c[0] + c[1] + c[2] > 1.35 {
        soft(0.13, 0.14, 0.16)
    } else {
        soft(0.70, 0.67, 0.58)
    };
    let bare = m.clone();
    let d = at.dot;
    for &(x, y) in &mark.dots {
        let (a, b) = (
            (x as f32 + 0.5 - mark.size.0 as f32 / 2.0) * d,
            (mark.size.1 as f32 / 2.0 - y as f32 - 0.5) * d,
        );
        let q = at.mid + at.along.times(a) + at.up.times(b);
        if let Some((p, _, _)) = top(&bare, q.0, q.1) {
            m.slab(p - V(d / 2.0, d / 2.0, 0.020), V(d, d, 0.030), tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solid::{HOUSE, mat};

    /// A mark goes to the owner's paint and never under a turret.
    #[test]
    fn marks_lie_open_on_paint() {
        let mut m = Model::new();
        m.slab(V(0.0, 0.0, 0.0), V(1.0, 0.5, 0.3), mat(0.4, 0.4, 0.4));
        m.slab(V(1.0, 0.0, 0.0), V(1.0, 0.5, 0.3), HOUSE);
        let mark = Mark::number(42);
        let p = place(&m, &[], &mark, (1.0, V(0.0, 0.0, 1.0)), &[0.05]).unwrap();
        assert!(p.mid.0 > 1.0);
        let mut turret = Model::new();
        turret.slab(V(1.0, 0.0, 0.3), V(1.0, 0.5, 0.3), HOUSE);
        let p = place(&m, &[&turret], &mark, (1.0, V(0.0, 0.0, 1.0)), &[0.05]).unwrap();
        assert!(p.mid.0 < 1.0);
        let n = m.clone();
        paint(&mut m, &mark, p);
        assert!(
            m.meet(p.mid + V(0.0, 0.0, 9.0), V(0.0, 0.0, -1.0))
                .is_some()
        );
        assert_ne!(n.bounds(), m.bounds());
    }
}
