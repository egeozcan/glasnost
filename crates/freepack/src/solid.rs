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
    /// Boarded-up windows on upright faces: weathered timber planks nailed
    /// across darkened window panes, leaving dark firing slits.
    BoardedWindows(f32),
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

    fn scale_about(&mut self, origin: V, s: V) {
        let (sx, sy, sz) = (s.0.max(1e-3), s.1.max(1e-3), s.2.max(1e-3));
        let pt = |p: V| {
            V(
                origin.0 + (p.0 - origin.0) * sx,
                origin.1 + (p.1 - origin.1) * sy,
                origin.2 + (p.2 - origin.2) * sz,
            )
        };
        match self {
            Shape::Hull(planes) => {
                for (n, k) in planes.iter_mut() {
                    let m = V(n.0 / sx, n.1 / sy, n.2 / sz);
                    let l = m.len();
                    if l > 1e-7 {
                        let k2 = (*k - n.dot(origin) + m.dot(origin)) / l;
                        *n = m.times(1.0 / l);
                        *k = k2;
                    }
                }
            }
            Shape::Cone(b, a, h, r0, r1) => {
                let p0 = pt(*b);
                let p1 = pt(*b + a.times(*h));
                let d = p1 - p0;
                let new_h = d.len();
                let rs = ((sx * sx * (1.0 - a.0 * a.0)
                    + sy * sy * (1.0 - a.1 * a.1)
                    + sz * sz * (1.0 - a.2 * a.2))
                    * 0.5)
                    .max(1e-6)
                    .sqrt();
                *b = p0;
                if new_h > 1e-6 {
                    *a = d.times(1.0 / new_h);
                    *h = new_h;
                } else {
                    *h = 1e-4;
                }
                *r0 *= rs;
                *r1 *= rs;
            }
            Shape::Ball(c, axes) => {
                *c = pt(*c);
                for ax in axes.iter_mut() {
                    *ax = V(ax.0 * sx, ax.1 * sy, ax.2 * sz);
                }
                // Preserve orthogonality if non-uniform scale skewed a rotated ellipsoid.
                let e0 = axes[0].unit();
                let l1 = axes[1].len();
                let mut u1 = axes[1] - e0.times(axes[1].dot(e0));
                if u1.len() > 1e-6 {
                    u1 = u1.unit();
                    axes[1] = u1.times(l1);
                    let l2 = axes[2].len();
                    let u2 = e0.cross(u1).unit();
                    let sign = if u2.dot(axes[2]) < 0.0 { -1.0 } else { 1.0 };
                    axes[2] = u2.times(l2 * sign);
                }
            }
        }
    }

    fn rotate_about(&mut self, origin: V, axis: V, angle: f32) {
        let k = axis.unit();
        let (s, c) = angle.sin_cos();
        let rot = |v: V| v.times(c) + k.cross(v).times(s) + k.times(k.dot(v) * (1.0 - c));
        match self {
            Shape::Hull(planes) => {
                for (n, dist) in planes.iter_mut() {
                    let p = n.times(*dist);
                    let n2 = rot(*n).unit();
                    let p2 = origin + rot(p - origin);
                    *n = n2;
                    *dist = n2.dot(p2);
                }
            }
            Shape::Cone(b, a, ..) => {
                *b = origin + rot(*b - origin);
                *a = rot(*a).unit();
            }
            Shape::Ball(center, axes) => {
                *center = origin + rot(*center - origin);
                for ax in axes.iter_mut() {
                    *ax = rot(*ax);
                }
            }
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
    firm: Option<usize>,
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
        self.firm.get_or_insert(self.parts.len());
        self.add(o)
    }

    /// Number of primitives currently in the model.
    pub fn len(&self) -> usize {
        self.parts.len()
    }

    /// Whether the model has no primitives.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Discards primitives added after `len`.
    pub fn truncate_parts(&mut self, len: usize) {
        self.parts.truncate(len);
    }

    /// Bounding box of the primitives in `range`, if non-empty.
    pub fn parts_bounds(&self, range: std::ops::Range<usize>) -> Option<(V, V)> {
        self.parts
            .get(range)?
            .iter()
            .map(|(s, _)| s.bounds())
            .reduce(Self::join_bounds)
    }

    /// Translates the primitives in `range` by `by`.
    pub fn shift_parts(&mut self, range: std::ops::Range<usize>, by: V) {
        if let Some(slice) = self.parts.get_mut(range) {
            for (s, _) in slice {
                s.shift(by);
            }
        }
    }

    /// Scales the primitives in `range` about `origin` by `(s.0, s.1, s.2)`.
    pub fn scale_parts_about(&mut self, range: std::ops::Range<usize>, origin: V, s: V) {
        if let Some(slice) = self.parts.get_mut(range) {
            for (shape, _) in slice {
                shape.scale_about(origin, s);
            }
        }
    }

    /// Rotates the primitives in `range` about `(origin, axis)` by `angle` radians.
    pub fn rotate_parts_about(
        &mut self,
        range: std::ops::Range<usize>,
        origin: V,
        axis: V,
        angle: f32,
    ) {
        if let Some(slice) = self.parts.get_mut(range) {
            for (shape, _) in slice {
                shape.rotate_about(origin, axis, angle);
            }
        }
    }

    /// Controls emissive parts during construction power-up (`0.0` = all unlit,
    /// `1.0` = full power). Acid vats fill upward as `power` increases.
    pub fn power_glows(&mut self, power: f32, unlit: Mat, seed: i32) {
        if power >= 1.0 {
            return;
        }
        let p = power.clamp(0.0, 1.0);
        for (i, (_, m)) in self.parts.iter_mut().enumerate() {
            if !m.glow {
                continue;
            }
            if let Pattern::Vat(z0, z1) = m.pattern {
                if p <= 0.02 {
                    *m = unlit;
                } else {
                    m.pattern = Pattern::Vat(z0, z0 + (z1 - z0) * p);
                }
                continue;
            }
            if p <= 0.0 {
                *m = unlit;
            } else {
                // Cascade lamps on crisply without dimming their RGB, avoiding
                // palette quantization hue shifts on emissive colours.
                let threshold = 0.05 + 0.80 * noise(i as i32, 13, seed);
                if p < threshold {
                    *m = unlit;
                }
            }
        }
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

    /// With every colour multiplied by `k`, but for its lamps, house-colour
    /// markings and the first part, the paving it stands on.
    pub fn tinted(&self, k: [f32; 3]) -> Model {
        let mut out = self.clone();
        for (_, m) in out
            .parts
            .iter_mut()
            .skip(1)
            .filter(|p| !p.1.glow && !p.1.house)
        {
            m.rgb = [0, 1, 2].map(|i| (m.rgb[i] * k[i]).min(1.0));
        }
        out
    }

    /// Replaces every windowed wall pattern with nailed timber boards and
    /// darkened firing slits.
    pub fn board_windows(&mut self) -> &mut Self {
        for (_, m) in &mut self.parts {
            if let Pattern::Windows(s) = m.pattern {
                m.pattern = Pattern::BoardedWindows(s);
            }
        }
        self
    }

    /// With about the share `k` of its lamps gone out.
    pub fn doused(&self, k: f32, seed: i32) -> Model {
        self.doused_if_changed(k, seed)
            .unwrap_or_else(|| self.clone())
    }

    /// Only copy the model if at least one lamp goes out. Otherwise a
    /// previously drawn view is still valid.
    pub(crate) fn doused_if_changed(&self, k: f32, seed: i32) -> Option<Model> {
        let mut out = None;
        for (i, (_, m)) in self.parts.iter().enumerate() {
            if m.glow && noise(i as i32, 7, seed) < k {
                let dark = out.get_or_insert_with(|| self.clone());
                dark.parts[i].1 = mat(0.055, 0.055, 0.065).metal(0.5);
            }
        }
        out
    }

    /// Lets go what the breaks left without a hold.
    fn settle(&mut self, pbounds: &[(V, V)]) {
        let Some((lo, hi)) = Self::aggregate_bounds(pbounds) else {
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
        for ((shape, _), &(a, b)) in self.parts.iter().zip(pbounds) {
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
    fn struck(&self, balls: &[(V, f32)], among: &[usize], o: V, d: V) -> Option<(f32, V, Mat)> {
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
    fn torn(&self, balls: &[(V, f32)], among: &[usize], o: V, d: V) -> Option<(f32, V, Mat)> {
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
        let all: Vec<usize> = (0..self.parts.len()).collect();
        self.first(&self.balls(), &all, o, d)
    }

    /// The nearest of the parts in `among` that a ray meets.
    fn first(&self, balls: &[(V, f32)], among: &[usize], o: V, d: V) -> Option<(f32, V, Mat)> {
        let mut best: Option<(f32, V, Mat)> = None;
        for &i in among {
            let (s, m) = &self.parts[i];
            let (c, r) = balls[i];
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

    /// The bounding box of each part.
    pub(crate) fn part_bounds(&self) -> Vec<(V, V)> {
        self.parts.iter().map(|(s, _)| s.bounds()).collect()
    }

    pub(crate) fn ball_of((lo, hi): (V, V)) -> (V, f32) {
        let r = (hi - lo).times(0.5);
        ((lo + hi).times(0.5), r.dot(r) + 1e-4)
    }

    fn balls_from_bounds(bounds: &[(V, V)]) -> Vec<(V, f32)> {
        bounds.iter().copied().map(Self::ball_of).collect()
    }

    fn join_bounds(a: (V, V), b: (V, V)) -> (V, V) {
        (
            V(a.0.0.min(b.0.0), a.0.1.min(b.0.1), a.0.2.min(b.0.2)),
            V(a.1.0.max(b.1.0), a.1.1.max(b.1.1), a.1.2.max(b.1.2)),
        )
    }

    pub(crate) fn aggregate_bounds(bounds: &[(V, V)]) -> Option<(V, V)> {
        bounds.iter().copied().reduce(Self::join_bounds)
    }

    fn lamps_from_bounds(&self, bounds: &[(V, V)]) -> Vec<(V, V, Rgb)> {
        self.parts
            .iter()
            .zip(bounds)
            .filter(|((_, m), _)| m.glow)
            .map(|((_, m), &(lo, hi))| (lo, hi, m.rgb))
            .collect()
    }

    /// The middle and squared radius of a ball around each part.
    pub fn balls(&self) -> Vec<(V, f32)> {
        self.parts
            .iter()
            .map(|(s, _)| Self::ball_of(s.bounds()))
            .collect()
    }

    /// The boxes of its lamps with their colours.
    pub fn lamps(&self) -> Vec<(V, V, Rgb)> {
        self.parts
            .iter()
            .filter(|(_, m)| m.glow)
            .map(|(s, m)| {
                let (lo, hi) = s.bounds();
                (lo, hi, m.rgb)
            })
            .collect()
    }

    /// The light its lamps and fires throw on the ground about it, as the
    /// game's light-glow picture: 127 leaves the light as it is, and more
    /// brightens. The middle of the canvas is the point `mid`.
    // spec: S-0110 claim 6 (a pixel g turns a light value a into a * g / 127), claim 11 (placed by its middle)
    pub fn pool(&self, mid: V) -> Picture {
        let pbounds = self.part_bounds();
        let lamps: Vec<(V, f32)> = self
            .lamps_from_bounds(&pbounds)
            .iter()
            .map(|(a, b, c)| {
                let d = *b - *a;
                let size = (d.0 * d.1 + d.1 * d.2 + d.2 * d.0).max(0.0).sqrt();
                let bright = 0.35 * c[0] + 0.45 * c[1] + 0.20 * c[2];
                ((*a + *b).times(0.5), size.min(0.5) * (0.4 + bright))
            })
            .collect();
        let reach =
            Self::aggregate_bounds(&pbounds).map_or(1.0, |(a, b)| (b.0 - a.0).max(b.1 - a.1));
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

    /// Whether any part in `among` blocks the ray toward `d`.
    fn blocked_among(&self, balls: &[(V, f32)], among: &[usize], o: V, d: V) -> bool {
        among.iter().any(|&i| {
            let (s, _) = &self.parts[i];
            let (c, r) = balls[i];
            let w = c - o;
            let t = w.dot(d);
            w.dot(w) - t * t <= r && s.hit(o, d).is_some()
        })
    }

    /// Precomputes per-part distance limits for repeated [`Model::open_with`]
    /// queries, avoiding per-pixel `sqrt` calls.
    pub(crate) fn open_bounds(balls: impl Iterator<Item = (V, f32)>) -> OpenBounds {
        OpenBounds {
            parts: balls
                .map(|(c, r)| {
                    let lim = r.sqrt() + OPEN_REACH;
                    let lim_hi = lim * 1.0001 + 1e-6;
                    (c, lim, lim_hi * lim_hi)
                })
                .collect(),
        }
    }

    /// How open the space above a surface point is, from 0 to 1: the share of
    /// a few short feelers that meet nothing.
    pub fn open(&self, balls: &[(V, f32)], p: V, n: V) -> f32 {
        let trig = feeler_trig();
        let (from, dirs, mut ways) = open_feelers(&trig, p, n);
        for ((s, _), &(c, r)) in self.parts.iter().zip(balls) {
            let w = c - from;
            let d2 = w.dot(w);
            if d2.sqrt() < r.sqrt() + OPEN_REACH {
                for k in 0..7 {
                    if let Some(h) = s.hit(from, dirs[k]) {
                        ways[k] = ways[k].min(h.0);
                    }
                }
            }
        }
        let mut free = 0.0;
        for way in ways {
            free += (way / OPEN_REACH).clamp(0.0, 1.0);
        }
        free / 7.0
    }

    /// Like [`Model::open`], reusing precomputed [`OpenBounds`] and feeler
    /// directions with no heap allocation.
    pub(crate) fn open_with(&self, bounds: &OpenBounds, trig: &[(f32, f32); 6], p: V, n: V) -> f32 {
        let (from, dirs, mut ways) = open_feelers(trig, p, n);
        for ((s, _), &(c, lim, lim_hi_sq)) in self.parts.iter().zip(&bounds.parts) {
            let w = c - from;
            let d2 = w.dot(w);
            if d2 < lim_hi_sq && d2.sqrt() < lim {
                for k in 0..7 {
                    if let Some(h) = s.hit(from, dirs[k]) {
                        ways[k] = ways[k].min(h.0);
                    }
                }
            }
        }
        let mut free = 0.0;
        for way in ways {
            free += (way / OPEN_REACH).clamp(0.0, 1.0);
        }
        free / 7.0
    }

    /// The smallest box around the model, if it has parts.
    pub fn bounds(&self) -> Option<(V, V)> {
        self.parts
            .iter()
            .map(|(s, _)| s.bounds())
            .reduce(Self::join_bounds)
    }

    /// Fills a flattened `n[0] × n[1] × n[2]` voxel grid with 0-based part
    /// indices via `set(cell_index, part_index)`.
    fn fill_owners(
        &self,
        bounds: impl Iterator<Item = (V, V)>,
        from: V,
        cell: f32,
        n: [i32; 3],
        mut set: impl FnMut(usize, usize),
    ) {
        for (i, ((s, _), (lo, hi))) in self.parts.iter().zip(bounds).enumerate() {
            let range = |lo: f32, hi: f32, from: f32, n: i32| {
                let k = |v: f32| ((v - from) / cell).floor() as i32;
                (k(lo) - 1).max(0)..(k(hi) + 2).min(n)
            };
            for z in range(lo.2, hi.2, from.2, n[2]) {
                for y in range(lo.1, hi.1, from.1, n[1]) {
                    for x in range(lo.0, hi.0, from.0, n[0]) {
                        let p = from + V(x as f32, y as f32, z as f32).times(cell);
                        if s.holds(p) {
                            set(((z * n[1] + y) * n[0] + x) as usize, i);
                        }
                    }
                }
            }
        }
    }

    /// The part that owns each point of a grid, counted from 1, or 0 for
    /// none. Point (0, 0, 0) is at `from` and the points are `cell` apart.
    ///
    /// # Panics
    ///
    /// Panics if the model has more than `u16::MAX` (65,535) parts, because
    /// 1-based part indices cannot be represented in `u16` without wrapping.
    pub fn owners(&self, from: V, cell: f32, n: [i32; 3]) -> Vec<u16> {
        assert!(
            self.parts.len() <= usize::from(u16::MAX),
            "Model::owners supports at most {} parts, got {}",
            u16::MAX,
            self.parts.len(),
        );
        let mut out = vec![0u16; (n[0] * n[1] * n[2]) as usize];
        let bounds = self.parts.iter().map(|(s, _)| s.bounds());
        self.fill_owners(bounds, from, cell, n, |idx, i| out[idx] = (i + 1) as u16);
        out
    }

    /// Adaptive-width version of [`Model::owners`] that keeps compact `u16`
    /// storage for models up to `u16::MAX` parts and widens to `usize` above
    /// that so part indices never overflow or wrap to `0`.
    pub(crate) fn owners_grid(&self, bounds: &[(V, V)], from: V, cell: f32, n: [i32; 3]) -> Owners {
        debug_assert_eq!(bounds.len(), self.parts.len());
        let bounds = bounds.iter().copied();
        let len = (n[0] * n[1] * n[2]) as usize;
        if self.parts.len() <= usize::from(u16::MAX) {
            let mut out = vec![0u16; len];
            self.fill_owners(bounds, from, cell, n, |idx, i| out[idx] = (i + 1) as u16);
            Owners::Narrow(out)
        } else {
            let mut out = vec![0usize; len];
            self.fill_owners(bounds, from, cell, n, |idx, i| out[idx] = i + 1);
            Owners::Wide(out)
        }
    }

    /// The material of part `owner` of [`Model::owners`] and its normal at `p`.
    pub fn owned(&self, owner: u16, p: V) -> (Mat, V) {
        self.owned_part(usize::from(owner), p)
    }

    /// The material of 1-based part `owner` of [`Model::owners_grid`] and its
    /// normal at `p`.
    pub(crate) fn owned_part(&self, owner: usize, p: V) -> (Mat, V) {
        let (s, m) = &self.parts[owner - 1];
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

    /// Like [`Model::sample`], restricting the scan to the ascending part
    /// indices in `among`.
    fn sample_among(&self, balls: &[(V, f32)], among: &[usize], p: V) -> Option<(Mat, V)> {
        among.iter().rev().find_map(|&i| {
            let (s, m) = &self.parts[i];
            let (c, r) = balls[i];
            ((c - p).dot(c - p) <= r + 1e-3 && s.holds(p)).then(|| (*m, s.normal(p)))
        })
    }
}

/// Adaptive voxel-grid part ownership storing 1-based part indices, or `0` for
/// empty cells.
///
/// Uses compact `u16` storage when a model has at most `u16::MAX` parts and
/// widens to `usize` for larger models so part indices never overflow or wrap.
pub(crate) enum Owners {
    Narrow(Vec<u16>),
    Wide(Vec<usize>),
}

impl Owners {
    /// Number of cells in the flattened grid.
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Narrow(v) => v.len(),
            Self::Wide(v) => v.len(),
        }
    }

    /// Whether flattened cell `idx` is owned by any part (`owner > 0`).
    pub(crate) fn is_full(&self, idx: usize) -> bool {
        match self {
            Self::Narrow(v) => v[idx] > 0,
            Self::Wide(v) => v[idx] > 0,
        }
    }

    /// 1-based part index owning flattened cell `idx`, or `0` for none.
    pub(crate) fn get(&self, idx: usize) -> usize {
        match self {
            Self::Narrow(v) => usize::from(v[idx]),
            Self::Wide(v) => v[idx],
        }
    }
}

/// Reach of the ambient-occlusion feelers in [`Model::open`].
const OPEN_REACH: f32 = 0.34;

/// Precomputed per-part radius data for [`Model::open_with`].
pub(crate) struct OpenBounds {
    parts: Vec<(V, f32, f32)>,
}

/// Precomputes `(cos, sin)` for the six slanted feelers of [`Model::open`].
pub(crate) fn feeler_trig() -> [(f32, f32); 6] {
    std::array::from_fn(|k| {
        let t = k as f32 * std::f32::consts::TAU / 6.0;
        (t.cos(), t.sin())
    })
}

fn open_feelers(trig: &[(f32, f32); 6], p: V, n: V) -> (V, [V; 7], [f32; 7]) {
    let side = if n.2.abs() < 0.9 {
        V(0.0, 0.0, 1.0)
    } else {
        V(1.0, 0.0, 0.0)
    };
    let a = side.cross(n).unit();
    let b = n.cross(a);
    let from = p + n.times(0.012);
    let mut dirs = [V(0.0, 0.0, 0.0); 7];
    let mut ways = [OPEN_REACH; 7];
    for k in 0..7 {
        let d = if k == 6 {
            n
        } else {
            let (ct, st) = trig[k];
            (n.times(0.62) + a.times(ct) + b.times(st)).unit()
        };
        dirs[k] = d;
        // The ground closes the space below.
        if d.2 < 0.0 {
            ways[k] = (-from.2 / d.2).min(OPEN_REACH);
        }
    }
    (from, dirs, ways)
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
            Pattern::Bricks(_)
            | Pattern::Leaves(_)
            | Pattern::Windows(_)
            | Pattern::BoardedWindows(_) => 0.0,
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
            Pattern::BoardedWindows(s) => {
                let (tone, _) = Self::boarded_window(s, up, u, v, self.rgb);
                (tone, false)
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

    /// Surface albedo at `(p, n)`. Matches `self.rgb` except on boarded
    /// windows, where nailed timber planks and dark firing slits replace the
    /// underlying wall colour.
    pub fn surface_rgb(&self, p: V, n: V) -> Rgb {
        let Pattern::BoardedWindows(s) = self.pattern else {
            return self.rgb;
        };
        let up = n.2 > 0.8;
        let u = if up { p.0 } else { p.0 * -n.1 + p.1 * n.0 };
        let v = if up { p.1 } else { p.2 };
        Self::boarded_window(s, up, u, v, self.rgb).1
    }

    /// Evaluates a boarded window cell, returning `(tone, rgb)`.
    fn boarded_window(s: f32, up: bool, u: f32, v: f32, wall: Rgb) -> (f32, Rgb) {
        if up {
            return (1.0, wall);
        }
        let h = s * 1.25;
        let (a, b) = (u.rem_euclid(s) / s, v.rem_euclid(h) / h);
        let (i, j) = ((u / s).floor() as i32, (v / h).floor() as i32);
        let pane = (0.22..0.78).contains(&a) && (0.30..0.78).contains(&b);
        let tilt = (noise(i, j, 31) - 0.5) * 0.16;
        let bt = b + (a - 0.5) * tilt;
        let span = (0.10..0.90).contains(&a);
        let low = span && (0.26..0.44).contains(&bt);
        let high = span && (0.60..0.79).contains(&bt);
        let has_diag = noise(i, j, 37) > 0.45;
        let sign = if noise(i, j, 38) > 0.5 { 1.0 } else { -1.0 };
        let diag = has_diag
            && (0.14..0.86).contains(&a)
            && (0.25..0.82).contains(&b)
            && ((b - 0.52) - sign * 0.44 * (a - 0.5)).abs() < 0.08;
        if low || high || diag {
            let plank_id = if diag && !low && !high {
                2
            } else if high {
                1
            } else {
                0
            };
            let shade = 0.86 + 0.26 * noise(i + plank_id * 17, j, 41);
            let grain = 0.92 + 0.16 * noise((a * 8.0) as i32 + i, (b * 18.0) as i32 + j, 43);
            let edge = if low && (bt - 0.26) < 0.03 || high && (bt - 0.60) < 0.03 {
                0.55
            } else {
                1.0
            };
            // Warm weathered pine planks that pop cleanly against brick, stucco and glass.
            let wood = [0.72 * shade, 0.49 * shade, 0.24 * shade];
            (grain * edge, wood)
        } else if pane {
            // Deep blacked-out firing slit between the nailed boards.
            (0.08, [0.07, 0.06, 0.06])
        } else {
            (1.0, wall)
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

/// Maximum number of grid cells built by [`Lens::wound`] before falling back to
/// an unaccelerated all-parts scan (covers canvases up to 2040×2040 pixels).
const MAX_WOUND_GRID_CELLS: usize = 65_536;

/// Maximum cumulative candidate-part indices stored across all cells of a
/// CSR screen-space block grid before falling back to a bounded-memory path
/// (524,288 `usize` entries: 4 MiB on 64-bit, 2 MiB on 32-bit).
const MAX_CANDIDATE_GRID_ENTRIES: usize = 512 * 1024;

/// Block-grid dimensions `(bw, bh, cells)` for a `w × h` canvas, or `None` when
/// either dimension is negative or `bw * bh` overflows `usize`.
fn grid_dims(w: i32, h: i32) -> Option<(usize, usize, usize)> {
    let w = usize::try_from(w).ok()?;
    let h = usize::try_from(h).ok()?;
    let block = BLOCK as usize;
    let bw = (w / block).checked_add(1)?;
    let bh = (h / block).checked_add(1)?;
    let cells = bw.checked_mul(bh)?;
    Some((bw, bh, cells))
}

/// Compact flat CSR screen-space grid of [`BLOCK`]×[`BLOCK`] cells holding
/// candidate part indices in ascending part-index order per cell.
struct BlockGrid {
    offsets: Vec<usize>,
    entries: Vec<usize>,
    bw: usize,
    bh: usize,
}

impl BlockGrid {
    /// Candidate parts stored in row-major cell `index`.
    fn cell(&self, index: usize) -> &[usize] {
        &self.entries[self.offsets[index]..self.offsets[index + 1]]
    }

    /// Candidate parts in the block covering pixel `(x, y)` (requires `x >= 0`,
    /// `y >= 0`, within the lens dimensions used to build this grid).
    fn at_pixel(&self, x: i32, y: i32) -> &[usize] {
        let block = BLOCK as usize;
        let bx = x as usize / block;
        let by = y as usize / block;
        self.cell(by * self.bw + bx)
    }

    /// Builds a CSR grid for `count` parts whose covered `(xs, ys)` block
    /// ranges are produced deterministically by `part_range(i)`.
    ///
    /// Runs a zero-allocation pre-pass first to verify that `cells + 1`, the
    /// cumulative entry count, and the `offsets` / `entries` byte sizes (both
    /// individually and combined) do not overflow `isize::MAX` or exceed
    /// `max_entries`, then populates the flat CSR buffers in two linear passes
    /// (per-cell counts and prefix sums, then ascending-index scatter so every
    /// cell slice stays strictly sorted).
    fn build(
        bw: usize,
        bh: usize,
        cells: usize,
        count: usize,
        max_entries: Option<usize>,
        mut part_range: impl FnMut(
            usize,
        ) -> (
            std::ops::RangeInclusive<usize>,
            std::ops::RangeInclusive<usize>,
        ),
    ) -> Option<Self> {
        if bw.checked_mul(bh) != Some(cells) {
            return None;
        }
        let max_bytes = isize::MAX as usize;
        let elem_size = std::mem::size_of::<usize>();
        let offsets_len = cells.checked_add(1)?;
        let offsets_bytes = offsets_len.checked_mul(elem_size)?;
        if offsets_bytes > max_bytes {
            return None;
        }
        let mut total_entries = 0usize;
        for i in 0..count {
            let (xs, ys) = part_range(i);
            if xs.is_empty() || ys.is_empty() {
                continue;
            }
            let span_x = (*xs.end() - *xs.start()).checked_add(1)?;
            let span_y = (*ys.end() - *ys.start()).checked_add(1)?;
            let area = span_x.checked_mul(span_y)?;
            total_entries = total_entries.checked_add(area)?;
            if max_entries.is_some_and(|limit| total_entries > limit) {
                return None;
            }
        }
        let entries_bytes = total_entries.checked_mul(elem_size)?;
        if entries_bytes > max_bytes || offsets_bytes.checked_add(entries_bytes)? > max_bytes {
            return None;
        }

        let mut offsets = vec![0usize; offsets_len];
        if total_entries == 0 {
            return Some(Self {
                offsets,
                entries: Vec::new(),
                bw,
                bh,
            });
        }

        for i in 0..count {
            let (xs, ys) = part_range(i);
            for y in ys {
                let row = y * bw;
                for x in xs.clone() {
                    offsets[row + x + 1] += 1;
                }
            }
        }
        for c in 0..cells {
            offsets[c + 1] += offsets[c];
        }
        debug_assert_eq!(offsets[cells], total_entries);

        let mut entries = vec![0usize; total_entries];
        for i in 0..count {
            let (xs, ys) = part_range(i);
            for y in ys {
                let row = y * bw;
                for x in xs.clone() {
                    let pos = &mut offsets[row + x];
                    entries[*pos] = i;
                    *pos += 1;
                }
            }
        }
        if cells > 0 {
            debug_assert_eq!(offsets[cells - 1], total_entries);
            offsets.copy_within(0..cells, 1);
            offsets[0] = 0;
        }
        Some(Self {
            offsets,
            entries,
            bw,
            bh,
        })
    }
}

/// Screen-space grid of [`BLOCK`]×[`BLOCK`] occupancy flags matching
/// `!BlockGrid::cell(i).is_empty()`.
struct BlockMask {
    occupied: Vec<bool>,
    bw: usize,
}

impl BlockMask {
    /// Whether no part AABB projects into the block covering pixel `(x, y)`.
    fn is_empty_at_pixel(&self, x: i32, y: i32) -> bool {
        let block = BLOCK as usize;
        let bx = x as usize / block;
        let by = y as usize / block;
        !self.occupied[by * self.bw + bx]
    }
}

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

    /// The same view at `scale`× physical resolution (`1..=4`). Keeps total
    /// rays per logical pixel roughly constant (`samples / scale`, minimum 1)
    /// so HD rendering stays fast while resolving crisp subpixel detail.
    pub fn scaled(&self, scale: i32) -> Self {
        let s = scale.clamp(1, 4);
        Self {
            w: self.w * s,
            h: self.h * s,
            ox: self.ox * s as f32,
            oy: self.oy * s as f32,
            zoom: self.zoom * s as f32,
            samples: (self.samples / s).max(1),
            figure: self.figure,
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

    /// Block index ranges `(xs, ys)` covered by the axis-aligned box `[lo, hi]`
    /// projected along `along` onto a `bw × bh` block grid.
    fn projected_cells(
        &self,
        lo: V,
        hi: V,
        along: V,
        bw: usize,
        bh: usize,
    ) -> (
        std::ops::RangeInclusive<usize>,
        std::ops::RangeInclusive<usize>,
    ) {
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
        let cell = |v: f32, n: usize| ((v / BLOCK as f32).floor() as usize).min(n - 1);
        (
            cell(a.0 - 1.0, bw)..=cell(b.0 + 1.0, bw),
            cell(a.1 - 1.0, bh)..=cell(b.1 + 1.0, bh),
        )
    }

    /// The parts that may show in each block of [`BLOCK`] pixels, row by
    /// row, seen along `eye`, or cast down along `sun` for a shadow.
    ///
    /// Enforces [`MAX_CANDIDATE_GRID_ENTRIES`] and checked allocation limits;
    /// returns `None` with zero grid allocation when the budget is exceeded.
    fn blocks_from_bounds(&self, bounds: &[(V, V)], along: V) -> Option<BlockGrid> {
        let (bw, bh, cells) = grid_dims(self.w, self.h)?;
        BlockGrid::build(
            bw,
            bh,
            cells,
            bounds.len(),
            Some(MAX_CANDIDATE_GRID_ENTRIES),
            |i| {
                let (lo, hi) = bounds[i];
                self.projected_cells(lo, hi, along, bw, bh)
            },
        )
    }

    /// Which [`BLOCK`]-pixel cells have at least one part AABB projected along
    /// `along`. Matches `!blocks_from_bounds(bounds, along)[cell].is_empty()`.
    fn occupied_from_bounds(&self, bounds: &[(V, V)], along: V) -> Option<BlockMask> {
        let (bw, bh, cells) = grid_dims(self.w, self.h)?;
        let mut occupied = vec![false; cells];
        for &(lo, hi) in bounds {
            let (xs, ys) = self.projected_cells(lo, hi, along, bw, bh);
            for y in ys {
                for x in xs.clone() {
                    occupied[y * bw + x] = true;
                }
            }
        }
        Some(BlockMask { occupied, bw })
    }

    /// Conservative candidate grid projecting bounding-sphere cubes derived
    /// from `balls` along `along`, covering every ray accepted by the legacy
    /// bounding-sphere predicates (`w.dot(w) - t * t <= r` / `<= r + 1e-3`)
    /// including floating-point cancellation.
    ///
    /// Returns `None` with zero grid allocation when grid dimensions are
    /// invalid or exceed `max_cells`, when lens or geometry values are
    /// non-finite or extreme, or when cumulative candidate entries exceed
    /// [`MAX_CANDIDATE_GRID_ENTRIES`]; callers fall back to an unaccelerated
    /// all-parts scan.
    fn sphere_blocks_from_balls(
        &self,
        balls: &[(V, f32)],
        along: V,
        has_bites: bool,
        max_cells: Option<usize>,
    ) -> Option<BlockGrid> {
        let (bw, bh, cells) = grid_dims(self.w, self.h)?;
        if max_cells.is_some_and(|limit| cells > limit) {
            return None;
        }
        if !self.ox.is_finite()
            || !self.oy.is_finite()
            || !self.zoom.is_finite()
            || self.zoom <= 0.0
            || self.zoom > 64.0
            || self.ox.abs() > 1e5
            || self.oy.abs() > 1e5
        {
            return None;
        }
        let mut max_c2 = 0.0f32;
        let mut max_r = 0.0f32;
        for &(c, r) in balls {
            let c2 = c.dot(c);
            if !c.0.is_finite()
                || !c.1.is_finite()
                || !c.2.is_finite()
                || !r.is_finite()
                || r < 0.0
                || c2 > 1e4
                || r > 1e4
            {
                return None;
            }
            max_c2 = max_c2.max(c2);
            max_r = max_r.max(r);
        }
        let extent = max_c2.sqrt() + max_r.sqrt();
        // Upper bound on |c - o| for near-parallel rays along `eye` or `sun`
        // (including up to `gone <= 60` marching in `Model::torn` when bitten).
        let w_max = 2.0 * extent / 0.7 + if has_bites { 60.0 } else { 0.0 } + 25.0;
        let r_margin = 1e-2f32.max(1e-3 + 2e-6 * w_max * w_max);

        BlockGrid::build(
            bw,
            bh,
            cells,
            balls.len(),
            Some(MAX_CANDIDATE_GRID_ENTRIES),
            |i| {
                let (c, r) = balls[i];
                let rad = (r + r_margin).sqrt();
                let half = V(rad, rad, rad);
                self.projected_cells(c - half, c + half, along, bw, bh)
            },
        )
    }

    /// Looks up the block in `grid` (projected along `along`) containing `o`,
    /// or `None` when `o`'s projection lies outside the screen block grid.
    fn block_at<'a>(&self, grid: &'a BlockGrid, along: V, o: V) -> Option<&'a [usize]> {
        let q = o - along.times(o.2 / along.2);
        let sx = self.ox + (q.0 - q.1) * 30.0 * self.zoom;
        let sy = self.oy + (q.0 + q.1) * 15.0 * self.zoom;
        if !sx.is_finite() || !sy.is_finite() {
            return None;
        }
        let fx = (sx / BLOCK as f32).floor();
        let fy = (sy / BLOCK as f32).floor();
        if fx < 0.0 || fy < 0.0 || !fx.is_finite() || !fy.is_finite() {
            return None;
        }
        if fx >= grid.bw as f32 || fy >= grid.bh as f32 {
            return None;
        }
        let bx = fx as usize;
        let by = fy as usize;
        if bx < grid.bw && by < grid.bh {
            Some(grid.cell(by * grid.bw + bx))
        } else {
            None
        }
    }

    /// The model's picture.
    pub fn body(&self, model: &Model) -> Picture {
        self.lit(model, 1.0)
    }

    /// The model's picture with its light scaled by `light`.
    pub fn lit(&self, model: &Model, light: f32) -> Picture {
        self.lit_with_eye_grid(model, light, true)
    }

    /// Renders `model` like [`Lens::lit`], using [`Lens::blocks_from_bounds`]
    /// when `use_eye_grid` is `true` and falling back to per-block candidate
    /// streaming whenever the primary-eye CSR grid is disabled or exceeds its
    /// entry or byte-size budget.
    fn lit_with_eye_grid(&self, model: &Model, light: f32, use_eye_grid: bool) -> Picture {
        let (eye, sun) = (eye(), sun());
        let half = (eye + sun).unit();
        let mut out = Picture::new(self.w, self.h);
        if self.w <= 0 || self.h <= 0 {
            return out;
        }
        let Some((bw, bh, _)) = grid_dims(self.w, self.h) else {
            return out;
        };
        let area = (self.w * self.h) as usize;
        let mut depth = vec![f32::MAX; area];
        let mut flat: Vec<Option<(Rgb, bool, Option<Lit>)>> = vec![None; area];
        let n = self.samples;
        let pbounds = model.part_bounds();
        let balls = Model::balls_from_bounds(&pbounds);
        let sun_blocks = self.sphere_blocks_from_balls(&balls, sun, !model.bites.is_empty(), None);
        let sun_candidates = |o| {
            sun_blocks
                .as_ref()
                .and_then(|grid| self.block_at(grid, sun, o))
        };
        let open_bounds = Model::open_bounds(balls.iter().copied());
        let trig = feeler_trig();
        let lamps = model.lamps_from_bounds(&pbounds);
        let mut every: Option<Vec<usize>> = None;
        let mut shade_pixel = |x: i32, y: i32, among: &[usize]| {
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
                    let hollow_ray = if model.bites.is_empty() {
                        None
                    } else {
                        let o = p + nn.times(0.02);
                        let candidates = sun_candidates(o);
                        let inside = match candidates {
                            Some(among) => model.sample_among(&balls, among, o),
                            None => model.sample(&balls, o),
                        };
                        inside.map(|_| (o, candidates))
                    };
                    let clear = facing > 0.0
                        && if let Some((o, candidates)) = hollow_ray {
                            let sun_among = match candidates {
                                Some(among) => among,
                                None => {
                                    every.get_or_insert_with(|| (0..model.parts.len()).collect())
                                }
                            };
                            model.struck(&balls, sun_among, o, sun).is_none()
                        } else {
                            let o = p + nn.times(0.004);
                            match sun_candidates(o) {
                                Some(sun_among) => !model.blocked_among(&balls, sun_among, o, sun),
                                None => !model.blocked(&balls, o, sun),
                            }
                        };
                    let hollow = hollow_ray.is_some();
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
                        *open.get_or_insert_with(|| model.open_with(&open_bounds, &trig, p, nn))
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
                    let rgb = m.surface_rgb(p, nn);
                    sum = [0, 1, 2]
                        .map(|k| sum[k] + rgb[k] * (warm[k] + near[k]) + 0.10 * near[k] + gloss);
                }
            }
            if hits * 2 < n * n {
                return;
            }
            let c = sum.map(|v| v / hits as f32);
            let at = (y * self.w + x) as usize;
            depth[at] = deep / hits as f32;
            flat[at] = Some((c, house * 2 > hits, lamp));
        };
        let eye_blocks = if use_eye_grid {
            self.blocks_from_bounds(&pbounds, eye)
        } else {
            None
        };
        if let Some(blocks) = eye_blocks {
            for y in 0..self.h {
                for x in 0..self.w {
                    let among = blocks.at_pixel(x, y);
                    if !among.is_empty() {
                        shade_pixel(x, y, among);
                    }
                }
            }
        } else {
            let part_rects: Vec<(usize, usize, usize, usize)> = pbounds
                .iter()
                .map(|&(lo, hi)| {
                    let (xs, ys) = self.projected_cells(lo, hi, eye, bw, bh);
                    (*xs.start(), *xs.end(), *ys.start(), *ys.end())
                })
                .collect();
            let mut block_scratch = Vec::new();
            let block = BLOCK as usize;
            let w_usize = self.w as usize;
            let h_usize = self.h as usize;
            for by in 0..bh {
                let y_start = by * block;
                if y_start >= h_usize {
                    break;
                }
                let y_end = (y_start + block).min(h_usize);
                for bx in 0..bw {
                    let x_start = bx * block;
                    if x_start >= w_usize {
                        break;
                    }
                    let x_end = (x_start + block).min(w_usize);
                    block_scratch.clear();
                    for (i, &(x0, x1, y0, y1)) in part_rects.iter().enumerate() {
                        if (x0..=x1).contains(&bx) && (y0..=y1).contains(&by) {
                            block_scratch.push(i);
                        }
                    }
                    if block_scratch.is_empty() {
                        continue;
                    }
                    for y in y_start..y_end {
                        for x in x_start..x_end {
                            shade_pixel(x as i32, y as i32, &block_scratch);
                        }
                    }
                }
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
        let pbounds = model.part_bounds();
        let model_bounds = Model::aggregate_bounds(&pbounds);
        let top = model_bounds.map_or(1.0, |b| b.1.2);
        let balls = Model::balls_from_bounds(&pbounds);
        let blocks = if n > 0 && !model.parts.is_empty() {
            self.sphere_blocks_from_balls(&balls, eye, false, Some(MAX_WOUND_GRID_CELLS))
        } else {
            None
        };
        let mut all: Option<Vec<usize>> = None;
        let mut hurt: Vec<V> = Vec::new();
        // Small things take their hits closer together.
        let wide = model_bounds.map_or(1.0, |(a, b)| (b.0 - a.0).max(b.1 - a.1));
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
            let among = match blocks
                .as_ref()
                .and_then(|grid| self.block_at(grid, eye, from))
            {
                Some(among) => among,
                None => all.get_or_insert_with(|| (0..model.parts.len()).collect()),
            };
            let Some((t, _, _)) = model.first(&balls, among, from, eye.times(-1.0)) else {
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
        model.settle(&pbounds);
        hurt.into_iter().map(|p| self.spot(p)).collect()
    }

    /// The model's shadow on level ground.
    pub fn shadow(&self, model: &Model) -> Picture {
        let sun = sun();
        let mut out = Picture::new(self.w, self.h);
        if self.w <= 0 || self.h <= 0 {
            return out;
        }
        // Light throws no shadow.
        let mut model = model.clone();
        model.parts.retain(|(_, m)| !m.glow);
        let model = &model;
        let pbounds = model.part_bounds();
        let Some(gate_blocks) = self.occupied_from_bounds(&pbounds, sun) else {
            return out;
        };
        let balls = Model::balls_from_bounds(&pbounds);
        let sun_candidates =
            self.sphere_blocks_from_balls(&balls, sun, !model.bites.is_empty(), None);
        let mut all: Option<Vec<usize>> = None;
        for y in 0..self.h {
            for x in 0..self.w {
                if gate_blocks.is_empty_at_pixel(x, y) {
                    continue;
                }
                let p = self.ground(x as f32 + 0.5, y as f32 + 0.5);
                let from = p + V(0.0, 0.0, 0.01);
                let shadowed = match sun_candidates
                    .as_ref()
                    .and_then(|grid| self.block_at(grid, sun, from))
                {
                    Some(sun_among) => {
                        (model.blocked_among(&balls, sun_among, from, sun)
                            && (model.bites.is_empty()
                                || model.struck(&balls, sun_among, from, sun).is_some()))
                            || model.sample_among(&balls, sun_among, from).is_some()
                    }
                    None => {
                        (model.blocked(&balls, from, sun)
                            && (model.bites.is_empty() || {
                                let all =
                                    all.get_or_insert_with(|| (0..model.parts.len()).collect());
                                model.struck(&balls, all, from, sun).is_some()
                            }))
                            || model.sample(&balls, from).is_some()
                    }
                };
                if shadowed {
                    out.set(x, y, palette::SHADOW);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent unaccelerated AO oracle matching the original per-part scan.
    fn ref_open(model: &Model, balls: &[(V, f32)], p: V, n: V) -> f32 {
        const REACH: f32 = 0.34;
        let side = if n.2.abs() < 0.9 {
            V(0.0, 0.0, 1.0)
        } else {
            V(1.0, 0.0, 0.0)
        };
        let a = side.cross(n).unit();
        let b = n.cross(a);
        let from = p + n.times(0.012);
        let near: Vec<&Shape> = model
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

    /// Faithful base `Lens::blocks` oracle projecting each part's geometric AABB.
    fn ref_blocks(lens: &Lens, model: &Model, along: V) -> (Vec<Vec<usize>>, usize) {
        let (bw, bh, cells) = grid_dims(lens.w, lens.h).expect("valid test lens dims");
        let mut out = vec![Vec::new(); cells];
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
                let x = lens.ox + (q.0 - q.1) * 30.0 * lens.zoom;
                let y = lens.oy + (q.0 + q.1) * 15.0 * lens.zoom;
                a = (a.0.min(x), a.1.min(y));
                b = (b.0.max(x), b.1.max(y));
            }
            let cell = |v: f32, n: usize| ((v / BLOCK as f32).floor() as usize).min(n - 1);
            for y in cell(a.1 - 1.0, bh)..=cell(b.1 + 1.0, bh) {
                for x in cell(a.0 - 1.0, bw)..=cell(b.0 + 1.0, bw) {
                    out[y * bw + x].push(i);
                }
            }
        }
        (out, bw)
    }

    /// Faithful base `Lens::shadow` oracle (base AABB empty-block gate,
    /// unaccelerated shadow-ray and `sample` scans).
    fn ref_shadow(lens: &Lens, model: &Model) -> Picture {
        let sun = sun();
        let mut out = Picture::new(lens.w, lens.h);
        if lens.w <= 0 || lens.h <= 0 {
            return out;
        }
        let mut model = model.clone();
        model.parts.retain(|(_, m)| !m.glow);
        let (base_blocks, bw) = ref_blocks(lens, &model, sun);
        let balls = model.balls();
        let all: Vec<usize> = (0..model.parts.len()).collect();
        let block = BLOCK as usize;
        for y in 0..lens.h {
            for x in 0..lens.w {
                if base_blocks[y as usize / block * bw + x as usize / block].is_empty() {
                    continue;
                }
                let p = lens.ground(x as f32 + 0.5, y as f32 + 0.5);
                let from = p + V(0.0, 0.0, 0.01);
                if model.blocked(&balls, from, sun)
                    && (model.bites.is_empty() || model.struck(&balls, &all, from, sun).is_some())
                    || model.sample(&balls, from).is_some()
                {
                    out.set(x, y, palette::SHADOW);
                }
            }
        }
        out
    }

    /// Faithful base `Lens::lit` oracle (base AABB primary-eye blocks,
    /// unaccelerated shadow rays and `ref_open`).
    fn ref_lit(lens: &Lens, model: &Model, light: f32) -> Picture {
        let (eye, sun) = (eye(), sun());
        let half = (eye + sun).unit();
        let mut out = Picture::new(lens.w, lens.h);
        if lens.w <= 0 || lens.h <= 0 {
            return out;
        }
        let area = (lens.w * lens.h) as usize;
        let mut depth = vec![f32::MAX; area];
        let mut flat: Vec<Option<(Rgb, bool, Option<Lit>)>> = vec![None; area];
        let n = lens.samples;
        let (base_eye_blocks, bw) = ref_blocks(lens, model, eye);
        let balls = model.balls();
        let lamps = model.lamps();
        let every: Vec<usize> = (0..model.parts.len()).collect();
        let block = BLOCK as usize;
        for y in 0..lens.h {
            for x in 0..lens.w {
                let among = &base_eye_blocks[y as usize / block * bw + x as usize / block];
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
                        let from = lens.ground(at(x, i), at(y, j)) + eye.times(24.0);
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
                            let t = match m.pane(p, nn) {
                                Some(1.0) => {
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
                            let (_, all, count) = lamp.unwrap_or((m.rgb, 0.0, 0.0));
                            lamp = Some((m.rgb, all + t, count + 1.0));
                            sum = [0, 1, 2].map(|k| sum[k] + m.rgb[k]);
                            continue;
                        }
                        let (tone, window) = m.detail(p, nn);
                        if window {
                            sum = [sum[0] + 0.98, sum[1] + 0.85, sum[2] + 0.45];
                            continue;
                        }
                        let facing = nn.dot(sun).max(0.0);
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
                            let q = p.times(1.0 / 0.17) + V(50.0, 50.0, 50.0);
                            let soot = smooth(q.0 + 0.6 * q.2, q.1 - 0.6 * q.2, 61);
                            tone * (1.12 - 0.36 * soot)
                        } else {
                            tone
                        };
                        let open = if hollow {
                            0.50
                        } else {
                            *open.get_or_insert_with(|| ref_open(model, &balls, p, nn))
                        };
                        let along = p.0 * -nn.1 + p.1 * nn.0;
                        let stain = if nn.2 > 0.7 {
                            smooth(p.0 / 0.23 + 40.0, p.1 / 0.23 + 40.0, 51)
                        } else {
                            smooth(along / 0.07 + 40.0, p.2 / 0.5 + 40.0, 52)
                        };
                        let tone = tone * (0.93 + 0.14 * stain);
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
                        let (round, direct) = if lens.figure {
                            (1.22 * round, 1.26 * direct)
                        } else {
                            (round, direct)
                        };
                        let gloss = if lens.figure { 1.5 * gloss } else { gloss };
                        let l = (round + (1.0 - 0.22 * metal) * direct * (0.80 + 0.20 * open))
                            * ground
                            * tone
                            * light;
                        house += i32::from(m.house);
                        let warm = [l * 1.03, l, l * 0.94 + 0.03];
                        let near = shine(&lamps, p, nn);
                        let rgb = m.surface_rgb(p, nn);
                        sum = [0, 1, 2].map(|k| {
                            sum[k] + rgb[k] * (warm[k] + near[k]) + 0.10 * near[k] + gloss
                        });
                    }
                }
                if hits * 2 < n * n {
                    continue;
                }
                let c = sum.map(|v| v / hits as f32);
                let at = (y * lens.w + x) as usize;
                depth[at] = deep / hits as f32;
                flat[at] = Some((c, house * 2 > hits, lamp));
            }
        }
        let see = |x: i32, y: i32| {
            if (0..lens.w).contains(&x) && (0..lens.h).contains(&y) {
                depth[(y * lens.w + x) as usize]
            } else {
                f32::MAX
            }
        };
        for y in 0..lens.h {
            for x in 0..lens.w {
                let Some((c, house, lamp)) = flat[(y * lens.w + x) as usize] else {
                    continue;
                };
                let d = see(x, y);
                let gap = if lens.figure {
                    0.055
                } else {
                    0.16 / lens.zoom.max(0.4)
                };
                let ink = if lens.figure { 1.7 } else { 1.45 };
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
                let k = k * (0.955 + 0.09 * noise(x, y, 37));
                let mut c = c.map(|v| v * k);
                let top = c[0].max(c[1]).max(c[2]);
                if lens.figure && top > 0.62 && lamp.is_none() {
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

    /// Independent unaccelerated `Lens::wound` oracle (no block grid).
    fn ref_wound(lens: &Lens, model: &mut Model, n: usize, seed: i32) -> Vec<(f32, f32)> {
        let eye = eye();
        let top = model.bounds().map_or(1.0, |b| b.1.2);
        let balls = model.balls();
        let all: Vec<usize> = (0..model.parts.len()).collect();
        let mut hurt: Vec<V> = Vec::new();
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
            if i > 0 && i % TRIES == 0 {
                apart *= 0.62;
            }
            let q = |k: i32| noise(i, k, seed + 71);
            let at = if hurt.is_empty() && i < 400 {
                let row = (i % 80) as f32 / 100.0;
                lens.ground(q(1) * lens.w as f32, row * lens.h as f32)
            } else {
                lens.ground(q(1) * lens.w as f32, q(2) * lens.h as f32)
            };
            let from = at + eye.times(24.0);
            let Some((t, _, _)) = model.first(&balls, &all, from, eye.times(-1.0)) else {
                continue;
            };
            let p = from - eye.times(t);
            let low = top * (0.80 - 0.55 * i as f32 / TRIES as f32).max(0.26);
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
            let snug = (wide / 1.6).clamp(0.55, 1.0);
            let big = snug * if hurt.len() > 2 { 1.12 * snug } else { 1.0 };
            let r = big * (0.23 + 0.12 * q(3)) * if post { 1.35 } else { 0.6 + 0.4 * top.min(1.2) };
            let c = p - eye.times(0.05);
            model.bites.push((c, r));
            for j in 0..3 {
                let a = (j as f32 + q(4)) * 2.1;
                let side = V(a.cos(), a.sin(), 0.35 - 0.5 * q(5 + j)).times(r * 0.85);
                model.bites.push((c + side, r * (0.45 + 0.35 * q(8 + j))));
            }
        }
        let pbounds = model.part_bounds();
        model.settle(&pbounds);
        hurt.into_iter().map(|p| lens.spot(p)).collect()
    }

    fn assert_wound_eq(
        got_spots: &[(f32, f32)],
        ref_spots: &[(f32, f32)],
        got_model: &Model,
        ref_model: &Model,
    ) {
        assert_eq!(got_spots.len(), ref_spots.len());
        for (idx, (&(gx, gy), &(rx, ry))) in got_spots.iter().zip(ref_spots).enumerate() {
            assert_eq!(
                (gx.to_bits(), gy.to_bits()),
                (rx.to_bits(), ry.to_bits()),
                "wound spot {idx} mismatch: got=({gx}, {gy}) ref=({rx}, {ry})"
            );
        }
        assert_eq!(got_model.breaks().len(), ref_model.breaks().len());
        for (idx, (&(gp, gr), &(rp, rr))) in got_model
            .breaks()
            .iter()
            .zip(ref_model.breaks())
            .enumerate()
        {
            assert_eq!(
                (gp.0.to_bits(), gp.1.to_bits(), gp.2.to_bits(), gr.to_bits()),
                (rp.0.to_bits(), rp.1.to_bits(), rp.2.to_bits(), rr.to_bits()),
                "wound bite {idx} mismatch"
            );
        }
    }

    #[test]
    fn thin_ellipsoid_ao_and_1px_render_match_oracle() {
        let mut model = Model::new();
        model.ball(
            V(0.11, 0.0, 0.2),
            V(0.01, 0.01, 1e-7),
            mat(0.75, 0.75, 0.75),
        );
        let balls = model.balls();
        let open_bounds = Model::open_bounds(balls.iter().copied());
        let trig = feeler_trig();
        let p = V(0.0, 0.0, 0.0);
        let n = V(0.0, 0.0, 1.0);

        let expected = ref_open(&model, &balls, p, n);
        let got_open = model.open(&balls, p, n);
        let got_open_with = model.open_with(&open_bounds, &trig, p, n);

        assert!(
            (expected - 0.936_134_46).abs() < 1e-5,
            "thin ellipsoid reproducer should give ~0.93613446, got {expected}"
        );
        assert_eq!(got_open.to_bits(), expected.to_bits());
        assert_eq!(got_open_with.to_bits(), expected.to_bits());

        // Adding a horizontal gray slab beneath the thin ellipsoid must render
        // bit-identically to the unaccelerated oracle on a 1x1 pixel lens.
        model.slab(V(-0.5, -0.5, -0.1), V(1.0, 1.0, 0.1), mat(0.75, 0.75, 0.75));
        for samples in [1, 2] {
            let mut lens = Lens::centred(1, 1);
            lens.samples = samples;
            let got = lens.lit(&model, 1.0);
            let expected_pic = ref_lit(&lens, &model, 1.0);
            assert_ne!(got.get(0, 0), 0);
            assert_eq!(
                got, expected_pic,
                "1x1 render mismatch for samples={samples}"
            );
        }
        let lens17 = Lens::centred(17, 17);
        assert_eq!(lens17.lit(&model, 1.0), ref_lit(&lens17, &model, 1.0));
    }

    #[test]
    fn open_with_is_bit_identical_to_open_and_oracle() {
        let mut model = Model::new();
        model
            .slab(V(-0.4, -0.4, 0.0), V(0.8, 0.8, 0.25), mat(0.5, 0.5, 0.5))
            .wedge(
                V(-0.2, -0.2, 0.25),
                V(0.4, 0.4, 0.35),
                0.1,
                0.08,
                mat(0.6, 0.4, 0.3),
            )
            .cone(
                V(0.28, 0.15, 0.0),
                V(0.28, 0.15, 0.55),
                0.12,
                0.04,
                mat(0.3, 0.6, 0.7),
            )
            .ball(
                V(-0.25, 0.25, 0.35),
                V(0.12, 0.08, 0.15),
                mat(0.7, 0.7, 0.2),
            )
            .ball(
                V(0.11, 0.0, 0.2),
                V(0.01, 0.01, 1e-7),
                mat(0.75, 0.75, 0.75),
            )
            .boulder(
                V(0.55, -0.35, 0.18),
                V(0.18, 0.14, 0.16),
                7,
                soft(0.4, 0.4, 0.35),
            );

        let balls = model.balls();
        let open_bounds = Model::open_bounds(balls.iter().copied());
        let trig = feeler_trig();
        let normals = [
            V(0.0, 0.0, 1.0),
            V(0.0, 0.0, -1.0),
            V(1.0, 0.0, 0.0),
            V(0.0, -1.0, 0.0),
            V(0.3, -0.4, 0.866_025_4).unit(),
            V(0.435_889_9, 0.0, 0.9).unit(),
            V(-0.5, 0.6, -0.2).unit(),
        ];
        for ix in -2..=2 {
            for iy in -2..=2 {
                for iz in 0..=2 {
                    let p = V(ix as f32 * 0.22, iy as f32 * 0.22, iz as f32 * 0.22);
                    for &n in &normals {
                        let expected = ref_open(&model, &balls, p, n);
                        let got_open = model.open(&balls, p, n);
                        let got_with = model.open_with(&open_bounds, &trig, p, n);
                        assert_eq!(got_open.to_bits(), expected.to_bits());
                        assert_eq!(got_with.to_bits(), expected.to_bits());
                    }
                }
            }
        }
    }

    #[test]
    fn shallow_wedge_shadow_matches_oracle() {
        let mut model = Model::new();
        model
            .slab(
                V(-0.02, -0.02, 0.0),
                V(0.04, 0.04, 0.001),
                mat(0.5, 0.5, 0.5),
            )
            .wedge(
                V(-0.3, -0.06, 0.01),
                V(0.15, 1.0, 0.000_04),
                0.07,
                0.0,
                mat(0.5, 0.5, 0.5),
            );
        let lens = Lens::centred(17, 17);
        let from = lens.ground(8.5, 8.5) + V(0.0, 0.0, 0.01);
        let balls = model.balls();
        assert!(
            !model.blocked(&balls, from, sun()),
            "this case must not be ray-blocked; shadow comes from holds()"
        );
        assert!(
            model.sample(&balls, from).is_some(),
            "this case must be accepted by sample()/holds()"
        );
        let got = lens.shadow(&model);
        let expected = ref_shadow(&lens, &model);
        assert_eq!(got.get(8, 8), palette::SHADOW);
        assert_eq!(got, expected);
    }

    #[test]
    fn part_indices_above_u16_max_do_not_wrap() {
        let mut model = Model::new();
        let off_mat = mat(0.3, 0.3, 0.3);
        let off_pos = V(10.0, 10.0, 0.5);
        let off_rad = V(0.05, 0.05, 0.05);
        for _ in 0..65_536 {
            model.ball(off_pos, off_rad, off_mat);
        }
        // Place part 65_536 as a centered ball above the origin (not containing
        // `from`) so only ray blocking (not `sample`) casts the shadow at (0, 0).
        let hi_mat = mat(0.9, 0.2, 0.2);
        model.ball(V(0.0, 0.0, 0.5), V(0.35, 0.35, 0.35), hi_mat);
        assert_eq!(model.parts.len(), 65_537);

        let lens = Lens::centred(1, 1);
        let balls_pre = model.balls();
        let from_ground = lens.ground(0.5, 0.5) + V(0.0, 0.0, 0.01);
        assert!(
            model.sample(&balls_pre, from_ground).is_none(),
            "this case must rely on ray blocking, not sample()"
        );
        let got = lens.shadow(&model);
        assert_eq!(got.get(0, 0), palette::SHADOW);
        assert_eq!(got, ref_shadow(&lens, &model));

        // Verify `Model::meet` also reaches part index 65_536 without wrapping.
        let hit = model
            .meet(V(0.0, 0.0, 0.01), sun())
            .expect("sun ray must hit part 65_536");
        assert_eq!(hit.2, hi_mat);

        // Verify `Model::bare` (`firm`) does not wrap at >65_536 parts.
        let mut frame = Model::new();
        let frame_mat = mat(0.2, 0.8, 0.4);
        frame.slab(V(-0.2, -0.2, 0.0), V(0.4, 0.4, 0.4), frame_mat);
        model.bare(&frame);
        assert_eq!(model.firm, Some(65_537));
        // Bite covers the bare frame; `struck` must keep it intact because 65_537 >= firm.
        model.bites.push((V(0.0, 0.0, 0.1), 1.0));
        let balls = model.balls();
        let all: Vec<usize> = (0..model.parts.len()).collect();
        let eye = eye();
        let from = V(0.0, 0.0, 0.2) + eye.times(24.0);
        let (_, _, m) = model
            .struck(&balls, &all, from, eye.times(-1.0))
            .expect("bare frame at index 65_537 must survive bite");
        assert_eq!(m, frame_mat);
    }

    #[test]
    fn grid_boundaries_match_oracles() {
        let mut model = Model::new();
        model
            .slab(V(-0.35, -0.35, 0.0), V(0.7, 0.7, 0.35), mat(0.6, 0.55, 0.5))
            .slab(
                V(0.15, -0.15, 0.35),
                V(0.25, 0.25, 0.45),
                mat(0.45, 0.5, 0.6).metal(0.8),
            )
            .ball(
                V(-0.18, 0.22, 0.48),
                V(0.14, 0.14, 0.14),
                glow(0.9, 0.7, 0.2),
            )
            .cone(V(-0.25, -0.2, 0.0), V(-0.25, -0.2, 0.6), 0.09, 0.03, HOUSE);

        for (w, h) in [
            (1, 1),
            (7, 7),
            (8, 8),
            (9, 9),
            (15, 17),
            (16, 16),
            (17, 17),
            (24, 16),
        ] {
            let lens = Lens::centred(w, h);
            assert_eq!(
                lens.lit(&model, 1.0),
                ref_lit(&lens, &model, 1.0),
                "lit mismatch at {w}x{h}"
            );
            assert_eq!(
                lens.shadow(&model),
                ref_shadow(&lens, &model),
                "shadow mismatch at {w}x{h}"
            );
            let mut m_accel = model.clone();
            let mut m_ref = model.clone();
            let s_accel = lens.wound(&mut m_accel, 2, 13);
            let s_ref = ref_wound(&lens, &mut m_ref, 2, 13);
            assert_wound_eq(&s_accel, &s_ref, &m_accel, &m_ref);
        }
    }

    #[test]
    fn off_grid_ray_projection_fallback_matches_oracles() {
        let sun = sun();
        let mut model = Model::new();
        // Tall pillar visible inside a tight 16x16 viewport whose upper points
        // project far outside `[0..bw, 0..bh]` along `sun`.
        model.slab(
            V(-0.12, -0.12, 0.0),
            V(0.24, 0.24, 2.2),
            mat(0.65, 0.6, 0.55),
        );
        // Distant sun blocker placed off-screen along `sun` from the pillar top.
        let high = V(0.0, 0.0, 1.6);
        let blocker_at = high + sun.times(2.5) - V(0.2, 0.2, 0.2);
        model.slab(blocker_at, V(0.4, 0.4, 0.4), mat(0.3, 0.3, 0.35));

        let mut shadow_lens = Lens::centred(16, 16);
        shadow_lens.oy = 14.0;
        let lens = Lens {
            oy: 61.0,
            samples: 1,
            ..shadow_lens
        };
        let balls = model.balls();
        let sun_blocks = lens
            .sphere_blocks_from_balls(&balls, sun, false, None)
            .expect("normal lens/model must build sphere grid");
        assert!(
            lens.block_at(&sun_blocks, sun, high).is_none(),
            "test must exercise off-grid block_at == None fallback"
        );

        assert_eq!(lens.lit(&model, 1.0), ref_lit(&lens, &model, 1.0));
        assert_eq!(shadow_lens.shadow(&model), ref_shadow(&shadow_lens, &model));

        // Bite into the pillar at the sole sample of pixel (7, 5). Its torn
        // edge faces the sun, with the off-screen blocker in the way.
        let eye = eye();
        let from = lens.ground(7.5, 5.5) + eye.times(24.0);
        let blocks = lens.blocks_from_bounds(&model.part_bounds(), eye).unwrap();
        let among = blocks.at_pixel(7, 5);
        let (first, _, _) = model.first(&balls, among, from, eye.times(-1.0)).unwrap();
        model.bites.push((from - eye.times(first), 0.04));
        let (t, n, m) = model.struck(&balls, among, from, eye.times(-1.0)).unwrap();
        let p = from - eye.times(t);
        assert!(t > first && p.2 > 0.0 && !m.glow && !m.detail(p, n).1);
        let o = p + n.times(0.02);
        assert!(!model.bites.is_empty() && model.sample(&balls, o).is_some());
        let sun_blocks = lens
            .sphere_blocks_from_balls(&balls, sun, true, None)
            .unwrap();
        assert!(lens.block_at(&sun_blocks, sun, o).is_none());
        assert!(n.dot(sun) > 0.0 && model.struck(&balls, &[1], o, sun).is_some());
        assert_eq!(lens.lit(&model, 1.0), ref_lit(&lens, &model, 1.0));
        assert_eq!(shadow_lens.shadow(&model), ref_shadow(&shadow_lens, &model));

        // Exercise off-grid `block_at == None` in `Lens::shadow` (high zoom lifts
        // `from = p + (0, 0, 0.01)` above `y = 0` so `by < 0`).
        let mut zoomed = Lens::centred(16, 16);
        zoomed.zoom = 8.0;
        let mut flat = Model::new();
        flat.slab(V(-0.4, -0.4, 0.0), V(0.8, 0.8, 0.2), mat(0.5, 0.5, 0.5));
        let zp = zoomed.ground(8.5, 0.5) + V(0.0, 0.0, 0.01);
        let zb = zoomed
            .sphere_blocks_from_balls(&flat.balls(), sun, false, None)
            .expect("zoom=8 lens must build sphere grid");
        assert!(
            zoomed.block_at(&zb, sun, zp).is_none(),
            "zoomed shadow test must exercise off-grid block_at == None fallback"
        );
        assert_eq!(zoomed.shadow(&flat), ref_shadow(&zoomed, &flat));
    }

    #[test]
    fn overlapping_parts_and_materials_match_oracles() {
        let mut model = Model::new();
        model
            .slab(
                V(-0.6, -0.6, 0.0),
                V(1.2, 1.2, 0.12),
                soft(0.45, 0.44, 0.42).with(Pattern::Panels(0.25)),
            )
            .taper(
                V(-0.4, -0.4, 0.10),
                V(0.8, 0.8, 0.5),
                [0.05, 0.12, 0.08, 0.04],
                mat(0.58, 0.52, 0.48).with(Pattern::Bricks(0.14)),
            )
            .slab(
                V(-0.25, -0.35, 0.25),
                V(0.55, 0.45, 0.45),
                HOUSE.with(Pattern::Hull(0.2)),
            )
            .wedge(
                V(-0.3, -0.2, 0.55),
                V(0.6, 0.5, 0.28),
                0.05,
                0.22,
                mat(0.7, 0.68, 0.35).with(Pattern::Hazard(0.16)).metal(0.9),
            )
            .rod(
                V(0.22, 0.18, 0.1),
                V(0.32, -0.15, 0.95),
                0.08,
                mat(0.7, 0.72, 0.76).with(Pattern::Ribs(0.1)).metal(0.95),
            )
            .cone(
                V(-0.32, 0.28, 0.1),
                V(-0.32, 0.28, 0.8),
                0.15,
                0.07,
                glow(0.3, 0.95, 0.4).with(Pattern::Vat(0.1, 0.8)),
            )
            .ball(
                V(0.05, 0.32, 0.45),
                V(0.18, 0.14, 0.20),
                mat(0.55, 0.42, 0.38).with(Pattern::Flesh(0.15)),
            )
            .boulder(
                V(-0.42, -0.25, 0.24),
                V(0.22, 0.20, 0.22),
                11,
                soft(0.35, 0.5, 0.3).with(Pattern::Leaves(0.18)),
            )
            .drift(
                (V(-0.42, -0.25, 0.24), V(0.22, 0.20, 0.22), 11),
                0.30,
                0.04,
                soft(0.82, 0.84, 0.88).with(Pattern::Mottle(0.12)),
            )
            .block(
                (V(0.0, 0.0, 0.65), V(0.25, 0.2, 0.95)),
                (V(1.0, 0.0, 0.0), V(0.0, 1.0, 0.0)),
                (0.12, 0.08),
                (0.06, 0.05),
                mat(0.5, 0.55, 0.65).with(Pattern::Windows(0.15)),
            )
            .slab(
                V(-0.15, -0.15, 0.72),
                V(0.3, 0.3, 0.12),
                glow(0.95, 0.82, 0.35).with(Pattern::Panels(0.1)),
            );

        for figure in [false, true] {
            for samples in [1, 2] {
                let mut lens = Lens::centred(40, 36);
                lens.oy = 26.0;
                lens.figure = figure;
                lens.samples = samples;
                let light = if figure { 0.8 } else { 1.0 };
                assert_eq!(
                    lens.lit(&model, light),
                    ref_lit(&lens, &model, light),
                    "lit mismatch for figure={figure} samples={samples}"
                );
            }
        }
        let mut lens = Lens::centred(40, 36);
        lens.oy = 26.0;
        assert_eq!(lens.shadow(&model), ref_shadow(&lens, &model));
    }

    #[test]
    fn hollow_bitten_models_wound_lit_shadow_match_oracles() {
        // Wide, tall building with bare steel frame and leak glow.
        let mut building = Model::new();
        building
            .slab(V(-0.8, -0.8, 0.0), V(1.6, 1.6, 0.08), soft(0.4, 0.4, 0.4))
            .slab(
                V(-0.65, -0.65, 0.08),
                V(1.3, 1.3, 0.95),
                mat(0.62, 0.58, 0.54).with(Pattern::Panels(0.3)),
            )
            .wedge(V(-0.7, -0.7, 1.03), V(1.4, 1.4, 0.35), 0.2, 0.2, HOUSE)
            .slab(V(-0.15, -0.15, 1.1), V(0.3, 0.3, 0.35), glow(0.9, 0.3, 0.1));
        let mut frame = Model::new();
        frame
            .rod(
                V(-0.5, -0.5, 0.0),
                V(-0.5, -0.5, 0.9),
                0.06,
                mat(0.3, 0.32, 0.35),
            )
            .rod(
                V(0.5, 0.5, 0.0),
                V(0.5, 0.5, 0.9),
                0.06,
                mat(0.3, 0.32, 0.35),
            );
        building.bare(&frame);
        building.leak = Some([0.2, 0.95, 0.35]);

        let mut lens = Lens::centred(48, 44);
        lens.oy = 32.0;
        let mut b_accel = building.clone();
        let mut b_ref = building.clone();
        let spots_accel = lens.wound(&mut b_accel, 4, 17);
        let spots_ref = ref_wound(&lens, &mut b_ref, 4, 17);
        assert!(!spots_accel.is_empty());
        assert_wound_eq(&spots_accel, &spots_ref, &b_accel, &b_ref);
        assert_eq!(lens.lit(&b_accel, 1.0), ref_lit(&lens, &b_ref, 1.0));
        assert_eq!(lens.shadow(&b_accel), ref_shadow(&lens, &b_ref));

        // Narrow post (`wide < 1.25`) exercising the `post` branch in `wound`.
        let mut post = Model::new();
        post.slab(V(-0.2, -0.2, 0.0), V(0.4, 0.4, 0.8), mat(0.5, 0.55, 0.6));
        let lens_small = Lens::centred(24, 24);
        let mut p_accel = post.clone();
        let mut p_ref = post.clone();
        let sp_accel = lens_small.wound(&mut p_accel, 3, 5);
        let sp_ref = ref_wound(&lens_small, &mut p_ref, 3, 5);
        assert_wound_eq(&sp_accel, &sp_ref, &p_accel, &p_ref);
        assert_eq!(
            lens_small.lit(&p_accel, 1.0),
            ref_lit(&lens_small, &p_ref, 1.0)
        );
        assert_eq!(lens_small.shadow(&p_accel), ref_shadow(&lens_small, &p_ref));
    }

    #[test]
    fn grazing_rays_match_oracles() {
        let eye = eye();
        let sun = sun();
        let mut model = Model::new();
        // Thin vertical fin, razor-thin horizontal plate, tangent spheres, and
        // cones aligned nearly along `eye` and `sun`.
        model
            .slab(V(-0.4, -0.002, 0.0), V(0.8, 0.004, 0.6), mat(0.6, 0.6, 0.6))
            .slab(V(-0.4, -0.4, 0.35), V(0.8, 0.8, 0.003), mat(0.5, 0.55, 0.6))
            .ball(V(0.0, 0.0, 0.2), V(0.2, 0.2, 0.2), mat(0.7, 0.4, 0.4))
            .ball(V(0.4, 0.0, 0.2), V(0.2, 0.2, 0.2), mat(0.4, 0.7, 0.4))
            .cone(
                V(-0.2, 0.2, 0.05),
                V(-0.2, 0.2, 0.05) + eye.times(0.5),
                0.08,
                0.02,
                mat(0.4, 0.4, 0.75),
            )
            .cone(
                V(0.2, -0.2, 0.05),
                V(0.2, -0.2, 0.05) + sun.times(0.5),
                0.08,
                0.02,
                mat(0.75, 0.65, 0.3),
            );

        let mut lens = Lens::centred(32, 32);
        lens.oy = 22.0;
        assert_eq!(lens.lit(&model, 1.0), ref_lit(&lens, &model, 1.0));
        assert_eq!(lens.shadow(&model), ref_shadow(&lens, &model));

        let balls = model.balls();
        let open_bounds = Model::open_bounds(balls.iter().copied());
        let trig = feeler_trig();
        for p in [
            V(0.2, 0.0, 0.2),
            V(0.0, 0.002, 0.35),
            V(-0.2, 0.2, 0.05),
            V(0.2, -0.2, 0.05),
        ] {
            for n in [V(0.0, 0.0, 1.0), V(0.0, 1.0, 0.0), eye, sun] {
                assert_eq!(
                    model.open_with(&open_bounds, &trig, p, n).to_bits(),
                    ref_open(&model, &balls, p, n).to_bits()
                );
            }
        }
    }

    #[test]
    fn bounds_helpers_match_public_methods() {
        let empty = Model::new();
        let eb = empty.part_bounds();
        assert_eq!(Model::aggregate_bounds(&eb), empty.bounds());
        assert_eq!(Model::balls_from_bounds(&eb), empty.balls());
        assert_eq!(empty.lamps_from_bounds(&eb), empty.lamps());

        let mut model = Model::new();
        model
            .slab(V(-0.5, -0.2, 0.0), V(1.0, 0.6, 0.4), mat(0.5, 0.5, 0.5))
            .cone(
                V(0.1, 0.2, 0.0),
                V(0.3, 0.4, 0.9),
                0.2,
                0.05,
                glow(1.0, 0.5, 0.2),
            )
            .ball(V(-0.3, 0.5, 0.7), V(0.15, 0.25, 0.1), mat(0.3, 0.6, 0.8));

        let pb = model.part_bounds();
        assert_eq!(Model::aggregate_bounds(&pb), model.bounds());
        assert_eq!(Model::balls_from_bounds(&pb), model.balls());
        assert_eq!(model.lamps_from_bounds(&pb), model.lamps());
    }

    #[test]
    fn wound_large_canvas_does_not_overflow_or_allocate_grid() {
        // Checked grid dimensions handle negative and huge inputs gracefully.
        assert_eq!(grid_dims(-1, 16), None);
        assert_eq!(grid_dims(16, -1), None);
        assert_eq!(grid_dims(0, 0), Some((1, 1, 1)));
        #[cfg(target_pointer_width = "64")]
        assert_eq!(grid_dims(524_280, 524_280), Some((65_536, 65_536, 1 << 32)));
        #[cfg(target_pointer_width = "32")]
        assert_eq!(grid_dims(524_280, 524_280), None);

        // 524280x524280 canvas overflows i32 `bw * bh`
        // (`65536 * 65536`) and exceeds `MAX_WOUND_GRID_CELLS`.
        let lens = Lens::centred(524_280, 524_280);
        let mut model = Model::new();
        model.slab(V(-0.5, -0.5, 0.0), V(1.0, 1.0, 0.5), mat(0.75, 0.75, 0.75));
        assert!(
            lens.sphere_blocks_from_balls(&model.balls(), eye(), false, Some(MAX_WOUND_GRID_CELLS))
                .is_none(),
            "giant canvas must skip wound grid allocation"
        );
        let mut ref_model = model.clone();
        let got = lens.wound(&mut model, 1, 1);
        let expected = ref_wound(&lens, &mut ref_model, 1, 1);
        assert!(got.is_empty(), "the empty model must have no wounds");
        assert_wound_eq(&got, &expected, &model, &ref_model);

        // `wound` with `n == 0` skips grid building but still runs `settle`.
        let normal = Lens::centred(32, 32);
        let mut zero_model = Model::new();
        zero_model.slab(V(-0.4, -0.4, 0.0), V(0.8, 0.8, 0.5), mat(0.6, 0.6, 0.6));
        assert!(zero_model.fallen.is_none());
        let mut zero_ref = zero_model.clone();
        let zero_got = normal.wound(&mut zero_model, 0, 7);
        let zero_expected = ref_wound(&normal, &mut zero_ref, 0, 7);
        assert!(zero_got.is_empty());
        assert!(
            zero_model.fallen.is_some(),
            "wound(n=0) must still call model.settle()"
        );
        assert_wound_eq(&zero_got, &zero_expected, &zero_model, &zero_ref);
    }

    #[test]
    fn thin_ellipsoid_shadow_lit_wound_match_base_oracles() {
        let gray = mat(0.75, 0.75, 0.75);

        // Reproducer 1: `shadow`, pixel (7, 2) -> base 1.
        let mut shadow_lens = Lens::centred(17, 17);
        shadow_lens.samples = 1;
        let mut shadow_model = Model::new();
        shadow_model
            .slab(V(-0.5, -0.5, -0.1), V(1.0, 1.0, 0.1), gray)
            .ball(V(-0.2, -0.125, 0.2), V(0.01, 0.1, 1e-5), gray);
        assert!(
            shadow_lens
                .sphere_blocks_from_balls(&shadow_model.balls(), sun(), false, None)
                .is_some(),
            "shadow reproducer must exercise the sphere candidate grid"
        );
        let got_shadow = shadow_lens.shadow(&shadow_model);
        let ref_sh = ref_shadow(&shadow_lens, &shadow_model);
        assert_eq!(got_shadow.get(7, 2), 1);
        assert_eq!(got_shadow, ref_sh);

        // Reproducer 2: `lit`, pixel (8, 4) -> base 38.
        let mut lit_lens = Lens::centred(17, 17);
        lit_lens.samples = 1;
        let mut lit_model = Model::new();
        lit_model
            .slab(V(-0.5, -0.5, -0.1), V(1.0, 1.0, 0.1), gray)
            .ball(V(-0.25, 0.125, 0.2), V(0.01, 0.1, 1e-7), gray);
        assert!(
            lit_lens
                .sphere_blocks_from_balls(&lit_model.balls(), sun(), false, None)
                .is_some(),
            "lit reproducer must exercise the sphere candidate grid"
        );
        let got_lit = lit_lens.lit(&lit_model, 1.0);
        let ref_l = ref_lit(&lit_lens, &lit_model, 1.0);
        assert_eq!(got_lit.get(8, 4), 38);
        assert_eq!(got_lit, ref_l);

        // Reproducer 3: `wound(1, 0)`, zoom 2.0 -> base (10.752026, 0.84999657).
        let mut wound_lens = Lens::centred(17, 17);
        wound_lens.samples = 1;
        wound_lens.zoom = 2.0;
        let mut wound_model = Model::new();
        wound_model
            .slab(V(-0.5, -0.5, -0.1), V(1.0, 1.0, 0.1), gray)
            .ball(V(0.05, 0.35, 0.2), V(0.25, 0.01, 1e-5), gray);
        assert!(
            wound_lens
                .sphere_blocks_from_balls(
                    &wound_model.balls(),
                    eye(),
                    false,
                    Some(MAX_WOUND_GRID_CELLS),
                )
                .is_some(),
            "wound reproducer must exercise the sphere candidate grid"
        );
        let mut wound_ref_model = wound_model.clone();
        let got_spots = wound_lens.wound(&mut wound_model, 1, 0);
        let ref_spots = ref_wound(&wound_lens, &mut wound_ref_model, 1, 0);
        assert_eq!(got_spots.len(), 1);
        assert!(
            (got_spots[0].0 - 10.752_026).abs() < 1e-4
                && (got_spots[0].1 - 0.849_996_57).abs() < 1e-4,
            "unexpected wound spot: {:?}",
            got_spots[0]
        );
        assert_wound_eq(&got_spots, &ref_spots, &wound_model, &wound_ref_model);

        // Extreme coordinates fall back cleanly from sphere grid to all-parts scan.
        let mut far = Model::new();
        far.ball(V(200.0, 0.0, 0.0), V(0.5, 0.5, 0.5), gray);
        assert!(
            lit_lens
                .sphere_blocks_from_balls(&far.balls(), sun(), false, None)
                .is_none(),
            "extreme part coordinates must fall back cleanly"
        );
        assert_eq!(lit_lens.lit(&far, 1.0), ref_lit(&lit_lens, &far, 1.0));
        assert_eq!(lit_lens.shadow(&far), ref_shadow(&lit_lens, &far));
    }

    #[test]
    fn shallow_wedge_alone_respects_base_empty_block_gate() {
        let lens = Lens::centred(17, 17);
        let from = lens.ground(8.5, 8.5) + V(0.0, 0.0, 0.01);

        // Shallow wedge ALONE (without slab): `sample` accepts `from`, but
        // base's AABB empty-block gate skips (8, 8) -> both return 0.
        let mut wedge_only = Model::new();
        wedge_only.wedge(
            V(-0.3, -0.06, 0.01),
            V(0.15, 1.0, 0.000_04),
            0.07,
            0.0,
            mat(0.5, 0.5, 0.5),
        );
        let balls = wedge_only.balls();
        assert!(
            wedge_only.sample(&balls, from).is_some(),
            "this case must still be accepted by sample()/holds()"
        );
        let got_alone = lens.shadow(&wedge_only);
        let ref_alone = ref_shadow(&lens, &wedge_only);
        assert_eq!(got_alone.get(8, 8), 0);
        assert_eq!(ref_alone.get(8, 8), 0);
        assert_eq!(got_alone, ref_alone);

        // Adding the slab occupies block (1, 1) -> both return SHADOW (1).
        let mut slab_and_wedge = Model::new();
        slab_and_wedge
            .slab(
                V(-0.02, -0.02, 0.0),
                V(0.04, 0.04, 0.001),
                mat(0.5, 0.5, 0.5),
            )
            .wedge(
                V(-0.3, -0.06, 0.01),
                V(0.15, 1.0, 0.000_04),
                0.07,
                0.0,
                mat(0.5, 0.5, 0.5),
            );
        let got_both = lens.shadow(&slab_and_wedge);
        let ref_both = ref_shadow(&lens, &slab_and_wedge);
        assert_eq!(got_both.get(8, 8), palette::SHADOW);
        assert_eq!(ref_both.get(8, 8), palette::SHADOW);
        assert_eq!(got_both, ref_both);

        // Verify `ref_lit` matches `Lens::lit`'s base AABB primary-eye block gate
        // on a thin ellipsoid without a slab underneath.
        let mut thin_only = Model::new();
        thin_only.ball(
            V(0.05, 0.35, 0.2),
            V(0.25, 0.01, 1e-5),
            mat(0.75, 0.75, 0.75),
        );
        let mut thin_lens = Lens::centred(17, 17);
        thin_lens.samples = 1;
        thin_lens.zoom = 2.0;
        assert_eq!(
            thin_lens.lit(&thin_only, 1.0),
            ref_lit(&thin_lens, &thin_only, 1.0)
        );
    }

    #[test]
    fn candidate_grid_entry_budget_bounds_storage_and_matches_oracle() {
        // cell count (65,536) is within
        // `MAX_WOUND_GRID_CELLS`, but 256 overlapping spheres at zoom 64 would
        // require 16,777,216 candidate entries (~133 MiB) without an entry cap.
        let mut lens = Lens::centred(2040, 2040);
        lens.zoom = 64.0;
        assert_eq!(
            grid_dims(lens.w, lens.h),
            Some((256, 256, MAX_WOUND_GRID_CELLS))
        );

        let mut model = Model::new();
        let gray = mat(0.7, 0.7, 0.7);
        for _ in 0..256 {
            model.ball(V(0.0, 0.0, 0.0), V(0.6, 0.001, 0.001), gray);
        }
        let balls = model.balls();
        assert!(
            lens.sphere_blocks_from_balls(&balls, eye(), false, Some(MAX_WOUND_GRID_CELLS))
                .is_none(),
            "wound candidate grid must reject entry counts above MAX_CANDIDATE_GRID_ENTRIES"
        );
        assert!(
            lens.sphere_blocks_from_balls(&balls, sun(), false, None)
                .is_none(),
            "lit/shadow candidate grid must also enforce MAX_CANDIDATE_GRID_ENTRIES"
        );

        let mut ref_model = model.clone();
        let got = lens.wound(&mut model, 3, 11);
        let expected = ref_wound(&lens, &mut ref_model, 3, 11);
        assert_wound_eq(&got, &expected, &model, &ref_model);

        // A typical building-sized model stays well below the entry budget,
        // builds a compact CSR grid with strictly ascending part indices per
        // cell, and matches `ref_blocks` for AABB projection.
        let mut building = Model::new();
        for ix in 0..4 {
            for iy in 0..4 {
                let x = -1.2 + ix as f32 * 0.6;
                let y = -1.2 + iy as f32 * 0.6;
                building
                    .slab(V(x, y, 0.0), V(0.55, 0.55, 0.45), mat(0.6, 0.58, 0.55))
                    .slab(V(x + 0.1, y + 0.1, 0.45), V(0.35, 0.35, 0.35), HOUSE)
                    .rod(
                        V(x + 0.25, y + 0.25, 0.8),
                        V(x + 0.25, y + 0.25, 1.25),
                        0.05,
                        mat(0.4, 0.45, 0.5),
                    );
            }
        }
        let b_lens = Lens::centred(380, 340);
        let b_bounds = building.part_bounds();
        let b_balls = Model::balls_from_bounds(&b_bounds);
        let eye_grid = b_lens
            .sphere_blocks_from_balls(&b_balls, eye(), false, Some(MAX_WOUND_GRID_CELLS))
            .expect("normal building must stay well within candidate entry budget");
        let sun_grid = b_lens
            .sphere_blocks_from_balls(&b_balls, sun(), false, None)
            .expect("normal building sun grid must stay well within candidate entry budget");
        assert!(
            eye_grid.entries.len() < MAX_CANDIDATE_GRID_ENTRIES / 10,
            "unexpectedly large building eye grid: {} entries",
            eye_grid.entries.len()
        );
        assert!(
            sun_grid.entries.len() < MAX_CANDIDATE_GRID_ENTRIES / 10,
            "unexpectedly large building sun grid: {} entries",
            sun_grid.entries.len()
        );
        for grid in [&eye_grid, &sun_grid] {
            for c in 0..grid.bw * grid.bh {
                let slice = grid.cell(c);
                assert!(
                    slice.windows(2).all(|w| w[0] < w[1]),
                    "CSR cell {c} indices must be strictly ascending"
                );
            }
        }

        let csr_aabb = b_lens
            .blocks_from_bounds(&b_bounds, eye())
            .expect("building AABB CSR grid");
        let (ref_aabb, ref_bw) = ref_blocks(&b_lens, &building, eye());
        assert_eq!(csr_aabb.bw, ref_bw);
        assert_eq!(csr_aabb.bw * csr_aabb.bh, ref_aabb.len());
        for (c, expected_cell) in ref_aabb.iter().enumerate() {
            assert_eq!(csr_aabb.cell(c), expected_cell.as_slice());
        }
    }

    #[test]
    fn owners_grid_widens_past_u16_max() {
        let mut model = Model::new();
        let lo_mat = mat(0.2, 0.3, 0.8);
        let hi_mat = HOUSE;
        for _ in 0..usize::from(u16::MAX) {
            model.slab(V(0.0, 0.0, 0.0), V(0.01, 0.01, 0.01), lo_mat);
        }
        let origin = V(0.005, 0.005, 0.005);
        let narrow = model.owners_grid(&model.part_bounds(), origin, 0.01, [1, 1, 1]);
        assert!(matches!(narrow, Owners::Narrow(_)));
        assert_eq!(narrow.len(), 1);
        assert!(narrow.is_full(0));
        assert_eq!(narrow.get(0), usize::from(u16::MAX));
        assert_eq!(model.owned_part(narrow.get(0), origin).0, lo_mat);

        // Adding part index 65_535 (1-based owner 65_536) must widen to `Wide`.
        model.slab(V(0.0, 0.0, 0.0), V(0.01, 0.01, 0.01), hi_mat);
        let wide = model.owners_grid(&model.part_bounds(), origin, 0.01, [1, 1, 1]);
        assert!(matches!(wide, Owners::Wide(_)));
        assert_eq!(wide.len(), 1);
        assert!(wide.is_full(0));
        assert_eq!(wide.get(0), usize::from(u16::MAX) + 1);
        assert_eq!(model.owned_part(wide.get(0), origin).0, hi_mat);
    }

    #[test]
    fn primary_eye_grid_budget_and_byte_overflow_guards() {
        // 2040x2040 zoom-64 lens with 8,192 overlapping
        // unit spheres would require 536,870,912 CSR entries (4 GiB native /
        // 2 GiB wasm32) without an entry cap. `blocks_from_bounds` must reject
        // it in the zero-allocation pre-pass.
        let mut lens = Lens::centred(2040, 2040);
        lens.zoom = 64.0;
        let gray = mat(0.7, 0.7, 0.7);
        let mut model = Model::new();
        for _ in 0..8_192 {
            model.ball(V(0.0, 0.0, 0.0), V(1.0, 1.0, 1.0), gray);
        }
        let pbounds = model.part_bounds();
        assert!(
            lens.blocks_from_bounds(&pbounds, eye()).is_none(),
            "2040x2040 zoom-64 lens with 8,192 overlapping unit spheres must exceed entry budget"
        );
        assert!(
            lens.blocks_from_bounds(&pbounds[..512], eye()).is_none(),
            "2040x2040 zoom-64 lens with 512 overlapping unit spheres must also exceed entry budget"
        );

        // Synthetic byte-size and arithmetic overflow guards in `BlockGrid::build`
        // (all rejected before any allocation on both 32-bit and 64-bit targets).
        let elem_size = std::mem::size_of::<usize>();
        let max_elems = (isize::MAX as usize) / elem_size;
        assert!(
            BlockGrid::build(usize::MAX, 1, usize::MAX, 0, None, |_| (0..=0, 0..=0)).is_none(),
            "cells + 1 overflow must return None"
        );
        assert!(
            BlockGrid::build(max_elems, 1, max_elems, 0, None, |_| (0..=0, 0..=0)).is_none(),
            "offsets byte size > isize::MAX must return None"
        );
        assert!(
            BlockGrid::build(1, 1, 1, 1, None, |_| (0..=max_elems, 0..=0)).is_none(),
            "entries byte size > isize::MAX must return None"
        );
        assert!(
            BlockGrid::build(1, 1, 1, 1, None, |_| (0..=usize::MAX, 0..=0)).is_none(),
            "span_x + 1 overflow must return None"
        );
        let half_elems = max_elems / 2 + 1;
        assert!(
            BlockGrid::build(half_elems, 1, half_elems, 1, None, |_| {
                (0..=(half_elems - 1), 0..=0)
            })
            .is_none(),
            "combined offsets + entries byte size > isize::MAX must return None"
        );
        assert!(
            BlockGrid::build(2, 2, 3, 0, None, |_| (0..=0, 0..=0)).is_none(),
            "mismatched bw * bh != cells must return None"
        );
    }

    #[test]
    fn lit_streaming_fallback_matches_oracle_bit_identically() {
        let mut model = Model::new();
        model
            .slab(
                V(-0.45, -0.45, 0.0),
                V(0.9, 0.9, 0.2),
                mat(0.55, 0.52, 0.48).with(Pattern::Panels(0.2)),
            )
            .wedge(
                V(-0.3, -0.25, 0.2),
                V(0.6, 0.5, 0.3),
                0.08,
                0.15,
                HOUSE.with(Pattern::Hull(0.18)),
            )
            .slab(
                V(0.12, -0.18, 0.3),
                V(0.22, 0.22, 0.35),
                mat(0.65, 0.68, 0.72).metal(0.9),
            )
            .ball(
                V(-0.18, 0.18, 0.45),
                V(0.14, 0.14, 0.14),
                glow(0.95, 0.72, 0.22),
            )
            .cone(
                V(-0.28, -0.22, 0.0),
                V(-0.28, -0.22, 0.65),
                0.09,
                0.03,
                mat(0.35, 0.5, 0.6),
            );

        for (w, h) in [(1, 1), (7, 9), (8, 8), (17, 17), (25, 19)] {
            for figure in [false, true] {
                for samples in [1, 2] {
                    let mut lens = Lens::centred(w, h);
                    lens.figure = figure;
                    lens.samples = samples;
                    let light = if figure { 0.85 } else { 1.0 };
                    let streamed = lens.lit_with_eye_grid(&model, light, false);
                    let expected = ref_lit(&lens, &model, light);
                    let csr = lens.lit(&model, light);
                    assert!(
                        streamed.px.iter().any(|&px| px != 0),
                        "streamed fallback must produce non-empty image at {w}x{h}"
                    );
                    assert_eq!(
                        streamed, expected,
                        "streamed fallback must match ref_lit at {w}x{h} figure={figure} samples={samples}"
                    );
                    assert_eq!(
                        streamed, csr,
                        "streamed fallback must match CSR lit at {w}x{h} figure={figure} samples={samples}"
                    );
                }
            }
        }

        // Also exercise the streaming fallback on a bitten/hollow model.
        let mut bitten = model.clone();
        let lens = Lens::centred(25, 21);
        lens.wound(&mut bitten, 2, 23);
        let streamed_bitten = lens.lit_with_eye_grid(&bitten, 1.0, false);
        assert!(streamed_bitten.px.iter().any(|&px| px != 0));
        assert_eq!(streamed_bitten, ref_lit(&lens, &bitten, 1.0));

        // End-to-end default `Lens::lit` exceeding `MAX_CANDIDATE_GRID_ENTRIES`:
        // a 4096x1 strip has `bw = 513, bh = 1` (513 cells), so 1,025 wide
        // overlapping parts need 525,825 > 524,288 CSR entries and route
        // through the streaming fallback automatically.
        let mut strip_lens = Lens::centred(4096, 1);
        strip_lens.zoom = 64.0;
        strip_lens.samples = 1;
        let mut over_budget = Model::new();
        let thin_mat = mat(0.65, 0.6, 0.55);
        for _ in 0..1_024 {
            over_budget.ball(V(0.0, 0.0, 0.05), V(1.3, 0.001, 0.001), thin_mat);
        }
        over_budget.ball(V(0.0, 0.0, 0.15), V(0.12, 0.12, 0.12), mat(0.8, 0.3, 0.3));
        assert!(
            strip_lens
                .blocks_from_bounds(&over_budget.part_bounds(), eye())
                .is_none(),
            "real strip scene must exceed MAX_CANDIDATE_GRID_ENTRIES"
        );
        let got_strip = strip_lens.lit(&over_budget, 1.0);
        let ref_strip = ref_lit(&strip_lens, &over_budget, 1.0);
        assert!(
            got_strip.px.iter().any(|&px| px != 0),
            "over-budget Lens::lit must still render visible pixels"
        );
        assert_eq!(got_strip, ref_strip);
    }

    #[test]
    fn owners_succeeds_up_to_u16_max() {
        let mut small = Model::new();
        small
            .slab(V(0.0, 0.0, 0.0), V(0.2, 0.2, 0.2), mat(0.4, 0.4, 0.4))
            .slab(V(0.1, 0.0, 0.0), V(0.2, 0.2, 0.2), mat(0.8, 0.2, 0.2));
        let owners = small.owners(V(0.05, 0.05, 0.05), 0.1, [4, 1, 1]);
        assert_eq!(owners, vec![1, 2, 2, 0]);

        let mut max_model = Model::new();
        let m = mat(0.3, 0.5, 0.7);
        for _ in 0..usize::from(u16::MAX) {
            max_model.slab(V(0.0, 0.0, 0.0), V(0.01, 0.01, 0.01), m);
        }
        assert_eq!(
            max_model.owners(V(0.005, 0.005, 0.005), 0.01, [1, 1, 1]),
            vec![u16::MAX]
        );
    }

    #[test]
    #[should_panic(expected = "Model::owners supports at most 65535 parts, got 65536")]
    fn owners_panics_above_u16_max() {
        let mut model = Model::new();
        let m = mat(0.3, 0.5, 0.7);
        for _ in 0..=usize::from(u16::MAX) {
            model.slab(V(0.0, 0.0, 0.0), V(0.01, 0.01, 0.01), m);
        }
        let _ = model.owners(V(0.005, 0.005, 0.005), 0.01, [1, 1, 1]);
    }

    #[test]
    fn shadow_uses_sun_candidates_for_sample_and_matches_oracle() {
        // Direct check that `sample_among` matches `sample` in reverse-index
        // precedence order on overlapping parts.
        let mut overlap = Model::new();
        let m1 = mat(0.2, 0.3, 0.4);
        let m2 = mat(0.9, 0.4, 0.2);
        overlap.ball(V(0.0, 0.0, 0.1), V(0.2, 0.2, 0.2), m1).ball(
            V(0.0, 0.0, 0.1),
            V(0.2, 0.2, 0.2),
            m2,
        );
        let oballs = overlap.balls();
        let p = V(0.05, 0.0, 0.1);
        let got_sample = overlap.sample_among(&oballs, &[0, 1], p);
        let ref_sample = overlap.sample(&oballs, p);
        assert_eq!(got_sample.map(|x| x.0), Some(m2));
        assert_eq!(got_sample.map(|x| x.0), ref_sample.map(|x| x.0));
        assert_eq!(
            got_sample.map(|x| (x.1.0.to_bits(), x.1.1.to_bits(), x.1.2.to_bits())),
            ref_sample.map(|x| (x.1.0.to_bits(), x.1.1.to_bits(), x.1.2.to_bits()))
        );

        // 16x16 arrangement of separated small spheres: half sit right across
        // the ground shadow plane (`z = 0.01`) so `sample_among` is exercised,
        // and half sit elevated so sun-ray blocking is exercised, with open
        // unshadowed gaps between them.
        let mut model = Model::new();
        let gray = mat(0.6, 0.6, 0.6);
        for iy in 0..16 {
            for ix in 0..16 {
                let x = -2.25 + ix as f32 * 0.3;
                let y = -2.25 + iy as f32 * 0.3;
                if (ix + iy) % 2 == 0 {
                    model.ball(V(x, y, 0.01), V(0.045, 0.045, 0.008), gray);
                } else {
                    model.ball(V(x, y, 0.28), V(0.045, 0.045, 0.045), gray);
                }
            }
        }
        assert_eq!(model.parts.len(), 256);

        let lens = Lens::centred(240, 140);
        let sun = sun();
        let pbounds = model.part_bounds();
        let balls = Model::balls_from_bounds(&pbounds);
        let sun_candidates = lens
            .sphere_blocks_from_balls(&balls, sun, false, None)
            .expect("16x16 sphere grid must build sun_candidates");
        let max_cell_candidates = (0..sun_candidates.bw * sun_candidates.bh)
            .map(|c| sun_candidates.cell(c).len())
            .max()
            .unwrap_or(0);
        assert!(
            max_cell_candidates > 0 && max_cell_candidates < model.parts.len() / 8,
            "sun_candidates must narrow per-block work far below all 256 parts, got max {max_cell_candidates}"
        );

        // Verify the test scene exercises both positive `sample_among`-only
        // pixels and unshadowed pixels inside occupied blocks via `sun_candidates`.
        let gate_blocks = lens
            .occupied_from_bounds(&pbounds, sun)
            .expect("occupied gate blocks");
        let mut sample_only_hits = 0usize;
        let mut unshadowed_in_gate = 0usize;
        for y in 0..lens.h {
            for x in 0..lens.w {
                if gate_blocks.is_empty_at_pixel(x, y) {
                    continue;
                }
                let from = lens.ground(x as f32 + 0.5, y as f32 + 0.5) + V(0.0, 0.0, 0.01);
                if let Some(among) = lens.block_at(&sun_candidates, sun, from) {
                    let ray_hit = model.blocked_among(&balls, among, from, sun);
                    let sample_hit = model.sample_among(&balls, among, from).is_some();
                    if !ray_hit && sample_hit {
                        sample_only_hits += 1;
                    } else if !ray_hit && !sample_hit {
                        unshadowed_in_gate += 1;
                    }
                }
            }
        }
        assert!(
            sample_only_hits > 0 && unshadowed_in_gate > 0,
            "16x16 sphere test must exercise both sample_among hits ({sample_only_hits}) and misses ({unshadowed_in_gate})"
        );

        let got = lens.shadow(&model);
        let expected = ref_shadow(&lens, &model);
        assert!(got.px.contains(&palette::SHADOW));
        assert_eq!(got, expected);

        // Also check a bitten version of the 16x16 sphere arrangement.
        let mut bitten = model.clone();
        bitten.bites.push((V(0.0, 0.0, 0.2), 0.6));
        assert_eq!(lens.shadow(&bitten), ref_shadow(&lens, &bitten));
    }
}
