//! Static, triangulated presentation geometry. File formats end here.
//! Positions are Y-up, +Z forward. Centre the footprint on the origin,
//! normalize the bounding box diagonal, and leave the feet at Y = 0.

mod gltf;
mod obj;

use std::sync::Arc;

use glam::{Vec2, Vec3, Vec4};
use image::RgbaImage;

use super::resources::{Resources, Result, extension};

const TRIANGLES: usize = 65_536;
const MATERIALS: usize = 256;

#[derive(Clone, Copy, Debug)]
pub(super) struct Vertex {
    pub position: Vec3,
    pub uv: Vec2,
    pub colour: Vec4,
}

#[derive(Debug)]
pub(super) struct Triangle {
    pub vertices: [Vertex; 3],
    pub material: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) enum Alpha {
    #[default]
    Opaque,
    Mask(f32),
    Blend,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) enum Wrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

impl Wrap {
    fn pixel(self, t: f32, size: u32) -> u32 {
        let t = match self {
            Self::Repeat => t.rem_euclid(1.0),
            Self::Clamp => t.clamp(0.0, 1.0),
            Self::Mirror => 1.0 - (t.rem_euclid(2.0) - 1.0).abs(),
        };
        ((t * size as f32) as u32).min(size - 1)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Texture {
    image: Arc<RgbaImage>,
    wrap: [Wrap; 2],
}

impl Texture {
    pub(super) fn sample(&self, uv: Vec2) -> [u8; 4] {
        let (w, h) = self.image.dimensions();
        self.image
            .get_pixel(self.wrap[0].pixel(uv.x, w), self.wrap[1].pixel(uv.y, h))
            .0
    }
}

#[derive(Clone, Debug)]
pub(super) struct Material {
    pub colour: Vec4,
    pub texture: Option<Texture>,
    pub team: bool,
    pub alpha: Alpha,
}

pub(super) type Library = Vec<(String, Material)>;

impl Default for Material {
    fn default() -> Self {
        Self {
            colour: Vec4::ONE,
            texture: None,
            team: false,
            alpha: Alpha::Opaque,
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Mesh {
    pub triangles: Vec<Triangle>,
    pub materials: Vec<Material>,
}

impl Mesh {
    fn add_material(&mut self, material: Material) -> Result<usize> {
        if self.materials.len() >= MATERIALS {
            return Err("too many materials");
        }
        let index = self.materials.len();
        self.materials.push(material);
        Ok(index)
    }

    fn push(
        &mut self,
        files: &mut Resources<'_>,
        vertices: [Vertex; 3],
        material: usize,
    ) -> Result<()> {
        if self.triangles.len() >= TRIANGLES || files.triangles == 0 {
            return Err("model or pack triangle limit exceeded");
        }
        files.triangles -= 1;
        if vertices.iter().any(|v| {
            !v.position.is_finite()
                || v.position.abs().max_element() > 1e12
                || !v.uv.is_finite()
                || v.uv.abs().max_element() > 1e8
                || !v.colour.is_finite()
                || v.colour.min_element() < 0.
                || v.colour.max_element() > 1.
        }) {
            return Err("invalid vertex");
        }
        self.triangles.push(Triangle { vertices, material });
        Ok(())
    }

    fn normalize(&mut self) -> Result<()> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        for t in &self.triangles {
            for v in &t.vertices {
                min = min.min(v.position);
                max = max.max(v.position);
            }
        }
        let span = (max - min).length();
        if !span.is_finite() || span <= 0.0 {
            return Err("empty geometry");
        }
        let centre = min + (max - min) * Vec3::new(0.5, 0.0, 0.5);
        let mut visible = false;
        for t in &mut self.triangles {
            for v in &mut t.vertices {
                v.position = (v.position - centre) / span;
            }
            let [a, b, c] = t.vertices.map(|v| v.position);
            visible |= (b - a).cross(c - a).length_squared() > 0.0;
        }
        if !visible {
            return Err("no usable triangles");
        }
        Ok(())
    }
}

pub(super) fn model_extension(name: &str) -> Result<String> {
    let ext = extension(name);
    if !matches!(ext.as_str(), "gltf" | "glb" | "obj") {
        return Err("expected a glTF, GLB or OBJ model");
    }
    Ok(ext)
}

pub(super) async fn load(files: &mut Resources<'_>, name: &str) -> Result<Arc<Mesh>> {
    let ext = model_extension(name)?;
    let bytes = files.read(name).await?;
    let mut mesh = if ext == "obj" {
        obj::load(files, &bytes).await?
    } else {
        gltf::load(files, &bytes, ext == "glb").await?
    };
    mesh.normalize()?;
    Ok(Arc::new(mesh))
}
