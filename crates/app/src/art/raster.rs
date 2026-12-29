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

#[derive(Clone, Copy)]
pub(crate) struct Pose {
    pub(crate) body: Part,
    pub(crate) shadow: Option<Part>,
}

#[derive(Default)]
pub(crate) struct Poses {
    cache: BTreeMap<(usize, u8), Option<Pose>>,
    warned: BTreeSet<usize>,
    /// One representative fallback for the current drawing's notes.
    pub(crate) warning: Option<String>,
}

impl Poses {
    /// Only a successfully drawn heading can rule out a fallback.
    pub(crate) fn drawn(&self, model: &Model, heading: u16) -> bool {
        self.cache
            .get(&(model.id, voxel::facing32(heading)))
            .is_some_and(Option::is_some)
    }

    pub(crate) fn get(&mut self, scene: &mut Scene, model: &Model, heading: u16) -> Option<Pose> {
        // Use the entry as well as the heading. Two types can intentionally
        // share geometry with different sizes, orientations and shadows.
        let key = (model.id, voxel::facing32(heading));
        *self.cache.entry(key).or_insert_with(|| {
            match draw(scene, model, heading) {
                Ok(pose) => Some(pose),
                Err(e) => {
                    if self.warned.insert(model.id) {
                        let warning = format!(
                            "glasnost-art entry {} could not draw facing {} ({e}), keeping original art",
                            model.id + 1,
                            key.1
                        );
                        log::warn!("{warning}");
                        self.warning.get_or_insert(warning);
                    }
                    None
                }
            }
        })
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
    scale: usize,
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
    fn new(model: &Model, shadow: bool) -> Self {
        // The feet are the origin. Every normalized point is within one
        // bounding-box diagonal. The extra pixel covers rounding at edges.
        let origin = model.size as i32 + 1;
        let scale = if shadow { 1 } else { 2 };
        let stride = 2 * origin as usize * scale;
        Self {
            stride,
            origin,
            scale,
            shadow,
            samples: vec![Sample::default(); stride * stride],
        }
    }

    fn triangle(
        &mut self,
        t: &Triangle,
        m: &Material,
        projection: Mat3,
        budget: &mut usize,
    ) -> Result<()> {
        let [a, b, c] = t.vertices.map(|mut vertex| {
            if self.shadow {
                vertex.position.y = 0.;
            }
            let p = projection * vertex.position;
            let xy = (p.truncate() + self.origin as f32) * self.scale as f32;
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
        let n = Vec3::new(normal.x, normal.y, normal.z / self.scale as f32).normalize()
            * normal.z.signum();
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
    fn finish(self) -> Option<Image> {
        let (mut x0, mut y0, mut x1, mut y1) = (self.stride, self.stride, 0, 0);
        for (i, p) in self.samples.iter().enumerate() {
            if p.rgba[3] == 0 {
                continue;
            }
            let (x, y) = (i % self.stride / self.scale, i / self.stride / self.scale);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let mut rgba = Vec::with_capacity(w * h * 4);
        let mut indices = Vec::with_capacity(w * h);
        let n = (self.scale * self.scale) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let mut rgb = [0u32; 3];
                let (mut direct, mut team, mut ramp) = (0u32, 0u32, 0u32);
                for dy in 0..self.scale {
                    let i = (y * self.scale + dy) * self.stride + x * self.scale;
                    for p in &self.samples[i..i + self.scale] {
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
        let offset = [x0 as i32 - self.origin, y0 as i32 - self.origin];
        Some(Image {
            w: w as u32,
            h: h as u32,
            offset,
            rgba,
            indices,
        })
    }
}

fn draw(scene: &mut Scene, model: &Model, heading: u16) -> Result<Pose> {
    let projection = projection(heading, model);
    let mut budget = 8_000_000;
    let mut pass = |shadow| {
        let mut raster = Raster::new(model, shadow);
        for t in &model.mesh.triangles {
            raster.triangle(
                t,
                &model.mesh.materials[t.material],
                projection,
                &mut budget,
            )?;
        }
        Ok::<_, &'static str>(raster.finish())
    };
    let body = pass(false)?.ok_or("no visible model pixels")?;
    let shadow = if model.shadow { pass(true)? } else { None };
    let id = scene
        .add_rgba(body.w, body.h, body.rgba, Some(&body.indices))
        .ok_or("invalid model frame")?;
    Ok(Pose {
        body: (id, body.offset),
        shadow: shadow.map(|s| {
            let image = IndexedImage::new(s.w, s.h, s.indices).expect("raster dimensions");
            (scene.add_image(image), s.offset)
        }),
    })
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
}
