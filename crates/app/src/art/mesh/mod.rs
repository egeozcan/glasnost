//! Static, triangulated presentation geometry. File formats end here.
//! Positions are Y-up, +Z forward. Centre the footprint on the origin,
//! normalize the bounding box diagonal, and leave the feet at Y = 0.

mod gltf;
mod obj;
pub(super) mod rig;

use std::sync::Arc;

use glam::{Vec2, Vec3, Vec4};
use image::RgbaImage;

use super::resources::{Resources, Result, extension};
use super::{
    MAX_EXPANDED_KEY_VALUES_PACK, MAX_RIG_EXPANDED_TRIS, MAX_RIG_RETAINED_BYTES, RestPolicy,
};

const TRIANGLES: usize = 65_536;
pub(super) const TRIANGLE_LIMIT: &str = "model or pack triangle limit exceeded";
const MATERIALS: usize = 256;

/// Remaining storage allowance, shared by raw rigs and retained rest meshes.
/// A decoder or entry works on a copy until it has passed all validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RigDecodeBudget {
    pub(super) triangles: usize,
    pub(super) key_values: usize,
    pub(super) bytes: u64,
}

impl Default for RigDecodeBudget {
    fn default() -> Self {
        Self {
            triangles: MAX_RIG_EXPANDED_TRIS,
            key_values: MAX_EXPANDED_KEY_VALUES_PACK,
            bytes: MAX_RIG_RETAINED_BYTES,
        }
    }
}

impl RigDecodeBudget {
    fn reserve_triangles(&mut self, count: usize) -> Result<()> {
        self.triangles = self
            .triangles
            .checked_sub(count)
            .ok_or("rig triangle budget exceeded")?;
        Ok(())
    }

    fn reserve_array<T>(&mut self, count: usize) -> Result<()> {
        let bytes = (count as u64)
            .checked_mul(size_of::<T>() as u64)
            .ok_or("rig retained byte size overflow")?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or("rig retained byte budget exceeded")?;
        Ok(())
    }

    fn reserve_arc<T>(&mut self) -> Result<()> {
        // Include both reference counts and alignment before the payload.
        self.reserve_array::<u8>(size_of::<[usize; 2]>().next_multiple_of(align_of::<T>()))?;
        self.reserve_array::<T>(1)
    }

    /// Each body, turret and barrel produces its own Arc<Mesh> and two vectors.
    /// The textures themselves remain shared under the image pixel budget.
    /// Return the triangle count to debit when expansion actually starts.
    pub(super) fn reserve_rest(
        &mut self,
        policy: RestPolicy,
        parts: impl IntoIterator<Item = RestMeshSize>,
    ) -> Result<usize> {
        if policy == RestPolicy::Uncharged {
            return Ok(0);
        }
        let mut next = *self;
        let mut assembled = 0;
        for part in parts {
            assembled += part.triangles;
            if policy == RestPolicy::Animated && assembled > rig::MAX_ANIMATED_TRIANGLES {
                return Err("animated model exceeds 16384 triangle limit");
            }
            next.reserve_triangles(part.triangles)?;
            next.reserve_arc::<Mesh>()?;
            next.reserve_array::<Triangle>(part.triangles)?;
            next.reserve_array::<Material>(part.materials)?;
        }
        *self = next;
        Ok(assembled)
    }
}

/// Staging needs only these counts after validating a source file.
#[derive(Clone, Copy)]
pub(super) struct RestMeshSize {
    triangles: usize,
    materials: usize,
}

impl rig::RawRig {
    pub(super) fn rest_size(&self) -> RestMeshSize {
        RestMeshSize {
            triangles: self.total_triangles,
            materials: self.materials.len(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Vertex {
    pub position: Vec3,
    pub uv: Vec2,
    pub colour: Vec4,
}

#[derive(Clone, Debug)]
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
            return Err(TRIANGLE_LIMIT);
        }
        files.model_work.static_triangles = files
            .model_work
            .static_triangles
            .checked_sub(1)
            .ok_or("static triangle work budget exceeded")?;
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

    fn bounds(&self) -> Result<(Vec3, Vec3, f32, f32)> {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        let mut max_radius_sq = 0.0f32;
        let mut visible = false;
        for t in &self.triangles {
            for v in &t.vertices {
                min = min.min(v.position);
                max = max.max(v.position);
                max_radius_sq = max_radius_sq.max(v.position.length_squared());
            }
            let [a, b, c] = t.vertices.map(|v| v.position);
            visible |= (b - a).cross(c - a).length_squared() > 0.0;
        }
        let span = (max - min).length();
        let max_radius = max_radius_sq.sqrt();
        if !span.is_finite() || span <= 0.0 || !max_radius.is_finite() {
            return Err("empty geometry");
        }
        if !visible {
            return Err("no usable triangles");
        }
        Ok((min, max, span, max_radius))
    }
}

/// Validated, unnormalized mesh with its raw bounding extents.
#[derive(Debug)]
pub(super) struct RawMesh {
    mesh: Mesh,
    pub min: Vec3,
    pub max: Vec3,
    pub span: f32,
    pub max_radius: f32,
}

impl RawMesh {
    pub(super) fn rest_size(&self) -> RestMeshSize {
        RestMeshSize {
            triangles: self.mesh.triangles.len(),
            materials: self.mesh.materials.len(),
        }
    }

    /// Centre the footprint on `(0, 0)` with feet at `Y = 0` and scale by `inv_span`.
    pub(super) fn normalize_body(&self, centre: Vec3, inv_span: f32) -> Result<Arc<Mesh>> {
        self.transform(|p| (p - centre) * inv_span)
    }

    /// Scale a turret/barrel part around its own local pivot `(0, 0, 0)` by `inv_span`.
    pub(super) fn scale_part(&self, inv_span: f32) -> Result<Arc<Mesh>> {
        self.transform(|p| p * inv_span)
    }

    fn transform(&self, map: impl Fn(Vec3) -> Vec3) -> Result<Arc<Mesh>> {
        let mut triangles = self.mesh.triangles.clone();
        let mut visible = false;
        for t in &mut triangles {
            for v in &mut t.vertices {
                v.position = map(v.position);
            }
            let [a, b, c] = t.vertices.map(|v| v.position);
            visible |= (b - a).cross(c - a).length_squared() > 0.0;
        }
        if !visible {
            return Err("no usable triangles");
        }
        Ok(Arc::new(Mesh {
            triangles,
            materials: self.mesh.materials.clone(),
        }))
    }
}

pub(super) fn model_extension(name: &str) -> Result<String> {
    let ext = extension(name);
    if !matches!(ext.as_str(), "gltf" | "glb" | "obj") {
        return Err("expected a glTF, GLB or OBJ model");
    }
    Ok(ext)
}

pub(super) async fn load_raw(files: &mut Resources<'_>, name: &str) -> Result<Arc<RawMesh>> {
    let ext = model_extension(name)?;
    let bytes = files.read(name).await?;
    files.model_work.charge_source(bytes.len())?;
    let mesh = if ext == "obj" {
        obj::load(files, &bytes).await?
    } else {
        gltf::load(files, &bytes, ext == "glb").await?
    };
    let (min, max, span, max_radius) = mesh.bounds()?;
    Ok(Arc::new(RawMesh {
        mesh,
        min,
        max,
        span,
        max_radius,
    }))
}

pub(super) async fn load_rig(
    files: &mut Resources<'_>,
    name: &str,
    budget: &mut RigDecodeBudget,
) -> Result<Arc<rig::RawRig>> {
    let ext = model_extension(name)?;
    if !matches!(ext.as_str(), "gltf" | "glb") {
        return Err("expected a glTF or GLB animated rig");
    }
    let bytes = files.read(name).await?;
    files.model_work.charge_source(bytes.len())?;
    let rig = gltf::rig::load(files, &bytes, ext == "glb", *budget).await?;
    // These are the exact deltas from the decoder's private allowance.
    budget.triangles -= rig.total_triangles;
    budget.key_values -= rig.expanded_key_values;
    budget.bytes -= rig.retained_bytes;
    Ok(Arc::new(rig))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn load(files: &mut Resources<'_>, name: &str) -> Result<Arc<Mesh>> {
    let raw = load_raw(files, name).await?;
    let centre = raw.min + (raw.max - raw.min) * Vec3::new(0.5, 0.0, 0.5);
    raw.normalize_body(centre, 1.0 / raw.span)
}
