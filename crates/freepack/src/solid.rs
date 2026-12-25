//! Solid models built from a few primitives, and the two ways the pack uses
//! them: ray-traced isometric sprites with shadows, and voxel models.
//!
//! Sprite space is in cells: x toward map east, y toward map south, z up,
//! all on one scale (a cell is one unit wide and [`LEVEL`] is one height
//! level).

use crate::palette::{self, Ramp, Rgb};

/// Screen pixels per unit of height.
const Z_PIXELS: f32 = 15.0 / LEVEL;
/// One height level in cells: 104 leptons of 256.
// spec: S-0101 (a level lifts 15 pixels; glossary: 104 leptons)
pub const LEVEL: f32 = 104.0 / 256.0;

/// A point or direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct V(pub f32, pub f32, pub f32);

impl V {
    /// The dot product.
    pub fn dot(self, o: V) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }
    /// The cross product.
    pub fn cross(self, o: V) -> V {
        V(
            self.1 * o.2 - self.2 * o.1,
            self.2 * o.0 - self.0 * o.2,
            self.0 * o.1 - self.1 * o.0,
        )
    }
    /// Scaled by `k`.
    pub fn times(self, k: f32) -> V {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
    /// The length.
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    /// The unit vector (or itself when zero).
    pub fn unit(self) -> V {
        let l = self.len();
        if l > 0.0 { self.times(1.0 / l) } else { self }
    }
    /// Turned about the z axis by `a` radians, x toward y.
    pub fn yaw(self, a: f32) -> V {
        let (s, c) = a.sin_cos();
        V(self.0 * c - self.1 * s, self.0 * s + self.1 * c, self.2)
    }
}

impl std::ops::Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}

impl std::ops::Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
}

/// Surface detail, as a function of position. The number is the spacing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pattern {
    /// Plain.
    Plain,
    /// Plates with dark seams.
    Panels(f32),
    /// A vehicle's hull: bevelled plates of three shades, some with a
    /// recessed hatch.
    Hull(f32),
    /// Lit windows on upright faces.
    Windows(f32),
    /// Of a lamp: a glass vat between two heights, not quite full.
    Vat(f32, f32),
    /// Ribs along the slope or height.
    Ribs(f32),
    /// Courses of brick on upright faces.
    Bricks(f32),
    /// Diagonal warning stripes.
    Hazard(f32),
    /// Folded skin with veins and pores of about this size.
    Flesh(f32),
    /// Soft organic mottling.
    Mottle(f32),
    /// Clumps of leaves of about this size, bright over dark hollows.
    Leaves(f32),
}

/// What a part is made of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat {
    /// Base colour; its brightness alone counts for house colour.
    pub rgb: Rgb,
    /// Drawn in the owner's colour.
    pub house: bool,
    /// Gives its own light.
    pub glow: bool,
    /// Surface detail.
    pub pattern: Pattern,
    /// How much it mirrors its surroundings: 0 cloth or earth, 1 chrome.
    pub metal: f32,
}

/// A plain material.
pub const fn mat(r: f32, g: f32, b: f32) -> Mat {
    Mat {
        rgb: [r, g, b],
        house: false,
        glow: false,
        pattern: Pattern::Plain,
        metal: 0.45,
    }
}

/// Cloth, stone, earth: a material without gloss.
pub const fn soft(r: f32, g: f32, b: f32) -> Mat {
    mat(r, g, b).metal(0.0)
}

/// The owner's colour.
pub const HOUSE: Mat = Mat {
    rgb: [0.82; 3],
    house: true,
    glow: false,
    pattern: Pattern::Plain,
    metal: 0.45,
};

/// A lamp of this colour.
pub const fn glow(r: f32, g: f32, b: f32) -> Mat {
    Mat {
        rgb: [r, g, b],
        house: false,
        glow: true,
        pattern: Pattern::Plain,
        metal: 0.0,
    }
}

impl Mat {
    /// The same material with surface detail.
    pub const fn with(mut self, pattern: Pattern) -> Mat {
        self.pattern = pattern;
        self
    }
    /// The same material as polished as `k` says.
    pub const fn metal(mut self, k: f32) -> Mat {
        self.metal = k;
        self
    }
    /// The same material in another colour.
    pub fn tint(mut self, rgb: Rgb) -> Mat {
        self.rgb = rgb;
        self
    }
    /// Its colour scaled by `k`.
    pub fn dim(mut self, k: f32) -> Mat {
        self.rgb = self.rgb.map(|c| c * k);
        self
    }
}

#[derive(Clone, Debug)]
enum Shape {
    /// Convex: outward unit normals with their distances.
    Hull(Vec<(V, f32)>),
    /// A capped cone frustum: base centre, unit axis, height, radii.
    Cone(V, V, f32, f32, f32),
    /// An ellipsoid: centre and orthogonal semi-axes.
    Ball(V, [V; 3]),
}

impl Shape {
    /// The distance along the ray and the normal where it enters.
    fn hit(&self, o: V, d: V) -> Option<(f32, V)> {
        match self {
            Shape::Hull(planes) => {
                let (mut near, mut far, mut n) = (f32::MIN, f32::MAX, V(0.0, 0.0, 1.0));
                for &(p, k) in planes {
                    let (nd, no) = (p.dot(d), k - p.dot(o));
                    if nd.abs() < 1e-7 {
                        if no < 0.0 {
                            return None;
                        }
                        continue;
                    }
                    let t = no / nd;
                    if nd < 0.0 {
                        if t > near {
                            near = t;
                            n = p;
                        }
                    } else {
                        far = far.min(t);
                    }
                }
                (near < far && near > 0.0).then_some((near, n))
            }
            &Shape::Cone(b, a, h, r0, r1) => {
                let mut best: Option<(f32, V)> = None;
                let mut take = |t: f32, n: V| {
                    if t > 1e-5 && best.is_none_or(|(s, _)| t < s) {
                        best = Some((t, n));
                    }
                };
                let w = o - b;
                let (dz, wz) = (d.dot(a), w.dot(a));
                let (dp, wp) = (d - a.times(dz), w - a.times(wz));
                let k = (r1 - r0) / h;
                // |wp + t dp|² = (r0 + k (wz + t dz))²
                let r = r0 + k * wz;
                let qa = dp.dot(dp) - k * k * dz * dz;
                let qb = wp.dot(dp) - r * k * dz;
                let qc = wp.dot(wp) - r * r;
                let disc = qb * qb - qa * qc;
                if qa.abs() > 1e-9 && disc >= 0.0 {
                    let s = disc.sqrt();
                    for t in [(-qb - s) / qa, (-qb + s) / qa] {
                        let z = wz + t * dz;
                        if (0.0..=h).contains(&z) && r0 + k * z >= 0.0 {
                            let side = (wp + dp.times(t)).unit();
                            take(t, (side - a.times(k)).unit());
                        }
                    }
                }
                if dz.abs() > 1e-7 {
                    for (z, r, n) in [(0.0, r0, a.times(-1.0)), (h, r1, a)] {
                        let t = (z - wz) / dz;
                        if (wp + dp.times(t)).len() <= r {
                            take(t, n);
                        }
                    }
                }
                best
            }
            Shape::Ball(c, axes) => {
                let w = o - *c;
                let l = |v: V| {
                    V(
                        v.dot(axes[0]) / axes[0].dot(axes[0]),
                        v.dot(axes[1]) / axes[1].dot(axes[1]),
                        v.dot(axes[2]) / axes[2].dot(axes[2]),
                    )
                };
                let (p, q) = (l(w), l(d));
                let (a, b, k) = (q.dot(q), p.dot(q), p.dot(p) - 1.0);
                let disc = b * b - a * k;
                if disc < 0.0 {
                    return None;
                }
                let t = (-b - disc.sqrt()) / a;
                (t > 1e-5).then(|| (t, self.normal(o + d.times(t))))
            }
        }
    }

    /// Whether `p` is inside.
    fn holds(&self, p: V) -> bool {
        match self {
            Shape::Hull(planes) => planes.iter().all(|&(n, k)| n.dot(p) <= k + 1e-4),
            &Shape::Cone(b, a, h, r0, r1) => {
                let z = (p - b).dot(a);
                (-1e-4..=h + 1e-4).contains(&z)
                    && (p - b - a.times(z)).len() <= r0 + (r1 - r0) * z / h + 1e-4
            }
            Shape::Ball(c, axes) => {
                axes.iter()
                    .map(|a| ((p - *c).dot(*a) / a.dot(*a)).powi(2))
                    .sum::<f32>()
                    <= 1.0
            }
        }
    }

    /// The outward normal of the surface near `p`.
    fn normal(&self, p: V) -> V {
        match self {
            Shape::Hull(planes) => {
                planes
                    .iter()
                    .map(|&(n, k)| (n.dot(p) - k, n))
                    .fold(
                        (f32::MIN, V(0.0, 0.0, 1.0)),
                        |a, b| if b.0 > a.0 { b } else { a },
                    )
                    .1
            }
            &Shape::Cone(b, a, h, r0, r1) => {
                let z = (p - b).dot(a);
                let side = p - b - a.times(z);
                let r = r0 + (r1 - r0) * z / h;
                if h - z < r - side.len() {
                    a
                } else if z < r - side.len() {
                    a.times(-1.0)
                } else {
                    (side.unit() - a.times((r1 - r0) / h)).unit()
                }
            }
            Shape::Ball(c, axes) => {
                let w = p - *c;
                let mut n = V(0.0, 0.0, 0.0);
                for a in axes {
                    n = n + a.times(w.dot(*a) / a.dot(*a).powi(2));
                }
                n.unit()
            }
        }
    }

    /// The box around it.
    fn bounds(&self) -> (V, V) {
        let around = |c: V, r: V| (c - r, c + r);
        match self {
            Shape::Hull(planes) => {
                // The corners are where three faces meet inside the hull.
                let (mut lo, mut hi) = (V(9.0, 9.0, 9.0), V(-9.0, -9.0, -9.0));
                for (i, a) in planes.iter().enumerate() {
                    for (j, b) in planes.iter().enumerate().skip(i + 1) {
                        for c in &planes[j + 1..] {
                            let bc = b.0.cross(c.0);
                            let det = a.0.dot(bc);
                            if det.abs() < 1e-6 {
                                continue;
                            }
                            let p = (bc.times(a.1)
                                + c.0.cross(a.0).times(b.1)
                                + a.0.cross(b.0).times(c.1))
                            .times(1.0 / det);
                            if planes.iter().all(|&(n, k)| n.dot(p) <= k + 1e-3) {
                                lo = V(lo.0.min(p.0), lo.1.min(p.1), lo.2.min(p.2));
                                hi = V(hi.0.max(p.0), hi.1.max(p.1), hi.2.max(p.2));
                            }
                        }
                    }
                }
                (lo, hi)
            }
            &Shape::Cone(b, a, h, r0, r1) => {
                let e = |r: f32| {
                    V(
                        r * (1.0 - a.0 * a.0).max(0.0).sqrt(),
                        r * (1.0 - a.1 * a.1).max(0.0).sqrt(),
                        r * (1.0 - a.2 * a.2).max(0.0).sqrt(),
                    )
                };
                let (p, q) = (around(b, e(r0)), around(b + a.times(h), e(r1)));
                (
                    V(p.0.0.min(q.0.0), p.0.1.min(q.0.1), p.0.2.min(q.0.2)),
                    V(p.1.0.max(q.1.0), p.1.1.max(q.1.1), p.1.2.max(q.1.2)),
                )
            }
            Shape::Ball(c, x) => {
                let e = |f: fn(&V) -> f32| x.iter().map(|a| f(a) * f(a)).sum::<f32>().sqrt();
                around(*c, V(e(|a| a.0), e(|a| a.1), e(|a| a.2)))
            }
        }
    }

    fn yaw(&mut self, a: f32) {
        match self {
            Shape::Hull(p) => p.iter_mut().for_each(|p| p.0 = p.0.yaw(a)),
            Shape::Cone(b, x, ..) => {
                *b = b.yaw(a);
                *x = x.yaw(a);
            }
            Shape::Ball(c, x) => {
                *c = c.yaw(a);
                x.iter_mut().for_each(|x| *x = x.yaw(a));
            }
        }
    }

    fn mirror_y(&mut self) {
        let m = |v: &mut V| v.1 = -v.1;
        match self {
            Shape::Hull(p) => p.iter_mut().for_each(|p| m(&mut p.0)),
            Shape::Cone(b, x, ..) => {
                m(b);
                m(x);
            }
            Shape::Ball(c, x) => {
                m(c);
                x.iter_mut().for_each(m);
            }
        }
    }

    fn scale(&mut self, k: f32) {
        match self {
            Shape::Hull(p) => p.iter_mut().for_each(|p| p.1 *= k),
            Shape::Cone(b, _, h, r0, r1) => {
                *b = b.times(k);
                *h *= k;
                *r0 *= k;
                *r1 *= k;
            }
            Shape::Ball(c, x) => {
                *c = c.times(k);
                x.iter_mut().for_each(|x| *x = x.times(k));
            }
        }
    }

    fn shift(&mut self, by: V) {
        match self {
            Shape::Hull(p) => p.iter_mut().for_each(|p| p.1 += p.0.dot(by)),
            Shape::Cone(b, ..) => *b = *b + by,
            Shape::Ball(c, _) => *c = *c + by,
        }
    }
}

/// A model: primitives with their materials.
#[derive(Clone, Debug, Default)]
pub struct Model {
    parts: Vec<(Shape, Mat)>,
    /// Where smoke or spores rise, with their strength.
    pub vents: Vec<(V, f32)>,
    /// What is broken out of it: everything within the radius of a point and
    /// above it.
    bites: Vec<(V, f32)>,
    /// The first of the parts that no break touches: the bared frame.
    firm: Option<u16>,
    /// What fell because nothing holds it any longer.
    fallen: Option<std::sync::Arc<Cells>>,
    /// What leaks out of the breaks beside fire: a side's own glow.
    pub leak: Option<Rgb>,
}

/// Whether a point lies in one of the floors inside a building.
fn storey(p: V) -> bool {
    (p.2 - 0.02).rem_euclid(0.46) < 0.040
}

/// Marked cells of the space around a model.
#[derive(Debug)]
struct Cells {
    lo: V,
    n: [i32; 3],
    on: Vec<bool>,
}

/// The size of a cell and the samples along its side.
const CELL: f32 = 0.075;
const FINE: i32 = 3;

impl Cells {
    fn slot(&self, x: i32, y: i32, z: i32) -> Option<usize> {
        let [a, b, c] = self.n;
        ((0..a).contains(&x) && (0..b).contains(&y) && (0..c).contains(&z))
            .then(|| ((z * b + y) * a + x) as usize)
    }
    fn holds(&self, p: V) -> bool {
        let q = (p - self.lo).times(1.0 / CELL);
        self.slot(q.0.floor() as i32, q.1.floor() as i32, q.2.floor() as i32)
            .is_some_and(|i| self.on[i])
    }
    /// The marked cells within `reach` steps of one of `from`, all the way
    /// if `on` leads there.
    fn flood(&self, on: &[bool], ground: f32) -> Vec<bool> {
        let mut seen = vec![false; on.len()];
        let mut next = Vec::new();
        let low = ((ground - self.lo.2) / CELL).ceil() as i32;
        for z in 0..low.clamp(1, self.n[2]) {
            for y in 0..self.n[1] {
                for x in 0..self.n[0] {
                    next.push((x, y, z));
                }
            }
        }
        while let Some((x, y, z)) = next.pop() {
            let Some(i) = self.slot(x, y, z) else {
                continue;
            };
            if !on[i] || std::mem::replace(&mut seen[i], true) {
                continue;
            }
            for k in 0..27 {
                next.push((x + k % 3 - 1, y + k / 3 % 3 - 1, z + k / 9 - 1));
            }
        }
        seen
    }
}

impl Model {
    /// An empty model.
    pub fn new() -> Self {
        Self::default()
    }

    /// All its materials but lamps and the owner's paint, lightened by `k`.
    pub fn tone(&mut self, k: f32) {
        for (_, m) in &mut self.parts {
            if !m.glow && !m.house {
                *m = m.dim(k);
            }
        }
    }

    fn put(&mut self, s: Shape, m: Mat) -> &mut Self {
        self.parts.push((s, m));
        self
    }

    /// A box from its lowest corner and its size.
    pub fn slab(&mut self, at: V, size: V, m: Mat) -> &mut Self {
        self.wedge(at, size, 0.0, 0.0, m)
    }

    /// A box whose top is drawn in by `ix` on both x sides and `iy` on both
    /// y sides: a roof (`iy` half the depth gives a ridge along x) or a
    /// tapered body.
    pub fn wedge(&mut self, at: V, size: V, ix: f32, iy: f32, m: Mat) -> &mut Self {
        self.taper(at, size, [ix, ix, iy, iy], m)
    }

    /// A box whose top is drawn in by `i` on its low x, high x, low y and
    /// high y sides.
    pub fn taper(&mut self, at: V, size: V, i: [f32; 4], m: Mat) -> &mut Self {
        let far = at + size;
        let slope = |n: V, i: f32| {
            let v = V(n.0 * size.2, n.1 * size.2, i);
            v.unit()
        };
        let (a, b) = (V(-1.0, 0.0, 0.0), V(1.0, 0.0, 0.0));
        let (c, d) = (V(0.0, -1.0, 0.0), V(0.0, 1.0, 0.0));
        let mut planes = vec![(V(0.0, 0.0, -1.0), -at.2), (V(0.0, 0.0, 1.0), far.2)];
        for (n, p, i) in [(a, at, i[0]), (b, far, i[1]), (c, at, i[2]), (d, far, i[3])] {
            let n = slope(n, i);
            planes.push((n, n.dot(V(p.0, p.1, at.2))));
        }
        self.put(Shape::Hull(planes), m)
    }

    /// A place where smoke or spores rise.
    pub fn vent(&mut self, at: V, strength: f32) -> &mut Self {
        self.vents.push((at, strength));
        self
    }

    /// A cylinder or cone between two points.
    pub fn cone(&mut self, from: V, to: V, r0: f32, r1: f32, m: Mat) -> &mut Self {
        let a = to - from;
        self.put(Shape::Cone(from, a.unit(), a.len(), r0, r1), m)
    }

    /// A stone with flat broken faces about `at`, of radii `r`.
    pub fn boulder(&mut self, at: V, r: V, seed: i32, m: Mat) -> &mut Self {
        self.put(Shape::Hull(Self::facets(at, r, seed)), m)
    }

    /// What lies on a boulder of the same figures, above the height `z`: its
    /// own planes, a little `thick`er.
    pub fn drift(&mut self, (at, r, seed): (V, V, i32), z: f32, thick: f32, m: Mat) -> &mut Self {
        let mut planes = Self::facets(at, r, seed);
        for (n, k) in &mut planes {
            *k += thick * n.2.max(0.15);
        }
        // Its foot runs aslant, as the wind left it.
        for a in [0.4f32, 2.5, 4.6] {
            let n = V(0.42 * a.cos(), 0.42 * a.sin(), -1.0).unit();
            planes.push((n, n.dot(V(at.0, at.1, z))));
        }
        self.put(Shape::Hull(planes), m)
    }

    fn facets(at: V, r: V, seed: i32) -> Vec<(V, f32)> {
        let mut planes = Vec::new();
        for i in 0..15 {
            let q = |k: i32| noise(i, k, seed);
            // Spread evenly over the sphere, then shaken.
            let z = 1.0 - (i as f32 + 0.5) / 7.5;
            let a = i as f32 * 2.4 + 0.9 * q(1);
            let w = (1.0 - z * z).max(0.0).sqrt();
            let n = V(
                w * a.cos() + 0.3 * (q(2) - 0.5),
                w * a.sin() + 0.3 * (q(3) - 0.5),
                z,
            )
            .unit();
            let n = V(n.0 / r.0, n.1 / r.1, n.2 / r.2);
            let k = (0.66 + 0.26 * q(4)) / n.len();
            let n = n.unit();
            planes.push((n, n.dot(at) + k));
        }
        planes
    }

    /// A block between a rectangle about `from` and one about `to`; `x` and
    /// `y` are unit directions, `a` and `b` the half sizes along them.
    pub fn block(
        &mut self,
        (from, to): (V, V),
        (x, y): (V, V),
        a: (f32, f32),
        b: (f32, f32),
        m: Mat,
    ) -> &mut Self {
        let axis = (to - from).unit();
        let up = x.cross(y).unit();
        let up = if up.dot(axis) < 0.0 {
            up.times(-1.0)
        } else {
            up
        };
        let mut planes = vec![(up, up.dot(to)), (up.times(-1.0), -up.dot(from))];
        for (d, e, p, q) in [(x, y, a.0, b.0), (y, x, a.1, b.1)] {
            for s in [-1.0, 1.0] {
                let foot = from + d.times(s * p);
                let n = e.cross(to + d.times(s * q) - foot).unit();
                let n = n.times((n.dot(d) * s).signum());
                planes.push((n, n.dot(foot)));
            }
        }
        self.put(Shape::Hull(planes), m)
    }

    /// A cylinder between two points.
    pub fn rod(&mut self, from: V, to: V, r: f32, m: Mat) -> &mut Self {
        self.cone(from, to, r, r, m)
    }

    /// An ellipsoid with its semi-axes along the coordinate axes.
    pub fn ball(&mut self, c: V, r: V, m: Mat) -> &mut Self {
        let axes = [V(r.0, 0.0, 0.0), V(0.0, r.1, 0.0), V(0.0, 0.0, r.2)];
        self.put(Shape::Ball(c, axes), m)
    }

    /// Adds another model's parts.
    pub fn add(&mut self, o: &Model) -> &mut Self {
        self.parts.extend(o.parts.iter().cloned());
        self.vents.extend(&o.vents);
        self
    }

    /// Adds a frame that stands where the walls around it broke away. Add
    /// nothing else after it.
    pub fn bare(&mut self, o: &Model) -> &mut Self {
        self.firm.get_or_insert(self.parts.len() as u16);
        self.add(o)
    }

    /// This model with every primitive changed by `f`.
    fn each(&self, f: impl Fn(&mut Shape)) -> Model {
        let mut out = self.clone();
        out.parts.iter_mut().for_each(|p| f(&mut p.0));
        out
    }

    /// Turned about the z axis, x toward y.
    pub fn yaw(&self, a: f32) -> Model {
        self.each(|s| s.yaw(a))
    }
    /// Moved.
    pub fn at(&self, by: V) -> Model {
        let mut out = self.each(|s| s.shift(by));
        out.vents.iter_mut().for_each(|v| v.0 = v.0 + by);
        out
    }
    /// Scaled about the origin.
    pub fn scale(&self, k: f32) -> Model {
        self.each(|s| s.scale(k))
    }
    /// With y reversed (voxel models have y to the left).
    pub fn mirror_y(&self) -> Model {
        self.each(Shape::mirror_y)
    }

    /// With every colour scaled and lamps put out: the wrecked look.
    pub fn charred(&self, k: f32) -> Model {
        let mut out = self.clone();
        for (i, (_, m)) in out.parts.iter_mut().enumerate() {
            if m.glow {
                *m = mat(0.10, 0.09, 0.08);
            } else {
                *m = m.dim(if i % 3 == 0 { k * 0.7 } else { k });
            }
        }
        out
    }

    /// With every colour multiplied by `k`, but for its lamps and the first
    /// part, the paving it stands on.
    pub fn tinted(&self, k: [f32; 3]) -> Model {
        let mut out = self.clone();
        for (_, m) in out.parts.iter_mut().skip(1).filter(|p| !p.1.glow) {
            m.rgb = [0, 1, 2].map(|i| (m.rgb[i] * k[i]).min(1.0));
        }
        out
    }

    /// With about the share `k` of its lamps gone out.
    pub fn doused(&self, k: f32, seed: i32) -> Model {
        let mut out = self.clone();
        for (i, (_, m)) in out.parts.iter_mut().enumerate() {
            if m.glow && noise(i as i32, 7, seed) < k {
                *m = mat(0.055, 0.055, 0.065).metal(0.5);
            }
        }
        out
    }

    /// Lets go what the breaks left without a hold.
    fn settle(&mut self) {
        let Some((lo, hi)) = self.bounds() else {
            return;
        };
        let lo = lo - V(CELL, CELL, CELL);
        let n = [hi.0 - lo.0, hi.1 - lo.1, hi.2 - lo.2].map(|v| (v / CELL) as i32 + 2);
        let size = (n[0] * n[1] * n[2]) as usize;
        let mut cells = Cells {
            lo,
            n,
            on: Vec::new(),
        };
        let (mut whole, mut left) = (vec![false; size], vec![false; size]);
        let step = CELL / FINE as f32;
        for (shape, _) in &self.parts {
            let (a, b) = shape.bounds();
            let from = [a.0 - lo.0, a.1 - lo.1, a.2 - lo.2].map(|v| (v / step) as i32);
            let to = [b.0 - lo.0, b.1 - lo.1, b.2 - lo.2].map(|v| (v / step) as i32 + 1);
            for z in from[2]..=to[2] {
                for y in from[1]..=to[1] {
                    for x in from[0]..=to[0] {
                        let Some(i) = cells.slot(x / FINE, y / FINE, z / FINE) else {
                            continue;
                        };
                        if left[i] {
                            continue;
                        }
                        let p = lo + V(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5).times(step);
                        if shape.holds(p) {
                            whole[i] = true;
                            left[i] = !self.lost(p);
                        }
                    }
                }
            }
        }
        let ground = 0.10;
        let (before, after) = (cells.flood(&whole, ground), cells.flood(&left, ground));
        let mut gone: Vec<bool> = (0..size)
            .map(|i| left[i] && before[i] && !after[i])
            .collect();
        // What hung by something too thin to be sampled falls as well, once
        // a break has come close to it.
        let mut seen = vec![false; size];
        for i in 0..size {
            if seen[i] || !left[i] || before[i] || after[i] {
                continue;
            }
            let (mut lump, mut next, mut near) = (Vec::new(), vec![i], false);
            while let Some(i) = next.pop() {
                if !left[i] || before[i] || std::mem::replace(&mut seen[i], true) {
                    continue;
                }
                lump.push(i);
                let j = i as i32;
                let (x, y, z) = (j % n[0], j / n[0] % n[1], j / n[0] / n[1]);
                let p = lo + V(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5).times(CELL);
                near |= self.bites.iter().any(|b| (b.0 - p).len() < b.1 + 0.30);
                for k in 0..27 {
                    next.extend(cells.slot(x + k % 3 - 1, y + k / 3 % 3 - 1, z + k / 9 - 1));
                }
            }
            if near {
                for i in lump {
                    gone[i] = true;
                }
            }
        }
        // What is too thin to be met by a sample goes with its neighbours.
        let mut on = gone.clone();
        for z in 0..n[2] {
            for y in 0..n[1] {
                for x in 0..n[0] {
                    let near = |k: i32| {
                        cells
                            .slot(x + k % 3 - 1, y + k / 3 % 3 - 1, z + k / 9 - 1)
                            .is_some_and(|i| gone[i])
                    };
                    if let Some(i) = cells.slot(x, y, z)
                        && !after[i]
                        && (0..27).any(near)
                    {
                        on[i] = true;
                    }
                }
            }
        }
        cells.on = on;
        self.fallen = Some(std::sync::Arc::new(cells));
    }

    /// The breaks: points with their radii.
    pub fn breaks(&self) -> &[(V, f32)] {
        &self.bites
    }

    /// Whether the point is broken out. The breaks are ragged.
    fn lost(&self, p: V) -> bool {
        self.fallen.as_ref().is_some_and(|f| f.holds(p))
            // The floor stays.
            || p.2 > 0.055 && self.bites.iter().any(|&(c, r)| {
                let d = V(p.0 - c.0, p.1 - c.1, (p.2 - c.2).min(0.0));
                // Beyond the farthest rag of it, as most points are.
                if d.dot(d) > 1.36 * r * r {
                    return false;
                }
                // The outline is the same at every height above the point, so
                // that no crumbs hang in the air.
                let a = (p.0 - p.1) / 0.11 + 60.0;
                let b = (p.2.min(c.2) * 1.2 - p.0 - p.1) / 0.11 + 60.0;
                let r = r * (0.88 + 0.28 * smooth(a, b, 23));
                // Storeys stand out into the hole with a broken edge.
                let r = if storey(p) {
                    r * (0.70 + 0.28 * smooth(p.0 / 0.07 + 60.0, p.1 / 0.07 + 60.0, 24))
                } else {
                    r
                };
                d.dot(d) < r * r
            })
    }

    /// The first surface that a ray meets, looking into what is broken open.
    fn struck(&self, balls: &[(V, f32)], among: &[u16], o: V, d: V) -> Option<(f32, V, Mat)> {
        let Some(firm) = self.firm else {
            return self.torn(balls, among, o, d);
        };
        let cut = among.partition_point(|&i| i < firm);
        let torn = self.torn(balls, &among[..cut], o, d);
        let bare = self.first(balls, &among[cut..], o, d);
        match (torn, bare) {
            (Some(a), Some(b)) => Some(if a.0 < b.0 { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    /// The same for the parts that breaks go through.
    fn torn(&self, balls: &[(V, f32)], among: &[u16], o: V, d: V) -> Option<(f32, V, Mat)> {
        const STEP: f32 = 0.012;
        let mut gone = 0.0;
        for _ in 0..12 {
            let (t, n, m) = self.first(balls, among, o + d.times(gone), d)?;
            gone += t;
            if !self.lost(o + d.times(gone)) {
                return Some((gone, n, m));
            }
            while self.lost(o + d.times(gone)) {
                gone += STEP;
                if gone > 60.0 {
                    return None;
                }
            }
            let p = o + d.times(gone);
            if let Some((m, _)) = self.sample(balls, p) {
                // The raw break: charred stuff, still glowing in the cracks.
                let (c, _) = self.bites.iter().copied().min_by(|a, b| {
                    let k = |b: &(V, f32)| (V(b.0.0, b.0.1, p.2.max(b.0.2)) - p).len() / b.1;
                    k(a).total_cmp(&k(b))
                })?;
                let n = (V(c.0, c.1, p.2.max(c.2)) - p).unit();
                // Fire sits in a few places, hottest in the middle.
                // Three crossed fields, so that no side shows it as a strip.
                let field = |s: f32, seed: i32| {
                    let q = p.times(1.0 / s) + V(70.0, 70.0, 70.0);
                    let a = smooth(q.0 + 0.4 * q.2, q.1 - 0.3 * q.2, seed);
                    let b = smooth(q.1 + 0.5 * q.0, q.2, seed + 1);
                    let c = smooth(q.0 - 0.5 * q.1, q.2, seed + 2);
                    0.5 + 1.5 * ((a + b + c) / 3.0 - 0.5)
                };
                let fire = field(0.20, 29);
                let lick = field(0.05, 33);
                // A building is hollow: behind the torn edge of its skin lie
                // rooms, with floors, columns and the far wall in the dark.
                let raw = |m: Mat| {
                    if m.house || m.glow {
                        mat(0.30, 0.29, 0.28)
                    } else {
                        m
                    }
                };
                let side = |v: V| self.sample(balls, p + v).is_none();
                const SKIN: f32 = 0.034;
                let edge = side(V(SKIN, 0.0, 0.0))
                    || side(V(-SKIN, 0.0, 0.0))
                    || side(V(0.0, SKIN, 0.0))
                    || side(V(0.0, -SKIN, 0.0))
                    || side(V(0.0, 0.0, SKIN));
                if edge || storey(p) {
                    // Torn plate and broken slabs are bright along the break.
                    let m = raw(m);
                    let k = 0.95 + 0.45 * lick;
                    let add = if edge { 0.13 } else { 0.20 };
                    let c = m.rgb.map(|v| (v * k + add).min(0.72));
                    let n = (n.times(0.65) + V(0.0, 0.0, 0.40)).unit();
                    return Some((gone, n, mat(c[0], c[1], c[2])));
                }
                let mut far = 0.0;
                let inner = loop {
                    far += 0.02;
                    if far > 1.8 {
                        break None;
                    }
                    let q = p + d.times(far);
                    if self.lost(q) {
                        continue;
                    }
                    let Some((m, _)) = self.sample(balls, q) else {
                        break Some((q, 0, m));
                    };
                    if storey(q) && d.2 < 0.0 {
                        break Some((q, 1, m));
                    }
                    let post = |v: f32| (v + 0.11).rem_euclid(0.33) < 0.050;
                    if post(q.0) && post(q.1) {
                        break Some((q, 2, m));
                    }
                };
                let Some((q, kind, m)) = inner else {
                    gone += far;
                    continue;
                };
                // Half of the places burn, the others leak.
                let leak = self.leak.filter(|_| field(0.55, 41) > 0.42);
                let fire = fire + 0.20 * (lick - 0.5);
                if fire > 0.80 && kind == 1 {
                    let m = match leak {
                        Some([r, g, b]) => glow(r, g, b),
                        None => glow(1.0, 0.38, 0.08),
                    };
                    return Some((gone + far, V(0.0, 0.0, 1.0), m));
                }
                // It gets darker the deeper one looks, but for the firelight.
                let dim = 0.62 * (-2.2 * far).exp();
                let warm = ((fire - 0.56) / 0.24).clamp(0.0, 1.0).powi(2);
                let light = leak.unwrap_or([1.0, 0.42, 0.12]);
                let c = raw(m).rgb;
                let (c, n) = match kind {
                    0 => {
                        // Studs on the back of the far wall.
                        let u = q.0 * 0.7 - q.1 * 0.7;
                        let k = if u.rem_euclid(0.13) < 0.035 {
                            1.25
                        } else {
                            0.62
                        };
                        (c.map(|v| (0.5 * v + 0.07) * k), V(-d.0, -d.1, 0.15).unit())
                    }
                    1 => {
                        let k = 0.75 + 0.5 * smooth(q.0 / 0.05 + 80.0, q.1 / 0.05 + 80.0, 37);
                        ([0.56 * k, 0.52 * k, 0.46 * k], V(0.0, 0.0, 1.0))
                    }
                    _ => (c.map(|v| 0.9 * v + 0.24), V(-d.0, -d.1, 0.0).unit()),
                };
                let c = [0, 1, 2].map(|i| (c[i] * dim + 0.55 * warm * light[i]).min(0.9));
                return Some((gone + far, n, mat(c[0], c[1], c[2])));
            }
        }
        None
    }

    /// The nearest part that a ray meets; `balls` are [`Model::balls`].
    pub fn trace(&self, balls: &[(V, f32)], o: V, d: V) -> Option<(f32, V, Mat)> {
        let mut best: Option<(f32, V, Mat)> = None;
        for ((s, m), &(c, r)) in self.parts.iter().zip(balls) {
            let w = c - o;
            let t = w.dot(d);
            if w.dot(w) - t * t <= r
                && let Some((t, n)) = s.hit(o, d)
                && best.is_none_or(|b| t < b.0)
            {
                best = Some((t, n, *m));
            }
        }
        best
    }

    /// The light that `lamps` throw on a point of this model.
    pub fn shine(&self, lamps: &[(V, V, Rgb)], p: V, n: V) -> Rgb {
        shine(lamps, p, n)
    }

    /// The first surface of any part that a ray meets: how far off it is, its
    /// normal and its material.
    pub fn meet(&self, o: V, d: V) -> Option<(f32, V, Mat)> {
        let all: Vec<u16> = (0..self.parts.len() as u16).collect();
        self.first(&self.balls(), &all, o, d)
    }

    /// The nearest of the parts in `among` that a ray meets.
    fn first(&self, balls: &[(V, f32)], among: &[u16], o: V, d: V) -> Option<(f32, V, Mat)> {
        let mut best: Option<(f32, V, Mat)> = None;
        for &i in among {
            let (s, m) = &self.parts[usize::from(i)];
            let (c, r) = balls[usize::from(i)];
            let w = c - o;
            let t = w.dot(d);
            if w.dot(w) - t * t <= r + 1e-3
                && let Some((t, n)) = s.hit(o, d)
                && best.is_none_or(|b| t < b.0)
            {
                best = Some((t, n, *m));
            }
        }
        best
    }

    /// The middle and squared radius of a ball around each part.
    pub fn balls(&self) -> Vec<(V, f32)> {
        self.parts
            .iter()
            .map(|(s, _)| {
                let (lo, hi) = s.bounds();
                let r = (hi - lo).times(0.5);
                ((lo + hi).times(0.5), r.dot(r) + 1e-4)
            })
            .collect()
    }

    /// The boxes of its lamps with their colours.
    pub fn lamps(&self) -> Vec<(V, V, Rgb)> {
        let lit = self.parts.iter().filter(|p| p.1.glow);
        lit.map(|(s, m)| (s.bounds().0, s.bounds().1, m.rgb))
            .collect()
    }

    /// The light its lamps and fires throw on the ground about it, as the
    /// game's light-glow picture: 127 leaves the light as it is, and more
    /// brightens. The middle of the canvas is the point `mid`.
    // spec: S-0110 claim 6 (a pixel g turns a light value a into a * g / 127), claim 11 (placed by its middle)
    pub fn pool(&self, mid: V) -> Picture {
        let lamps: Vec<(V, f32)> = self
            .lamps()
            .iter()
            .map(|(a, b, c)| {
                let d = *b - *a;
                let size = (d.0 * d.1 + d.1 * d.2 + d.2 * d.0).max(0.0).sqrt();
                let bright = 0.35 * c[0] + 0.45 * c[1] + 0.20 * c[2];
                ((*a + *b).times(0.5), size.min(0.5) * (0.4 + bright))
            })
            .collect();
        let reach = self
            .bounds()
            .map_or(1.0, |(a, b)| (b.0 - a.0).max(b.1 - a.1));
        let w = ((60.0 * (reach + 2.6)) as i32) / 2 * 2;
        let mut p = Picture::new(w, w / 2);
        for y in 0..p.h {
            for x in 0..p.w {
                let (u, v) = (
                    (x as f32 + 0.5 - p.w as f32 / 2.0) / 30.0,
                    (y as f32 + 0.5 - p.h as f32 / 2.0) / 15.0,
                );
                let at = mid + V((u + v) / 2.0, (v - u) / 2.0, 0.0);
                let sum: f32 = lamps
                    .iter()
                    .map(|&(c, k)| {
                        let d = at - c;
                        let far = d.0 * d.0 + d.1 * d.1 + 0.6 * c.2 * c.2;
                        k * (-far / 0.55).exp()
                    })
                    .sum();
                // It is gone before the edge of the picture.
                let e = (1.0 - (u.abs().max(v.abs()) * 60.0 / p.w as f32).powi(4)).max(0.0);
                let dots = 0.5 + 0.8 * (noise(x, y, 88) - 0.5);
                let lift = 0.52 * (1.0 - (-1.9 * sum).exp()) * e;
                p.set(x, y, (127.0 * (1.0 + lift) + dots) as u8);
            }
        }
        p
    }

    /// Whether any part blocks the ray toward `d`.
    pub fn blocked(&self, balls: &[(V, f32)], o: V, d: V) -> bool {
        self.parts.iter().zip(balls).any(|((s, _), &(c, r))| {
            let w = c - o;
            let t = w.dot(d);
            w.dot(w) - t * t <= r && s.hit(o, d).is_some()
        })
    }

    /// How open the space above a surface point is, from 0 to 1: the share of
    /// a few short feelers that meet nothing.
    pub fn open(&self, balls: &[(V, f32)], p: V, n: V) -> f32 {
        const REACH: f32 = 0.34;
        let side = if n.2.abs() < 0.9 {
            V(0.0, 0.0, 1.0)
        } else {
            V(1.0, 0.0, 0.0)
        };
        let a = side.cross(n).unit();
        let b = n.cross(a);
        let from = p + n.times(0.012);
        let near: Vec<&Shape> = self
            .parts
            .iter()
            .zip(balls)
            .filter(|(_, (c, r))| (*c - from).len() < r.sqrt() + REACH)
            .map(|((s, _), _)| s)
            .collect();
        let mut free = 0.0;
        for k in 0..7 {
            let t = k as f32 * std::f32::consts::TAU / 6.0;
            let d = if k == 6 {
                n
            } else {
                (n.times(0.62) + a.times(t.cos()) + b.times(t.sin())).unit()
            };
            // The ground closes the space below.
            let floor = if d.2 < 0.0 { -from.2 / d.2 } else { REACH };
            let way = near
                .iter()
                .filter_map(|s| s.hit(from, d))
                .map(|h| h.0)
                .fold(floor.min(REACH), f32::min);
            free += (way / REACH).clamp(0.0, 1.0);
        }
        free / 7.0
    }

    /// The smallest box around the model, if it has parts.
    pub fn bounds(&self) -> Option<(V, V)> {
        let all = self.parts.iter().map(|(s, _)| s.bounds());
        all.reduce(|a, b| {
            (
                V(a.0.0.min(b.0.0), a.0.1.min(b.0.1), a.0.2.min(b.0.2)),
                V(a.1.0.max(b.1.0), a.1.1.max(b.1.1), a.1.2.max(b.1.2)),
            )
        })
    }

    /// The part that owns each point of a grid, counted from 1, or 0 for
    /// none. Point (0, 0, 0) is at `from` and the points are `cell` apart.
    pub fn owners(&self, from: V, cell: f32, n: [i32; 3]) -> Vec<u16> {
        let mut out = vec![0u16; (n[0] * n[1] * n[2]) as usize];
        for (i, (s, _)) in self.parts.iter().enumerate() {
            let (lo, hi) = s.bounds();
            let range = |lo: f32, hi: f32, from: f32, n: i32| {
                let k = |v: f32| ((v - from) / cell).floor() as i32;
                (k(lo) - 1).max(0)..(k(hi) + 2).min(n)
            };
            for z in range(lo.2, hi.2, from.2, n[2]) {
                for y in range(lo.1, hi.1, from.1, n[1]) {
                    for x in range(lo.0, hi.0, from.0, n[0]) {
                        let p = from + V(x as f32, y as f32, z as f32).times(cell);
                        if s.holds(p) {
                            out[((z * n[1] + y) * n[0] + x) as usize] = i as u16 + 1;
                        }
                    }
                }
            }
        }
        out
    }

    /// The material of part `owner` of [`Model::owners`] and its normal at `p`.
    pub fn owned(&self, owner: u16, p: V) -> (Mat, V) {
        let (s, m) = &self.parts[usize::from(owner) - 1];
        (*m, s.normal(p))
    }

    /// The material and surface normal at `p`, if a part holds it. Later
    /// parts lie on top of earlier ones; `balls` are [`Model::balls`].
    pub fn sample(&self, balls: &[(V, f32)], p: V) -> Option<(Mat, V)> {
        self.parts
            .iter()
            .zip(balls)
            .rev()
            .find(|((s, _), (c, r))| (*c - p).dot(*c - p) <= r + 1e-3 && s.holds(p))
            .map(|((s, m), _)| (*m, s.normal(p)))
    }
}

/// How bright the acid in a glass vat glows at `p`, at height `h` of it.
fn vat(p: V, n: V, h: f32) -> f32 {
    const LEVEL: f32 = 0.86;
    let facing = n.dot(V(0.707, 0.707, 0.0)).max(0.0);
    // The hard reflection of the sky on the glass, broken by nothing.
    if (0.955..0.985).contains(&n.dot(V(0.42, 0.907, 0.0))) {
        return 0.99;
    }
    if h > LEVEL {
        return 0.03 + 0.10 * facing;
    }
    // Clear and bright under the surface, thick with dregs at the bottom.
    let drift = smooth((p.0 - p.1) / 0.16 + 50.0, p.2 / 0.12 + 50.0, 91) - 0.5;
    let deep = 0.13 + 0.52 * h / LEVEL + 0.26 * drift;
    let bubble = noise(
        ((p.0 - p.1) / 0.045 + 400.0) as i32,
        (p.2 / 0.045) as i32,
        92,
    );
    let skin = if h > LEVEL - 0.07 { 0.30 } else { 0.0 };
    let bright = if bubble > 0.90 { 0.24 } else { 0.0 };
    ((deep + bright) * (0.30 + 0.80 * facing.powi(2)) + skin).clamp(0.05, 0.93)
}

/// The light that lamps throw on a surface at `p` facing `n`.
fn shine(lamps: &[(V, V, Rgb)], p: V, n: V) -> Rgb {
    const REACH: f32 = 0.42;
    let mut out = [0.0f32; 3];
    for (lo, hi, c) in lamps {
        let near = V(
            p.0.clamp(lo.0, hi.0),
            p.1.clamp(lo.1, hi.1),
            p.2.clamp(lo.2, hi.2),
        );
        let to = near - p;
        let d = to.len();
        if d >= REACH {
            continue;
        }
        let size = (*hi - *lo).len().min(0.5);
        let facing = if d > 0.01 { to.dot(n) / d } else { 0.5 };
        // Green light reads brighter than it is.
        let tame = if c[1] > c[0] && c[1] > 2.0 * c[2] {
            0.7
        } else {
            1.0
        };
        let k = tame * (1.0 - d / REACH).powi(2) * (0.35 + 0.65 * facing.max(0.0)) * size * 2.0;
        for i in 0..3 {
            out[i] = out[i].max(c[i] * k);
        }
    }
    out
}

/// A cheap repeatable noise value from 0 to 1.
pub fn noise(x: i32, y: i32, k: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ (k as u32).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Smooth noise from 0 to 1.
pub fn smooth(x: f32, y: f32, k: i32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (s(x - ix), s(y - iy));
    let n = |dx: i32, dy: i32| noise(ix as i32 + dx, iy as i32 + dy, k);
    let a = n(0, 0) + (n(1, 0) - n(0, 0)) * fx;
    let b = n(0, 1) + (n(1, 1) - n(0, 1)) * fx;
    a + (b - a) * fy
}

impl Mat {
    /// How much of a mirror it is once its surface is taken into account.
    pub fn polish(&self) -> f32 {
        match self.pattern {
            Pattern::Flesh(_) | Pattern::Mottle(_) => 0.5 * self.metal,
            Pattern::Bricks(_) | Pattern::Leaves(_) | Pattern::Windows(_) => 0.0,
            _ => self.metal,
        }
    }

    /// For a lamp with panels, which is factory glazing: how bright the pane
    /// at `p` is, from 0 for a dead one, or nothing on the bars between.
    pub fn pane(&self, p: V, n: V) -> Option<f32> {
        let s = match self.pattern {
            Pattern::Panels(s) => s,
            Pattern::Vat(z0, z1) => return Some(vat(p, n, (p.2 - z0) / (z1 - z0))),
            _ => return Some(1.0),
        };
        let up = n.2 > 0.8;
        let u = if up { p.0 } else { p.0 * -n.1 + p.1 * n.0 };
        let v = if up { p.1 } else { p.2 };
        if u.rem_euclid(s) < 0.022 || v.rem_euclid(s) < 0.022 {
            return None;
        }
        let (i, j) = ((u / s).floor() as i32, (v / s).floor() as i32);
        let q = noise(i, j, 61);
        Some(if q < 0.38 {
            0.0
        } else {
            0.10 + 0.55 * (q - 0.38)
        })
    }

    /// The pattern at a point: a brightness factor, and whether it is a
    /// lit window.
    pub fn detail(&self, p: V, n: V) -> (f32, bool) {
        let up = n.2 > 0.8;
        // Along the face: the horizontal direction lying in it.
        let u = if up { p.0 } else { p.0 * -n.1 + p.1 * n.0 };
        let v = if up { p.1 } else { p.2 };
        let line = |x: f32, s: f32, w: f32| x.rem_euclid(s) < w;
        match self.pattern {
            Pattern::Plain | Pattern::Vat(..) => (1.0, false),
            Pattern::Panels(s) => {
                let tone = 0.94 + 0.12 * noise((u / s).floor() as i32, (v / s).floor() as i32, 7);
                let seam = line(u, s, 0.02) || line(v, s, 0.02);
                (if seam { 0.72 } else { tone }, false)
            }
            Pattern::Hull(s) => {
                let (i, j) = ((u / s + 40.0).floor(), (v / s + 40.0).floor());
                let (a, b) = ((u / s + 40.0) - i, (v / s + 40.0) - j);
                let own = noise(i as i32, j as i32, 7);
                let plate = 0.95 + 0.10 * own;
                // A dark seam, and light on the plate's edge beside it.
                let w = 0.022 / s;
                let edge = if b < w || a < w {
                    0.55
                } else if b > 1.0 - w || a > 1.0 - w {
                    1.18
                } else {
                    1.0
                };
                // Bolts along the seams.
                let near = |x: f32| (x - 0.13).abs() < 0.6 * w;
                let bolt = near(b) && (a * s / 0.075).fract() < 0.36;
                let hatch = noise(i as i32, j as i32, 19) < 0.16
                    && (0.30..0.76).contains(&a)
                    && (0.34..0.72).contains(&b);
                // Grime runs down from the seams, paint wears on top.
                let grime = smooth(u / 0.05 + 40.0, v / 0.22 + 40.0, 21);
                let much = if self.house { 0.40 } else { 0.16 };
                let dirt = 1.0 - much * (grime - 0.35).max(0.0) * if up { 0.6 } else { 1.4 };
                // The owner's paint has faded and sooted in broad patches.
                let dirt = if self.house {
                    let patch = 0.6 * smooth(u / 0.34 + 40.0, v / 0.30 + 40.0, 23)
                        + 0.4 * smooth(u / 0.13 + 40.0, v / 0.13 + 40.0, 24);
                    dirt * (0.74 + 0.44 * patch)
                } else {
                    dirt
                };
                (
                    plate
                        * edge
                        * dirt
                        * if bolt { 1.22 } else { 1.0 }
                        * if hatch { 0.72 } else { 1.0 },
                    false,
                )
            }
            Pattern::Windows(s) => {
                if up {
                    return (1.0, false);
                }
                let (a, b) = (u.rem_euclid(s) / s, v.rem_euclid(s * 1.25) / (s * 1.25));
                let pane = (0.25..0.75).contains(&a) && (0.35..0.75).contains(&b);
                let (i, j) = ((u / s).floor() as i32, (v / s / 1.25).floor() as i32);
                // Whole floors are at work or gone home; blinds hang at some.
                let (own, floor) = (noise(i, j, 3), noise(1, j, 4));
                let lit = own > 0.86 - 0.40 * floor;
                let blind = 0.26 + 0.34 * noise(i, j, 5).powi(2);
                (if pane { blind } else { 1.0 }, pane && lit)
            }
            Pattern::Ribs(s) => (if line(u, s, s * 0.35) { 0.74 } else { 1.03 }, false),
            Pattern::Bricks(s) => {
                let row = (v / s).floor();
                let seam = line(v, s, s * 0.22) || line(u + row * s, s * 2.0, s * 0.25);
                // Pale mortar, and no two bricks fired alike.
                let own = noise(
                    (((u + row * s) / (s * 2.0)).floor()) as i32 + 99,
                    row as i32,
                    7,
                );
                let tone = if seam { 1.26 } else { 0.86 + 0.22 * own };
                (if up { 1.0 } else { tone }, false)
            }
            Pattern::Hazard(s) => (if line(u + v, s, s * 0.5) { 0.18 } else { 1.05 }, false),
            Pattern::Flesh(s) => {
                // Laid out as the viewer sees it, so that nothing stretches.
                let a = (p.0 - p.1) * 0.707 / s + 60.0;
                let b = (p.2 * 0.87 - (p.0 + p.1) * 0.35) / s + 60.0;
                let warp = smooth(a * 0.55, b * 0.55, 12);
                let fold = ((p.2 / s * 0.75 + 1.7 * warp) * std::f32::consts::TAU).sin();
                let vein = (smooth(a * 0.62, b * 0.62, 13) - 0.5).abs();
                let pore = smooth(a * 3.4, b * 3.4, 14);
                let tone = 1.0 + 0.13 * fold + 0.30 * (warp - 0.5);
                let tone = if vein < 0.030 {
                    tone * 1.32
                } else if fold < -0.80 {
                    tone * 0.72
                } else if pore > 0.86 {
                    tone * 0.74
                } else {
                    tone
                };
                (tone, false)
            }
            Pattern::Leaves(s) => {
                let a = (p.0 - p.1) * 0.707 / s + 60.0;
                let b = (p.2 * 0.87 - (p.0 + p.1) * 0.35) / s + 60.0;
                // Clumps catch the light above and are hollow below.
                let here = smooth(a, b, 15) + 0.35 * smooth(a * 2.6, b * 2.6, 16);
                let above =
                    smooth(a + 0.2, b + 0.8, 15) + 0.35 * smooth(a * 2.6, b * 2.6 + 0.8, 16);
                (
                    (1.0 + 1.1 * (here - above) + 0.35 * (here - 0.67)).clamp(0.50, 1.45),
                    false,
                )
            }
            Pattern::Mottle(s) => (0.72 + 0.5 * smooth(u / s, v / s, 11), false),
        }
    }
}

/// How bright a mirror looks that shows the direction with height `z`: dark
/// ground, a bright band over the horizon, a deeper sky above.
pub fn mirrored(z: f32) -> f32 {
    if z < 0.0 {
        0.10 + 0.25 * (1.0 + z).powi(6)
    } else {
        0.35 + 0.75 * (-((z - 0.16) / 0.20).powi(2)).exp() + 0.25 * z
    }
}

/// Toward the sun.
pub fn sun() -> V {
    V(-0.25, 0.72, 0.95).unit()
}

/// Toward the viewer: along it x and y rise by *t* and z by just as much as
/// keeps the screen row, 30 *t* pixels.
pub fn eye() -> V {
    V(1.0, 1.0, 30.0 / Z_PIXELS).unit()
}

/// The first palette index after the house colours.
const HOUSE_END: u8 = palette::HOUSE + 16;

/// An indexed picture with the pixel that shows the model's origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Width in pixels.
    pub w: i32,
    /// Height in pixels.
    pub h: i32,
    /// Palette indices, row by row.
    pub px: Vec<u8>,
}

impl Picture {
    /// A transparent picture.
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h) as usize],
        }
    }
    /// Sets a pixel, if it is inside.
    pub fn set(&mut self, x: i32, y: i32, c: u8) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize] = c;
        }
    }
    /// The pixel, 0 outside.
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize]
        } else {
            0
        }
    }
    /// Marked by fire and shells: sooty patches with glowing rims, and
    /// lamps mostly out. `k` from 0 to 1 is how much is burnt.
    pub fn scorched(&self, k: f32, seed: i32) -> Picture {
        let mut out = self.clone();
        for y in 0..self.h {
            for x in 0..self.w {
                let c = self.get(x, y);
                if c == 0 {
                    continue;
                }
                let (u, v) = (x as f32, y as f32);
                let burn = 0.65 * smooth(u / 13.0, v / 11.0, seed)
                    + 0.35 * smooth(u / 4.0, v / 4.0, seed + 1)
                    - (1.0 - k);
                // Soot lies thickest where it burnt longest.
                let dark = (0.7 + burn * 9.0).clamp(0.0, 3.0) as i32;
                let c = if c == palette::LAMPS + 3 {
                    // Embers glow on.
                    c
                } else if c >= palette::LAMPS {
                    if smooth(u / 9.0, v / 9.0, seed + 3) > 0.26 + 0.42 * k {
                        c
                    } else {
                        palette::dead(c)
                    }
                } else if burn > 0.30 && c >= HOUSE_END {
                    // Soot takes the wall's own light.
                    Ramp::Concrete.at((i32::from(c % 16) - dark).max(3))
                } else if c >= HOUSE_END {
                    c - (c % 16).saturating_sub(2).min(dark as u8)
                } else {
                    // The livery's ramp runs from bright to dark.
                    (c + dark as u8).min(HOUSE_END - 1)
                };
                out.set(x, y, c);
            }
        }
        out
    }
    /// The pixels of pieces that hang loose: every patch that does not touch
    /// the largest one.
    pub fn loose(&self) -> Vec<(i32, i32)> {
        let mut seen = vec![false; (self.w * self.h) as usize];
        let mut patches: Vec<Vec<(i32, i32)>> = Vec::new();
        for y in 0..self.h {
            for x in 0..self.w {
                let mut patch = Vec::new();
                let mut next = vec![(x, y)];
                while let Some((x, y)) = next.pop() {
                    if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
                        continue;
                    }
                    let at = (y * self.w + x) as usize;
                    if self.get(x, y) == 0 || std::mem::replace(&mut seen[at], true) {
                        continue;
                    }
                    patch.push((x, y));
                    for j in -1..=1 {
                        for i in -1..=1 {
                            next.push((x + i, y + j));
                        }
                    }
                }
                if !patch.is_empty() {
                    patches.push(patch);
                }
            }
        }
        patches.sort_by_key(|p| std::cmp::Reverse(p.len()));
        patches.into_iter().skip(1).flatten().collect()
    }
    /// Fills a rectangle.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, c: u8) {
        for j in y..y + h {
            for i in x..x + w {
                self.set(i, j, c);
            }
        }
    }
    /// Draws the opaque pixels of `o` at (x, y).
    pub fn paste(&mut self, o: &Picture, x: i32, y: i32) {
        for j in 0..o.h {
            for i in 0..o.w {
                let c = o.get(i, j);
                if c != 0 {
                    self.set(x + i, y + j, c);
                }
            }
        }
    }
}

/// The side of the squares in which a picture sorts a model's parts.
const BLOCK: i32 = 8;

/// Where a picture looks at sprite space: its size, the pixel showing the
/// origin, and a magnification.
#[derive(Clone, Copy, Debug)]
pub struct Lens {
    /// Width in pixels.
    pub w: i32,
    /// Height in pixels.
    pub h: i32,
    /// The origin's column.
    pub ox: f32,
    /// The origin's row.
    pub oy: f32,
    /// The magnification.
    pub zoom: f32,
    /// Samples per pixel and axis.
    pub samples: i32,
    /// Whether it shows figures of a few pixels: they get harder light and
    /// darker gaps between their parts, as a painter of small lead soldiers
    /// would give them.
    pub figure: bool,
}

/// A lamp seen in a pixel: its colour, how squarely and how brightly.
type Lit = (Rgb, f32, f32);

impl Lens {
    /// A canvas with the origin at its centre.
    pub fn centred(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            ox: w as f32 / 2.0,
            oy: h as f32 / 2.0,
            zoom: 1.0,
            samples: 2,
            figure: false,
        }
    }

    /// The ground point seen at a screen point.
    fn ground(&self, sx: f32, sy: f32) -> V {
        let (u, v) = (
            (sx - self.ox) / (30.0 * self.zoom),
            (sy - self.oy) / (15.0 * self.zoom),
        );
        V((u + v) / 2.0, (v - u) / 2.0, 0.0)
    }

    /// The pixel that shows a point.
    pub fn spot(&self, p: V) -> (f32, f32) {
        (
            self.ox + 30.0 * self.zoom * (p.0 - p.1),
            self.oy + self.zoom * (15.0 * (p.0 + p.1) - Z_PIXELS * p.2),
        )
    }

    /// The parts that may show in each block of [`BLOCK`] pixels, row by
    /// row, seen along `eye`, or cast down along `sun` for a shadow.
    fn blocks(&self, model: &Model, along: V) -> Vec<Vec<u16>> {
        let (bw, bh) = (self.w / BLOCK + 1, self.h / BLOCK + 1);
        let mut out = vec![Vec::new(); (bw * bh) as usize];
        for (i, (s, _)) in model.parts.iter().enumerate() {
            let (lo, hi) = s.bounds();
            let (mut a, mut b) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            for k in 0..8 {
                let p = V(
                    if k & 1 == 0 { lo.0 } else { hi.0 },
                    if k & 2 == 0 { lo.1 } else { hi.1 },
                    if k & 4 == 0 { lo.2 } else { hi.2 },
                );
                let q = p - along.times(p.2 / along.2);
                let x = self.ox + (q.0 - q.1) * 30.0 * self.zoom;
                let y = self.oy + (q.0 + q.1) * 15.0 * self.zoom;
                a = (a.0.min(x), a.1.min(y));
                b = (b.0.max(x), b.1.max(y));
            }
            let cell = |v: f32, n: i32| ((v / BLOCK as f32).floor() as i32).clamp(0, n - 1);
            for y in cell(a.1 - 1.0, bh)..=cell(b.1 + 1.0, bh) {
                for x in cell(a.0 - 1.0, bw)..=cell(b.0 + 1.0, bw) {
                    out[(y * bw + x) as usize].push(i as u16);
                }
            }
        }
        out
    }

    /// The model's picture.
    pub fn body(&self, model: &Model) -> Picture {
        self.lit(model, 1.0)
    }

    /// The model's picture with its light scaled by `light`.
    pub fn lit(&self, model: &Model, light: f32) -> Picture {
        let (eye, sun) = (eye(), sun());
        let half = (eye + sun).unit();
        let mut out = Picture::new(self.w, self.h);
        let area = (self.w * self.h) as usize;
        let mut depth = vec![f32::MAX; area];
        let mut flat: Vec<Option<(Rgb, bool, Option<Lit>)>> = vec![None; area];
        let n = self.samples;
        let (blocks, balls) = (self.blocks(model, eye), model.balls());
        let lamps = model.lamps();
        let every: Vec<u16> = (0..model.parts.len() as u16).collect();
        for y in 0..self.h {
            for x in 0..self.w {
                let among = &blocks[(y / BLOCK * (self.w / BLOCK + 1) + x / BLOCK) as usize];
                if among.is_empty() {
                    continue;
                }
                let (mut sum, mut hits, mut house) = ([0.0f32; 3], 0, 0);
                let mut lamp: Option<Lit> = None;
                let mut open: Option<f32> = None;
                let mut deep = 0.0;
                for j in 0..n {
                    for i in 0..n {
                        let at = |p: i32, k: i32| p as f32 + (k as f32 + 0.5) / n as f32;
                        let from = self.ground(at(x, i), at(y, j)) + eye.times(24.0);
                        let Some((t, nn, m)) = model.struck(&balls, among, from, eye.times(-1.0))
                        else {
                            continue;
                        };
                        let p = from - eye.times(t);
                        if p.2 < -0.01 {
                            continue;
                        }
                        hits += 1;
                        deep += t;
                        if m.glow {
                            // Hot in the middle and cooler toward the rim, like
                            // light through thick glass.
                            let t = match m.pane(p, nn) {
                                Some(1.0) => {
                                    // It seethes: brighter and duller drifts.
                                    let drift = smooth(
                                        (p.0 - 0.5 * p.2) / 0.085 + 60.0,
                                        (p.1 - 0.5 * p.2) / 0.085 + 60.0,
                                        93,
                                    ) - 0.5;
                                    let seen = nn.dot(eye).max(0.0).powf(2.0);
                                    (0.25 + 0.58 * seen + 0.46 * drift).clamp(0.05, 0.95)
                                }
                                Some(k) if k > 0.0 => 0.9 * k,
                                _ => {
                                    sum = [sum[0] + 0.09, sum[1] + 0.08, sum[2] + 0.08];
                                    continue;
                                }
                            };
                            let (_, all, n) = lamp.unwrap_or((m.rgb, 0.0, 0.0));
                            lamp = Some((m.rgb, all + t, n + 1.0));
                            sum = [0, 1, 2].map(|k| sum[k] + m.rgb[k]);
                            continue;
                        }
                        let (tone, window) = m.detail(p, nn);
                        if window {
                            sum = [sum[0] + 0.98, sum[1] + 0.85, sum[2] + 0.45];
                            continue;
                        }
                        let facing = nn.dot(sun).max(0.0);
                        // Inside a break only what still stands is in the way.
                        let hollow = !model.bites.is_empty()
                            && model.sample(&balls, p + nn.times(0.02)).is_some();
                        let clear = facing > 0.0
                            && if hollow {
                                model
                                    .struck(&balls, &every, p + nn.times(0.02), sun)
                                    .is_none()
                            } else {
                                !model.blocked(&balls, p + nn.times(0.004), sun)
                            };
                        let direct = if clear { facing } else { 0.0 };
                        let sky = 0.5 + 0.5 * nn.2;
                        let ground = 1.0 - 0.22 * (-p.2 * 7.0).exp();
                        let tone = if hollow {
                            // Soot, in broad drifts.
                            let q = p.times(1.0 / 0.17) + V(50.0, 50.0, 50.0);
                            let soot = smooth(q.0 + 0.6 * q.2, q.1 - 0.6 * q.2, 61);
                            tone * (1.12 - 0.36 * soot)
                        } else {
                            tone
                        };
                        let open = if hollow {
                            0.50
                        } else {
                            *open.get_or_insert_with(|| model.open(&balls, p, nn))
                        };
                        // Weather: broad stains and streaks down the walls.
                        let along = p.0 * -nn.1 + p.1 * nn.0;
                        let stain = if nn.2 > 0.7 {
                            smooth(p.0 / 0.23 + 40.0, p.1 / 0.23 + 40.0, 51)
                        } else {
                            smooth(along / 0.07 + 40.0, p.2 / 0.5 + 40.0, 52)
                        };
                        let tone = tone * (0.93 + 0.14 * stain);
                        // Metal mirrors a dark ground, a bright horizon and a
                        // dimmer sky; the sun is a hard glint in it.
                        let metal = m.polish();
                        let away = nn.times(2.0 * nn.dot(eye)) - eye;
                        let gloss = if metal > 0.0 {
                            let mirror = mirrored(away.2) * (0.25 + 0.75 * open) * light;
                            let glint = if clear {
                                nn.dot(half).max(0.0).powi(48) * 0.95
                                    + nn.dot(half).max(0.0).powi(10) * 0.10
                            } else {
                                0.0
                            };
                            metal * (0.20 * mirror + glint)
                        } else {
                            0.0
                        };
                        let round = (0.21 + 0.21 * sky) * (0.28 + 0.72 * open);
                        let (round, direct) = if self.figure {
                            (1.22 * round, 1.26 * direct)
                        } else {
                            (round, direct)
                        };
                        let gloss = if self.figure { 1.5 * gloss } else { gloss };
                        let l = (round + (1.0 - 0.22 * metal) * direct * (0.80 + 0.20 * open))
                            * ground
                            * tone
                            * light;
                        house += i32::from(m.house);
                        // Shadows lean blue and lit faces warm.
                        let warm = [l * 1.03, l, l * 0.94 + 0.03];
                        let near = shine(&lamps, p, nn);
                        sum = [0, 1, 2].map(|k| {
                            sum[k] + m.rgb[k] * (warm[k] + near[k]) + 0.10 * near[k] + gloss
                        });
                    }
                }
                if hits * 2 < n * n {
                    continue;
                }
                let c = sum.map(|v| v / hits as f32);
                let at = (y * self.w + x) as usize;
                depth[at] = deep / hits as f32;
                flat[at] = Some((c, house * 2 > hits, lamp));
            }
        }
        // Edges as a painter would touch them up: light along the tops, a dark
        // line where one part passes in front of another.
        let see = |x: i32, y: i32| {
            if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
                depth[(y * self.w + x) as usize]
            } else {
                f32::MAX
            }
        };
        for y in 0..self.h {
            for x in 0..self.w {
                let Some((c, house, lamp)) = flat[(y * self.w + x) as usize] else {
                    continue;
                };
                let d = see(x, y);
                let gap = if self.figure {
                    0.055
                } else {
                    0.16 / self.zoom.max(0.4)
                };
                let ink = if self.figure { 1.7 } else { 1.45 };
                let up = see(x, y - 1) - d > gap;
                let left = see(x - 1, y) - d > gap;
                let under = d - see(x, y + 1) > gap || d - see(x + 1, y) > gap;
                let foot = see(x, y + 1) == f32::MAX;
                let k = if under {
                    0.70
                } else if up {
                    1.16
                } else if left {
                    1.07
                } else if foot {
                    0.80
                } else {
                    1.0
                };
                let k = 1.0 + ink * (k - 1.0);
                // The grain that voxels have too.
                let k = k * (0.955 + 0.09 * noise(x, y, 37));
                let mut c = c.map(|v| v * k);
                let top = c[0].max(c[1]).max(c[2]);
                if self.figure && top > 0.62 && lamp.is_none() {
                    // Bright metal keeps its form; only a glint is white.
                    let soft = 0.62 + 0.30 * ((top - 0.62) / 0.42).tanh();
                    c = c.map(|v| v * soft / top);
                }
                let i = if house {
                    palette::house((c[0] * 0.3 + c[1] * 0.6 + c[2] * 0.1) * 1.05)
                } else if let Some(l) = lamp {
                    palette::burning(l.0, l.1 / l.2)
                } else {
                    palette::nearest(c)
                };
                out.set(x, y, i);
            }
        }
        out
    }

    /// Breaks pieces out of the model where they show: `n` places, the
    /// highest first. Gives the pixels where it broke.
    pub fn wound(&self, model: &mut Model, n: usize, seed: i32) -> Vec<(f32, f32)> {
        let eye = eye();
        let top = model.bounds().map_or(1.0, |b| b.1.2);
        let balls = model.balls();
        let all: Vec<u16> = (0..model.parts.len() as u16).collect();
        let mut hurt: Vec<V> = Vec::new();
        // Small things take their hits closer together.
        let wide = model
            .bounds()
            .map_or(1.0, |(a, b)| (b.0 - a.0).max(b.1 - a.1));
        let post = wide < 1.25;
        let mut apart = if post {
            0.17
        } else {
            0.62 * (wide / 1.8).clamp(0.45, 1.0)
        };
        const TRIES: i32 = 900;
        for i in 0..4 * TRIES {
            if hurt.len() == n {
                break;
            }
            // Where there is no more room, the hits come closer together and
            // lower down.
            if i > 0 && i % TRIES == 0 {
                apart *= 0.62;
            }
            let q = |k: i32| noise(i, k, seed + 71);
            // The first tries look for the crown, so that no roof stays whole.
            let at = if hurt.is_empty() && i < 400 {
                let row = (i % 80) as f32 / 100.0;
                self.ground(q(1) * self.w as f32, row * self.h as f32)
            } else {
                self.ground(q(1) * self.w as f32, q(2) * self.h as f32)
            };
            let from = at + eye.times(24.0);
            let Some((t, _, _)) = model.first(&balls, &all, from, eye.times(-1.0)) else {
                continue;
            };
            let p = from - eye.times(t);
            let low = top * (0.80 - 0.55 * i as f32 / TRIES as f32).max(0.26);
            // A mast or tower only comes down once more than the first hits
            // have been struck.
            if !post && top > 0.75 && hurt.len() < 2 && p.2 > 0.72 * top {
                continue;
            }
            let low = if hurt.len() < 2 {
                low.min(0.40 * top)
            } else {
                low
            };
            if p.2 < low.max(0.13) || hurt.iter().any(|h| (*h - p).len() < apart) {
                continue;
            }
            hurt.push(p);
            // The later breaks bring down whole parts.
            let snug = (wide / 1.6).clamp(0.55, 1.0);
            let big = snug * if hurt.len() > 2 { 1.12 * snug } else { 1.0 };
            let r = big * (0.23 + 0.12 * q(3)) * if post { 1.35 } else { 0.6 + 0.4 * top.min(1.2) };
            // It gapes a little below what was hit.
            let c = p - eye.times(0.05);
            model.bites.push((c, r));
            for j in 0..3 {
                let a = (j as f32 + q(4)) * 2.1;
                let side = V(a.cos(), a.sin(), 0.35 - 0.5 * q(5 + j)).times(r * 0.85);
                model.bites.push((c + side, r * (0.45 + 0.35 * q(8 + j))));
            }
        }
        model.settle();
        hurt.into_iter().map(|p| self.spot(p)).collect()
    }

    /// The model's shadow on level ground.
    pub fn shadow(&self, model: &Model) -> Picture {
        let sun = sun();
        let mut out = Picture::new(self.w, self.h);
        // Light throws no shadow.
        let mut model = model.clone();
        model.parts.retain(|(_, m)| !m.glow);
        let model = &model;
        let (blocks, balls) = (self.blocks(model, sun), model.balls());
        let all: Vec<u16> = (0..model.parts.len() as u16).collect();
        for y in 0..self.h {
            for x in 0..self.w {
                if blocks[(y / BLOCK * (self.w / BLOCK + 1) + x / BLOCK) as usize].is_empty() {
                    continue;
                }
                let p = self.ground(x as f32 + 0.5, y as f32 + 0.5);
                let from = p + V(0.0, 0.0, 0.01);
                if model.blocked(&balls, from, sun)
                    && (model.bites.is_empty() || model.struck(&balls, &all, from, sun).is_some())
                    || model.sample(&balls, p + V(0.0, 0.0, 0.01)).is_some()
                {
                    out.set(x, y, palette::SHADOW);
                }
            }
        }
        out
    }
}
