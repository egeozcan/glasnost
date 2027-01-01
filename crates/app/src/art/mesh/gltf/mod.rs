//! Static glTF 2.0 subset. See the Khronos specification, sections 3.6
//! (binary storage), 3.7 (geometry), 3.9 (materials) and 4 (GLB).
//! Walk the selected scene iteratively. Never load a URL or run animations.

mod buffer;
mod material;
pub(super) mod rig;

use glam::{Mat4, Quat};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::*;
use buffer::{Arrays, Usage};

#[derive(Deserialize)]
struct Asset {
    version: String,
    #[serde(rename = "minVersion")]
    min_version: Option<String>,
}

#[derive(Deserialize)]
struct Scene {
    #[serde(default)]
    nodes: Vec<usize>,
}

#[derive(Deserialize)]
struct Node {
    mesh: Option<usize>,
    #[serde(default)]
    children: Vec<usize>,
    matrix: Option<[f32; 16]>,
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
    translation: Option<[f32; 3]>,
    skin: Option<usize>,
}

impl Node {
    fn transform(&self) -> Result<Mat4> {
        if self.skin.is_some() {
            return Err("skinned meshes are unsupported");
        }
        if let Some(m) = &self.matrix {
            if self.rotation.is_some()
                || self.scale.is_some()
                || self.translation.is_some()
                || [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.]
            {
                return Err("invalid node matrix");
            }
            return Ok(Mat4::from_cols_array(m));
        }
        let rotation = self.rotation.map_or(Quat::IDENTITY, Quat::from_array);
        if !rotation.is_finite() || (rotation.length_squared() - 1.0).abs() > 0.001 {
            return Err("invalid node rotation");
        }
        Ok(Mat4::from_scale_rotation_translation(
            self.scale.map_or(Vec3::ONE, Vec3::from_array),
            rotation.normalize(),
            self.translation.map_or(Vec3::ZERO, Vec3::from_array),
        ))
    }
}

#[derive(Deserialize)]
struct Attributes {
    #[serde(rename = "POSITION")]
    position: usize,
    #[serde(rename = "TEXCOORD_0")]
    uv: Option<usize>,
    #[serde(rename = "COLOR_0")]
    colour: Option<usize>,
    #[serde(rename = "JOINTS_0")]
    joints: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Primitive {
    mode: Option<u32>,
    material: Option<usize>,
    indices: Option<usize>,
    attributes: Attributes,
    targets: Option<IgnoredAny>,
}

impl Primitive {
    fn append(
        &self,
        files: &mut Resources<'_>,
        mesh: &mut Mesh,
        arrays: &Arrays<'_>,
        transform: Mat4,
    ) -> Result<()> {
        let attr = &self.attributes;
        if self.mode.unwrap_or(4) != 4 || self.targets.is_some() || attr.joints.is_some() {
            return Err("expected static TRIANGLES");
        }
        let material = match self.material {
            None => 0,
            Some(i) if i < mesh.materials.len() - 1 => i + 1,
            _ => return Err("unknown primitive material"),
        };
        let positions = arrays.rows(attr.position, Usage::Position)?;
        let uv = attr.uv.map(|i| arrays.rows(i, Usage::Uv)).transpose()?;
        let colours = attr
            .colour
            .map(|i| arrays.rows(i, Usage::Colour))
            .transpose()?;
        let indices = self
            .indices
            .map(|i| arrays.rows(i, Usage::Indices))
            .transpose()?;
        if uv.is_none() && mesh.materials[material].texture.is_some() {
            return Err("missing texture coordinates");
        }
        if uv.as_ref().is_some_and(|v| v.count != positions.count)
            || colours.as_ref().is_some_and(|v| v.count != positions.count)
        {
            return Err("inconsistent attribute lengths");
        }
        let count = indices.as_ref().map_or(positions.count, |v| v.count);
        if !count.is_multiple_of(3) {
            return Err("incomplete triangle");
        }
        let vertex = |row| {
            let at = indices.as_ref().map_or(row, |idx| idx.index(row));
            if at >= positions.count {
                return Err("index outside vertex array");
            }
            Ok(Vertex {
                position: transform.transform_point3(positions.vector(at).truncate()),
                uv: uv
                    .as_ref()
                    .map_or(Vec2::ZERO, |v| v.vector(at).truncate().truncate()),
                colour: colours.as_ref().map_or(Vec4::ONE, |v| v.vector(at)),
            })
        };
        for i in (0..count).step_by(3) {
            mesh.push(
                files,
                [vertex(i)?, vertex(i + 1)?, vertex(i + 2)?],
                material,
            )?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Geometry {
    primitives: Vec<Primitive>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    asset: Asset,
    #[serde(default)]
    extensions_required: Vec<String>,
    scene: Option<usize>,
    #[serde(default)]
    scenes: Vec<Scene>,
    nodes: Vec<Node>,
    meshes: Vec<Geometry>,
    buffers: Vec<buffer::Buffer>,
    buffer_views: Vec<buffer::View>,
    accessors: Vec<buffer::Accessor>,
    #[serde(default)]
    materials: Vec<material::Surface>,
    #[serde(default)]
    textures: Vec<material::Map>,
    #[serde(default)]
    images: Vec<material::Image>,
    #[serde(default)]
    samplers: Vec<material::Sampler>,
}

impl Document {
    fn roots(&self) -> Result<Vec<usize>> {
        if !self.scenes.is_empty() || self.scene.is_some() {
            return self
                .scenes
                .get(self.scene.unwrap_or(0))
                .map(|s| s.nodes.clone())
                .ok_or("unknown scene");
        }
        // A scene is optional. With none, draw the forest of root nodes.
        let mut root = vec![true; self.nodes.len()];
        for &child in self.nodes.iter().flat_map(|node| &node.children) {
            *root.get_mut(child).ok_or("unknown node")? = false;
        }
        Ok((0..root.len()).filter(|&i| root[i]).collect())
    }

    fn geometry(
        &self,
        files: &mut Resources<'_>,
        mesh: &mut Mesh,
        arrays: &Arrays<'_>,
    ) -> Result<()> {
        let mut stack = Vec::new();
        let mut visited = vec![false; self.nodes.len()];
        let mut visit = |id: usize| {
            let seen = visited.get_mut(id).ok_or("unknown node")?;
            if *seen {
                return Err("cyclic or repeated node");
            }
            *seen = true;
            Ok(())
        };
        for root in self.roots()?.into_iter().rev() {
            visit(root)?;
            stack.push((root, Mat4::IDENTITY, 1));
        }
        while let Some((id, parent, depth)) = stack.pop() {
            if depth > 64 {
                return Err("excessive node depth");
            }
            let node = &self.nodes[id];
            let matrix = parent * node.transform()?;
            if !matrix.is_finite() {
                return Err("invalid node transform");
            }
            if let Some(i) = node.mesh {
                let geometry = self.meshes.get(i).ok_or("unknown mesh")?;
                if geometry.primitives.is_empty() {
                    return Err("empty mesh");
                }
                for primitive in &geometry.primitives {
                    primitive.append(files, mesh, arrays, matrix)?;
                }
            }
            for &child in node.children.iter().rev() {
                visit(child)?;
                stack.push((child, matrix, depth + 1));
            }
        }
        if self.scenes.is_empty() && visited.contains(&false) {
            return Err("cyclic node graph");
        }
        Ok(())
    }
}

pub(super) async fn load(files: &mut Resources<'_>, bytes: &[u8], binary: bool) -> Result<Mesh> {
    let (json, bin) = if binary {
        buffer::glb(bytes)?
    } else {
        (bytes, None)
    };
    // Bound structural expansion before serde allocates records. Embedded
    // base64 payloads have none of these punctuation marks.
    if json
        .iter()
        .filter(|b| matches!(b, b',' | b'[' | b'{'))
        .count()
        > 100_000
    {
        return Err("glTF document too complex");
    }
    let doc: Document = serde_json::from_slice(json).map_err(|_| "invalid glTF document")?;
    if doc.asset.version != "2.0"
        || doc.asset.min_version.as_deref().is_some_and(|v| v != "2.0")
        || !doc.extensions_required.is_empty()
    {
        return Err("expected glTF 2.0 without required extensions");
    }
    if doc.nodes.len() > 4096 || doc.images.len() > 256 || doc.buffers.len() > 256 {
        return Err("glTF resource limit exceeded");
    }
    let buffers = buffer::read(files, &doc.buffers, bin).await?;
    let mut arrays = Arrays {
        sources: &doc.buffers,
        buffers: &buffers,
        views: &doc.buffer_views,
        accessors: &doc.accessors,
        embedded: Default::default(),
    };
    let mut mesh = Mesh::default();
    material::load(&mut mesh, &doc, files, &mut arrays).await?;
    doc.geometry(files, &mut mesh, &arrays)?;
    Ok(mesh)
}
