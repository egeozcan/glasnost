//! Draw each requested heading once. Depth *within* a static model comes
//! from the triangles. The resulting image uses the usual map depth reader,
//! house palette, visibility, selection and object ordering (S-0102).

use std::collections::{BTreeMap, BTreeSet};

use glam::{Mat3, Vec2, Vec3, Vec4};
use glasnost_fmt::image::IndexedImage;
use glasnost_render::{scene::Scene, voxel};

use super::{
    Model,
    mesh::{Alpha, Material, Triangle},
    resources::Result,
};

type Part = (u32, [i32; 2]);

const MAX_HD_POSE_PIXELS: usize = 16 * 1024 * 1024;
const MAX_SCRATCH_BYTES: usize = 24 * 1024 * 1024;
const INITIAL_HD_WORK_BUDGET: usize = 12_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HdError {
    Deterministic,
    WorkLimit,
}

#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub(crate) body: Part,
    pub(crate) shadow: Option<Part>,
}

/// Canonical 1× logical crop rectangle in raster grid coordinates `[0..2*origin]`,
/// shared across every rasterization density so logical bounds, offset, and
/// upright depth anchor (`r1`) are invariant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CanonicalRect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

#[derive(Clone, Copy)]
struct BasePose {
    pose: Pose,
    rect: CanonicalRect,
}

#[derive(Default)]
pub(crate) struct Poses {
    /// Pinned 1× poses (reserved at load time across 32 headings; `None` caches
    /// deterministic failures).
    cache: BTreeMap<(usize, u8), Option<BasePose>>,
    /// Separate bounded transient cache for HD (`D > 1`) model bodies, sharing
    /// the 1× shadow and canonical logical rectangle.
    hd_cache: BTreeMap<(usize, u8, u8), (Pose, u64)>,
    /// Deterministic failures for `(model_id, facing, D)` (separate from
    /// transient cache-budget exhaustion).
    hd_failed: BTreeSet<(usize, u8, u8)>,
    hd_free: Vec<u32>,
    hd_pixels: usize,
    warned: BTreeSet<usize>,
    /// One representative fallback for the current drawing's notes.
    pub(crate) warning: Option<String>,
}

impl Poses {
    /// Only a successfully drawn 1× heading rules out a fallback (HD poses
    /// always fall back gracefully to the valid 1× pose before original art).
    pub(crate) fn drawn(&self, model: &Model, heading: u16) -> bool {
        self.cache
            .get(&(model.id, voxel::facing32(heading)))
            .is_some_and(Option::is_some)
    }

    /// Resolves the pose at 1× (compatibility helper for existing tests).
    #[cfg(test)]
    pub(crate) fn get(&mut self, scene: &mut Scene, model: &Model, heading: u16) -> Option<Pose> {
        self.get_scaled(scene, model, heading, 1, 0)
    }

    /// Resolves the pose at up to `min(model.max_scale, render_scale)`.
    /// Always preserves the canonical 1× logical rectangle, shadow, and
    /// negative-result cache; steps down HD density (`D -> D-1 -> ... -> 1`)
    /// before ever falling back to original art.
    pub(crate) fn get_scaled(
        &mut self,
        scene: &mut Scene,
        model: &Model,
        heading: u16,
        render_scale: u32,
        now: u64,
    ) -> Option<Pose> {
        let facing = voxel::facing32(heading);
        let key = (model.id, facing);
        let base = *self.cache.entry(key).or_insert_with(|| {
            match draw_base(scene, model, heading) {
                Ok(base) => Some(base),
                Err(e) => {
                    if self.warned.insert(model.id) {
                        let warning = format!(
                            "glasnost-art entry {} could not draw facing {} ({e}), keeping original art",
                            model.id + 1,
                            facing
                        );
                        log::warn!("{warning}");
                        self.warning.get_or_insert(warning);
                    }
                    None
                }
            }
        });
        let base = base?;
        let want = model.max_scale.min(render_scale.clamp(1, 4) as u8);
        if want <= 1 {
            return Some(base.pose);
        }
        if let Some((pose, used)) = self.hd_cache.get_mut(&(model.id, facing, want)) {
            *used = now;
            return Some(*pose);
        }
        // Step down density with a shared cumulative work budget before falling
        // back to the valid 1× pose.
        let mut work_budget = INITIAL_HD_WORK_BUDGET;
        let lw = base.rect.x1 - base.rect.x0;
        let lh = base.rect.y1 - base.rect.y0;
        for d in (2..=want).rev() {
            let hd_key = (model.id, facing, d);
            if let Some((pose, used)) = self.hd_cache.get_mut(&hd_key) {
                *used = now;
                return Some(*pose);
            }
            if self.hd_failed.contains(&hd_key) {
                continue;
            }
            let need_px = (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
            if self.hd_pixels.saturating_add(need_px) > MAX_HD_POSE_PIXELS {
                // Transient cache exhaustion: do NOT record in `hd_failed`.
                continue;
            }
            let started_full = work_budget == INITIAL_HD_WORK_BUDGET;
            match draw_hd_body(model, heading, d, base.rect, &mut work_budget) {
                Ok(body) => {
                    let reuse = self.hd_free.last().copied();
                    if let Some(id) = scene.put_rgba_scaled(
                        reuse,
                        body.w,
                        body.h,
                        d,
                        body.rgba,
                        Some(&body.indices),
                    ) {
                        if reuse.is_some() {
                            self.hd_free.pop();
                        }
                        let pose = Pose {
                            body: (id, body.offset),
                            shadow: base.pose.shadow,
                        };
                        self.hd_pixels += (body.w as usize) * (body.h as usize);
                        self.hd_cache.insert(hd_key, (pose, now));
                        return Some(pose);
                    }
                }
                Err(HdError::Deterministic) => {
                    self.hd_failed.insert(hd_key);
                }
                Err(HdError::WorkLimit) => {
                    if started_full {
                        self.hd_failed.insert(hd_key);
                    } else {
                        for lower in (2..d).rev() {
                            if let Some((pose, used)) =
                                self.hd_cache.get_mut(&(model.id, facing, lower))
                            {
                                *used = now;
                                return Some(*pose);
                            }
                        }
                        break;
                    }
                }
            }
        }
        Some(base.pose)
    }

    /// Retires stale transient HD poses after a completed redraw, releasing
    /// their RGBA pairs cleanly while keeping pinned 1× poses intact.
    pub(crate) fn retire(&mut self, scene: &mut Scene, stale: impl Fn(u64) -> bool) {
        self.hd_cache.retain(|_, &mut (pose, used)| {
            if !stale(used) {
                return true;
            }
            let id = pose.body.0;
            self.hd_pixels = self
                .hd_pixels
                .saturating_sub(scene.images[id as usize].pixels().len());
            scene
                .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                .expect("an hd pose pair");
            self.hd_free.push(id);
            false
        });
    }
}

/// Projection in pixels, Y down on screen and +Z towards the viewer.
fn projection(heading: u16, model: &Model) -> Mat3 {
    // spec: S-0105 claims 1 and 3. First take Y-up/+Z-forward to the
    // game's Z-up/+X-forward basis. Optional positive yaw turns clockwise.
    let q = voxel::VoxelQuirks::default();
    let angle = voxel::body_angle(heading) - f64::from(model.yaw).to_radians();
    let rows = voxel::view(&q).rotate_z(angle, &q).0;
    let [x, y, z] = rows.map(|[a, b, c, _]| Vec3::new(b, c, a));
    Mat3::from_cols(x, -y, z).transpose() * model.size as f32
}

fn srgb(x: f32) -> u8 {
    let v = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round() as u8
}

fn linear(c: u8) -> f32 {
    let x = f32::from(c) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Clone, Copy, Default)]
struct Sample {
    depth: f32,
    rgba: [u8; 4],
    index: u8,
}

fn shade(t: &Triangle, m: &Material, w: Vec3, light: f32, shadow: bool) -> ([u8; 4], u8) {
    let [a, b, c] = &t.vertices;
    let mut colour = (a.colour * w.x + b.colour * w.y + c.colour * w.z) * m.colour;
    if let Some(texture) = &m.texture {
        let [r, g, b, a] = texture.sample(a.uv * w.x + b.uv * w.y + c.uv * w.z);
        colour *= Vec4::new(linear(r), linear(g), linear(b), f32::from(a) / 255.);
    }
    let alpha = match m.alpha {
        Alpha::Opaque => 255,
        Alpha::Mask(cutoff) => {
            if colour.w >= cutoff {
                255
            } else {
                0
            }
        }
        Alpha::Blend => (colour.w * 255.).round() as u8,
    };
    if shadow {
        return ([0, 0, 0, alpha], 0);
    }
    if m.team {
        // spec: S-0103 claim 6 (the house ramp, brightest first).
        let step = (14.0 - 12.0 * light).round().clamp(0., 14.) as u8;
        return ([0, 0, 0, alpha], 16 + step);
    }
    (
        [
            srgb(colour.x * light),
            srgb(colour.y * light),
            srgb(colour.z * light),
            alpha,
        ],
        0,
    )
}

struct Raster {
    stride: usize,
    origin: i32,
    samples: Vec<Sample>,
    density: usize,
    aa: usize,
    total_scale: usize,
    shadow: bool,
}

struct Image {
    w: u32,
    h: u32,
    offset: [i32; 2],
    rgba: Vec<u8>,
    indices: Vec<u8>,
}

impl Raster {
    #[cfg(test)]
    fn new(model: &Model, shadow: bool) -> Self {
        Self::with_density(model, shadow, 1).expect("1x scratch always fits")
    }

    fn with_density(model: &Model, shadow: bool, density: u8) -> Result<Self> {
        // The feet are the origin. Every normalized point is within one
        // bounding-box diagonal. The extra pixel covers rounding at edges.
        let origin = model.size as i32 + 1;
        let density = if shadow {
            1
        } else {
            usize::from(density.clamp(1, 4))
        };
        let aa = if shadow || density >= 2 { 1 } else { 2 };
        let total_scale = density * aa;
        let stride = 2 * origin as usize * total_scale;
        let bytes = stride
            .checked_mul(stride)
            .and_then(|n| n.checked_mul(std::mem::size_of::<Sample>()))
            .ok_or("model raster scratch limit exceeded")?;
        if bytes > MAX_SCRATCH_BYTES {
            return Err("model raster scratch limit exceeded");
        }
        Ok(Self {
            stride,
            origin,
            density,
            aa,
            total_scale,
            shadow,
            samples: vec![Sample::default(); stride * stride],
        })
    }

    fn triangle(
        &mut self,
        t: &Triangle,
        m: &Material,
        projection: Mat3,
        budget: &mut usize,
    ) -> Result<()> {
        let scale = self.total_scale as f32;
        let [a, b, c] = t.vertices.map(|mut vertex| {
            if self.shadow {
                vertex.position.y = 0.;
            }
            let p = projection * vertex.position;
            let xy = (p.truncate() + self.origin as f32) * scale;
            xy.extend(p.z)
        });
        let (ab, ac) = (b - a, c - a);
        let normal = ab.cross(ac);
        if normal.z.abs() < 1e-6 {
            return Ok(());
        }
        let min = a
            .min(b)
            .min(c)
            .truncate()
            .floor()
            .clamp(Vec2::ZERO, Vec2::splat(self.stride as f32))
            .as_uvec2();
        let max = a
            .max(b)
            .max(c)
            .truncate()
            .ceil()
            .clamp(Vec2::ZERO, Vec2::splat(self.stride as f32))
            .as_uvec2();
        // Limit even pathological overdraw. No image enters the scene
        // until both passes have succeeded.
        let area = (max.x - min.x) * (max.y - min.y);
        *budget = budget
            .checked_sub(area as usize)
            .ok_or("model raster work limit exceeded")?;
        let n = Vec3::new(normal.x, normal.y, normal.z / scale).normalize() * normal.z.signum();
        let light = 0.38 + 0.73 * n.dot(Vec3::new(-0.49, -0.75, 0.44)).max(0.0);
        let d = normal.z.recip();
        for y in min.y..max.y {
            for x in min.x..max.x {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - a.truncate();
                let v = p.perp_dot(ac.truncate()) * d;
                let w = ab.truncate().perp_dot(p) * d;
                let u = 1.0 - v - w;
                if u < -1e-6 || v < -1e-6 || w < -1e-6 {
                    continue;
                }
                let depth = a.z + ab.z * v + ac.z * w;
                let dst = &mut self.samples[y as usize * self.stride + x as usize];
                if dst.rgba[3] != 0 && (self.shadow || dst.depth >= depth) {
                    continue;
                }
                let (rgba, index) = shade(t, m, Vec3::new(u, v, w), light, self.shadow);
                if rgba[3] != 0 {
                    *dst = Sample { depth, rgba, index };
                }
            }
        }
        Ok(())
    }

    /// Resolve subsamples with premultiplied weights, keeping house-colour
    /// indices independent of the particular player this pose will draw for.
    #[cfg(test)]
    fn finish(self) -> Option<Image> {
        self.finish_with_rect(None).map(|(img, _)| img)
    }

    fn finish_with_rect(self, canonical: Option<CanonicalRect>) -> Option<(Image, CanonicalRect)> {
        let rect = match canonical {
            Some(r) => r,
            None => {
                let (mut x0, mut y0, mut x1, mut y1) = (self.stride, self.stride, 0, 0);
                for (i, p) in self.samples.iter().enumerate() {
                    if p.rgba[3] == 0 {
                        continue;
                    }
                    let (x, y) = (
                        i % self.stride / self.total_scale,
                        i / self.stride / self.total_scale,
                    );
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
                if x1 <= x0 || y1 <= y0 {
                    return None;
                }
                CanonicalRect { x0, y0, x1, y1 }
            }
        };
        let (ox0, oy0, ox1, oy1) = (
            rect.x0 * self.density,
            rect.y0 * self.density,
            rect.x1 * self.density,
            rect.y1 * self.density,
        );
        if ox1 <= ox0 || oy1 <= oy0 {
            return None;
        }
        let (w, h) = (ox1 - ox0, oy1 - oy0);
        let mut rgba = Vec::with_capacity(w * h * 4);
        let mut indices = Vec::with_capacity(w * h);
        let n = (self.aa * self.aa) as u32;
        for y in oy0..oy1 {
            for x in ox0..ox1 {
                let mut rgb = [0u32; 3];
                let (mut direct, mut team, mut ramp) = (0u32, 0u32, 0u32);
                for dy in 0..self.aa {
                    let i = (y * self.aa + dy) * self.stride + x * self.aa;
                    for p in &self.samples[i..i + self.aa] {
                        let a = u32::from(p.rgba[3]);
                        if p.index != 0 {
                            team += a;
                            ramp += u32::from(p.index) * a;
                        } else {
                            direct += a;
                            for (c, v) in rgb.iter_mut().zip(p.rgba) {
                                *c += u32::from(v) * a;
                            }
                        }
                    }
                }
                let alpha = ((direct + team).div_ceil(n)) as u8;
                if self.shadow {
                    indices.push(u8::from(alpha > 0));
                    continue;
                }
                let index = if team > direct {
                    (ramp / team) as u8
                } else {
                    0
                };
                indices.push(index);
                rgba.extend(rgb.map(|c| (c / direct.max(1)) as u8));
                rgba.push(alpha);
            }
        }
        let offset = [rect.x0 as i32 - self.origin, rect.y0 as i32 - self.origin];
        Some((
            Image {
                w: w as u32,
                h: h as u32,
                offset,
                rgba,
                indices,
            },
            rect,
        ))
    }
}

fn draw_base(scene: &mut Scene, model: &Model, heading: u16) -> Result<BasePose> {
    let projection = projection(heading, model);
    let mut budget = 8_000_000;
    let mut pass = |shadow| {
        let mut raster = Raster::with_density(model, shadow, 1)?;
        for t in &model.mesh.triangles {
            raster.triangle(
                t,
                &model.mesh.materials[t.material],
                projection,
                &mut budget,
            )?;
        }
        Ok::<_, &'static str>(raster.finish_with_rect(None))
    };
    let (body, rect) = pass(false)?.ok_or("no visible model pixels")?;
    let shadow = if model.shadow {
        pass(true)?.map(|(img, _)| img)
    } else {
        None
    };
    let id = scene
        .add_rgba(body.w, body.h, body.rgba, Some(&body.indices))
        .ok_or("invalid model frame")?;
    Ok(BasePose {
        pose: Pose {
            body: (id, body.offset),
            shadow: shadow.map(|s| {
                let image = IndexedImage::new(s.w, s.h, s.indices).expect("raster dimensions");
                (scene.add_image(image), s.offset)
            }),
        },
        rect,
    })
}

fn draw_hd_body(
    model: &Model,
    heading: u16,
    density: u8,
    rect: CanonicalRect,
    budget: &mut usize,
) -> std::result::Result<Image, HdError> {
    let projection = projection(heading, model);
    let mut raster =
        Raster::with_density(model, false, density).map_err(|_| HdError::Deterministic)?;
    for t in &model.mesh.triangles {
        raster
            .triangle(t, &model.mesh.materials[t.material], projection, budget)
            .map_err(|_| HdError::WorkLimit)?;
    }
    raster
        .finish_with_rect(Some(rect))
        .map(|(img, _)| img)
        .ok_or(HdError::Deterministic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::mesh::{Mesh, Vertex};
    use std::sync::Arc;

    #[test]
    fn nearest_surface_wins_in_both_orders_and_work_is_bounded() {
        let model = Model {
            id: 0,
            mesh: Arc::new(Mesh::default()),
            size: 24,
            yaw: 0.0,
            shadow: false,
            ground_anchor: false,
            max_scale: 1,
        };
        let face = |z, colour| Triangle {
            material: 0,
            vertices: [[-4., -4.], [4., -4.], [0., 4.]].map(|[x, y]| Vertex {
                position: Vec3::new(x, y, z),
                uv: Vec2::ZERO,
                colour,
            }),
        };
        let near = face(2., Vec4::new(0., 1., 0., 1.));
        let far = face(-2., Vec4::new(1., 0., 0., 1.));
        let material = Material::default();
        for order in [[&near, &far], [&far, &near]] {
            let mut r = Raster::new(&model, false);
            let mut remaining = 512;
            for t in order {
                r.triangle(t, &material, Mat3::IDENTITY, &mut remaining)
                    .unwrap();
            }
            assert!(
                r.triangle(&far, &material, Mat3::IDENTITY, &mut remaining)
                    .is_err()
            );
            let image = r.finish().unwrap();
            assert!(
                image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] != 0)
                    .all(|p| p[0] == 0 && p[1] > 0)
            );
        }
    }

    #[test]
    fn hd_model_preserves_canonical_logical_bounds_and_retires_cleanly() {
        let tri = Triangle {
            material: 0,
            vertices: [[-0.4, 0.0], [0.4, 0.0], [0.0, 0.6]].map(|[x, y]| Vertex {
                position: Vec3::new(x, y, 0.0),
                uv: Vec2::ZERO,
                colour: Vec4::ONE,
            }),
        };
        let model = Model {
            id: 0,
            mesh: Arc::new(Mesh {
                triangles: vec![tri],
                materials: vec![Material::default()],
            }),
            size: 24,
            yaw: 0.0,
            shadow: true,
            ground_anchor: false,
            max_scale: 2,
        };
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        let p1 = poses.get_scaled(&mut scene, &model, 0, 1, 0).unwrap();
        let p2 = poses.get_scaled(&mut scene, &model, 0, 2, 0).unwrap();
        assert_eq!(p1.body.1, p2.body.1, "logical offset invariant");
        assert_eq!(
            scene.logical_size(p1.body.0),
            scene.logical_size(p2.body.0),
            "logical bounds and upright depth anchor invariant"
        );
        assert_eq!(scene.image_scale(p2.body.0), 2);
        assert_eq!(p1.shadow, p2.shadow, "shares 1x shadow");
        poses.retire(&mut scene, |used| used < 1);
        assert_eq!(scene.logical_size(p2.body.0), (0, 0));
        assert_ne!(
            scene.logical_size(p1.body.0),
            (0, 0),
            "1x base stays pinned"
        );
    }

    #[test]
    fn hd_work_budget_exhaustion_at_4x_does_not_poison_lower_densities() {
        // One visible triangle plus thin diagonal slivers whose combined bounding-box
        // area fits in 1x (8M) and 3x (12M) but exceeds 4x (12M).
        let visible = Triangle {
            material: 0,
            vertices: [[-0.2, 0.0, 0.0], [0.2, 0.0, 0.0], [0.0, 0.3, 0.0]].map(|[x, y, z]| {
                Vertex {
                    position: Vec3::new(x, y, z),
                    uv: Vec2::ZERO,
                    colour: Vec4::ONE,
                }
            }),
        };
        let sliver = || Triangle {
            material: 0,
            vertices: [[-0.9, 0.0, -0.9], [0.9, 0.9, 0.9], [0.85, 0.9, 0.9]].map(|[x, y, z]| {
                Vertex {
                    position: Vec3::new(x, y, z),
                    uv: Vec2::ZERO,
                    colour: Vec4::ONE,
                }
            }),
        };
        let probe_model = Model {
            id: 0,
            mesh: Arc::new(Mesh::default()),
            size: 64,
            yaw: 0.0,
            shadow: false,
            ground_anchor: false,
            max_scale: 4,
        };
        let mut probe_raster = Raster::with_density(&probe_model, false, 4).unwrap();
        let mut probe_budget = INITIAL_HD_WORK_BUDGET;
        probe_raster
            .triangle(
                &sliver(),
                &Material::default(),
                projection(0, &probe_model),
                &mut probe_budget,
            )
            .unwrap();
        let cost_4x = INITIAL_HD_WORK_BUDGET - probe_budget;
        assert!(cost_4x > 0, "sliver must have non-zero projected area");
        // Pick count so 4x exceeds 12M (consuming most of the budget first),
        // while 3x (~9/16 of 4x) fits comfortably under 12M on a fresh budget.
        let count = (INITIAL_HD_WORK_BUDGET / cost_4x) + 10;
        let mut triangles = Vec::with_capacity(count + 1);
        triangles.push(visible);
        triangles.resize_with(count + 1, sliver);
        let model = Model {
            mesh: Arc::new(Mesh {
                triangles,
                materials: vec![Material::default()],
            }),
            ..probe_model
        };
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        let facing = voxel::facing32(0);

        // First call: 4x exhausts work_budget and is recorded as a deterministic failure;
        // 3x hits cumulative exhaustion on the remaining budget and must NOT be poisoned.
        let p_first = poses.get_scaled(&mut scene, &model, 0, 4, 0).unwrap();
        assert_eq!(scene.image_scale(p_first.body.0), 1);
        assert!(poses.hd_failed.contains(&(0, facing, 4)));
        assert!(!poses.hd_failed.contains(&(0, facing, 3)));
        assert!(!poses.hd_failed.contains(&(0, facing, 2)));

        // Subsequent call: 4x is skipped immediately, so 3x runs with a fresh budget and succeeds.
        let p_second = poses.get_scaled(&mut scene, &model, 0, 4, 1).unwrap();
        assert_eq!(scene.image_scale(p_second.body.0), 3);
    }
}
