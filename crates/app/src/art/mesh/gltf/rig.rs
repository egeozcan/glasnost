//! glTF 2.0 skeletal and node-transform rig decoder.
//! Child module of `gltf` so it shares `super::buffer` and `super::material`
//! directly while keeping static `gltf::load` strictly isolated.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::super::rig::{
    AnimChannel, AnimClip, AnimPath, Interpolation, MAX_ANIMATED_TRIANGLES, MAX_ANIMATIONS,
    MAX_CHANNELS_PER_ANIM, MAX_CLIP_DURATION_SEC, MAX_COORD_ABS, MAX_JOINTS_PER_SKIN,
    MAX_KEYFRAMES_PER_SAMPLER, MAX_RIG_INSTANCES, MAX_SKINS, QUAT_NORM_TOL, RawRig, RigGeometry,
    RigInstance, RigNode, RigNodeTransform, RigSkin, RigVertex, SamplerData, SamplerValues,
};
use super::{Resources, Result, buffer, material};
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
    fn parse_transform(&self) -> Result<RigNodeTransform> {
        if let Some(m) = &self.matrix {
            if self.rotation.is_some() || self.scale.is_some() || self.translation.is_some() {
                return Err("node cannot specify both matrix and TRS");
            }
            let mat = Mat4::from_cols_array(m);
            if !mat.is_finite()
                || m[3].abs() > 1e-4
                || m[7].abs() > 1e-4
                || m[11].abs() > 1e-4
                || (m[15] - 1.0).abs() > 1e-4
            {
                return Err("invalid node matrix");
            }
            return Ok(RigNodeTransform::Matrix(mat));
        }
        let rotation_arr = self.rotation.unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let q = Vec4::from_array(rotation_arr);
        if !q.is_finite() || (q.length_squared() - 1.0).abs() > QUAT_NORM_TOL {
            return Err("invalid node rotation");
        }
        let translation = self.translation.map_or(Vec3::ZERO, Vec3::from_array);
        let scale = self.scale.map_or(Vec3::ONE, Vec3::from_array);
        if !translation.is_finite()
            || translation.abs().max_element() > MAX_COORD_ABS
            || !scale.is_finite()
            || scale.abs().max_element() > MAX_COORD_ABS
        {
            return Err("invalid node transform");
        }
        Ok(RigNodeTransform::Trs {
            translation,
            rotation: Quat::from_vec4(q).normalize(),
            scale,
        })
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
    joints_0: Option<usize>,
    #[serde(rename = "WEIGHTS_0")]
    weights_0: Option<usize>,
    #[serde(rename = "JOINTS_1")]
    joints_1: Option<IgnoredAny>,
    #[serde(rename = "WEIGHTS_1")]
    weights_1: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Primitive {
    mode: Option<u32>,
    material: Option<usize>,
    indices: Option<usize>,
    attributes: Attributes,
    targets: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct Geometry {
    primitives: Vec<Primitive>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Skin {
    joints: Vec<usize>,
    inverse_bind_matrices: Option<usize>,
}

#[derive(Deserialize)]
struct ChannelTarget {
    node: Option<usize>,
    path: String,
}

#[derive(Deserialize)]
struct Channel {
    sampler: usize,
    target: ChannelTarget,
}

#[derive(Deserialize)]
struct AnimSampler {
    input: usize,
    output: usize,
    interpolation: Option<String>,
}

#[derive(Deserialize)]
struct Animation {
    name: Option<String>,
    #[serde(default)]
    channels: Vec<Channel>,
    #[serde(default)]
    samplers: Vec<AnimSampler>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RigDocument {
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
    #[serde(default)]
    skins: Vec<Skin>,
    #[serde(default)]
    animations: Vec<Animation>,
}

impl RigDocument {
    fn roots(&self) -> Result<Vec<usize>> {
        if !self.scenes.is_empty() || self.scene.is_some() {
            return self
                .scenes
                .get(self.scene.unwrap_or(0))
                .map(|s| s.nodes.clone())
                .ok_or("unknown scene");
        }
        let mut root = vec![true; self.nodes.len()];
        for &child in self.nodes.iter().flat_map(|node| &node.children) {
            *root.get_mut(child).ok_or("unknown node")? = false;
        }
        Ok((0..root.len()).filter(|&i| root[i]).collect())
    }
}

fn decode_primitive(
    prim: &Primitive,
    materials: &[super::Material],
    arrays: &Arrays<'_>,
) -> Result<(RigGeometry, Option<u16>)> {
    let attr = &prim.attributes;
    if prim.mode.unwrap_or(4) != 4 || prim.targets.is_some() {
        return Err("expected TRIANGLES without morph targets");
    }
    if attr.joints_1.is_some() || attr.weights_1.is_some() {
        return Err("JOINTS_1 and WEIGHTS_1 are unsupported");
    }
    if attr.joints_0.is_some() != attr.weights_0.is_some() {
        return Err("incomplete skinning attributes");
    }
    let material = match prim.material {
        None => 0,
        Some(i) if i < materials.len() - 1 => i + 1,
        _ => return Err("unknown primitive material"),
    };
    let positions = arrays.rows(attr.position, Usage::Position)?;
    let uv = attr.uv.map(|i| arrays.rows(i, Usage::Uv)).transpose()?;
    let colours = attr
        .colour
        .map(|i| arrays.rows(i, Usage::Colour))
        .transpose()?;
    let indices_rows = prim
        .indices
        .map(|i| arrays.rows(i, Usage::Indices))
        .transpose()?;
    let joints_rows = attr
        .joints_0
        .map(|i| arrays.rows(i, Usage::Joints))
        .transpose()?;
    let weights_rows = attr
        .weights_0
        .map(|i| arrays.rows(i, Usage::Weights))
        .transpose()?;

    if uv.is_none() && materials[material].texture.is_some() {
        return Err("missing texture coordinates");
    }
    if uv.as_ref().is_some_and(|v| v.count != positions.count)
        || colours.as_ref().is_some_and(|v| v.count != positions.count)
        || joints_rows
            .as_ref()
            .is_some_and(|v| v.count != positions.count)
        || weights_rows
            .as_ref()
            .is_some_and(|v| v.count != positions.count)
    {
        return Err("inconsistent attribute lengths");
    }
    let count = indices_rows.as_ref().map_or(positions.count, |v| v.count);
    if count == 0 || !count.is_multiple_of(3) {
        return Err("incomplete triangle");
    }
    let tri_count = count / 3;
    if tri_count > MAX_ANIMATED_TRIANGLES {
        return Err("animated model exceeds 16384 triangle limit");
    }

    // Compact referenced vertices only so sparse vertex buffers do not bloat storage.
    let mut remap: BTreeMap<usize, u32> = BTreeMap::new();
    let mut vertices = Vec::new();
    let mut skinning = joints_rows.as_ref().map(|_| Vec::new());
    let mut max_raw_joint: Option<u16> = None;
    let mut indices = Vec::with_capacity(tri_count);

    for i in (0..count).step_by(3) {
        let mut tri = [0u32; 3];
        for (slot, dst) in tri.iter_mut().enumerate() {
            let at = indices_rows
                .as_ref()
                .map_or(i + slot, |idx| idx.index(i + slot));
            if at >= positions.count {
                return Err("index outside vertex array");
            }
            if let Some(&compact) = remap.get(&at) {
                *dst = compact;
                continue;
            }
            let position = positions.vector(at).truncate();
            let uv_v = uv
                .as_ref()
                .map_or(Vec2::ZERO, |v| v.vector(at).truncate().truncate());
            let colour = colours.as_ref().map_or(Vec4::ONE, |v| v.vector(at));
            if !position.is_finite()
                || position.abs().max_element() > 1e12
                || !uv_v.is_finite()
                || uv_v.abs().max_element() > 1e8
                || !colour.is_finite()
                || colour.min_element() < 0.0
                || colour.max_element() > 1.0
            {
                return Err("invalid vertex");
            }
            let compact = vertices.len() as u32;
            remap.insert(at, compact);
            vertices.push(RigVertex {
                position,
                uv: uv_v,
                colour,
            });
            if let (Some(jr), Some(wr), Some(skin_vec)) =
                (&joints_rows, &weights_rows, &mut skinning)
            {
                let mut j = jr.joints(at);
                let mut w = wr.weights(at);
                for &val in &w {
                    if !val.is_finite() || val < 0.0 || val > MAX_COORD_ABS {
                        return Err("invalid skin weights");
                    }
                }
                for &ji in &j {
                    max_raw_joint = Some(max_raw_joint.map_or(ji, |m| m.max(ji)));
                }
                let sum = w[0] + w[1] + w[2] + w[3];
                if !sum.is_finite() {
                    return Err("invalid skin weights");
                }
                if sum > 1e-6 {
                    let inv = 1.0 / sum;
                    for val in &mut w {
                        *val *= inv;
                    }
                } else {
                    j = [0, 0, 0, 0];
                    w = [1.0, 0.0, 0.0, 0.0];
                }
                skin_vec.push((j, w));
            }
            *dst = compact;
        }
        indices.push(tri);
    }

    Ok((
        RigGeometry {
            material,
            vertices,
            skinning,
            indices,
        },
        max_raw_joint,
    ))
}

fn decode_sampler(
    sampler: &AnimSampler,
    path: AnimPath,
    arrays: &Arrays<'_>,
) -> Result<(SamplerData, f32, usize)> {
    let interpolation = match sampler.interpolation.as_deref() {
        None | Some("LINEAR") => Interpolation::Linear,
        Some("STEP") => Interpolation::Step,
        Some("CUBICSPLINE") => Interpolation::CubicSpline,
        _ => return Err("unsupported animation interpolation"),
    };
    let input = arrays.rows(sampler.input, Usage::ScalarFloat)?;
    let count = input.count;
    if count > MAX_KEYFRAMES_PER_SAMPLER {
        return Err("animation sampler exceeds keyframe limit");
    }
    let min_keys = if interpolation == Interpolation::CubicSpline {
        2
    } else {
        1
    };
    if count < min_keys {
        return Err("insufficient animation keyframes");
    }
    let mut times = Vec::with_capacity(count);
    for i in 0..count {
        let t = input.scalar(i);
        if !t.is_finite() || !(0.0..=MAX_CLIP_DURATION_SEC).contains(&t) {
            return Err("invalid animation timestamp");
        }
        if i > 0 && t <= times[i - 1] {
            return Err("animation timestamps must be strictly increasing");
        }
        times.push(t);
    }
    let duration = *times.last().unwrap();
    let expected_out = if interpolation == Interpolation::CubicSpline {
        count * 3
    } else {
        count
    };

    let values = match path {
        AnimPath::Translation | AnimPath::Scale => {
            let out = arrays.rows(sampler.output, Usage::Vec3Float)?;
            if out.count != expected_out {
                return Err("animation output count mismatch");
            }
            let mut vecs = Vec::with_capacity(expected_out);
            for i in 0..expected_out {
                let v = out.vec3(i);
                if !v.is_finite() || v.abs().max_element() > MAX_COORD_ABS {
                    return Err("invalid animation output value");
                }
                vecs.push(v);
            }
            SamplerValues::Vec3(vecs)
        }
        AnimPath::Rotation => {
            let out = arrays.rows(sampler.output, Usage::Vec4Float)?;
            if out.count != expected_out {
                return Err("animation output count mismatch");
            }
            let mut vecs = Vec::with_capacity(expected_out);
            for i in 0..expected_out {
                let v = out.vec4(i);
                if !v.is_finite() || v.abs().max_element() > MAX_COORD_ABS {
                    return Err("invalid animation rotation value");
                }
                let is_value_entry = match interpolation {
                    Interpolation::Step | Interpolation::Linear => true,
                    Interpolation::CubicSpline => i % 3 == 1,
                };
                if is_value_entry && (v.length_squared() - 1.0).abs() > QUAT_NORM_TOL {
                    return Err("non-unit animation rotation keyframe");
                }
                vecs.push(v);
            }
            SamplerValues::Vec4(vecs)
        }
    };

    Ok((
        SamplerData {
            interpolation,
            times,
            values,
        },
        duration,
        expected_out,
    ))
}

fn estimate_rig_bytes(
    nodes: &[RigNode],
    geometries: &[RigGeometry],
    instances: &[RigInstance],
    skins: &[RigSkin],
    samplers: &[SamplerData],
    clips: &[AnimClip],
) -> Result<u64> {
    let mut total: u64 = 0;
    let mut add = |bytes: usize| -> Result<()> {
        total = total
            .checked_add(bytes as u64)
            .ok_or("rig retained byte size overflow")?;
        Ok(())
    };
    add(nodes.len().saturating_mul(size_of::<RigNode>()))?;
    add(instances.len().saturating_mul(size_of::<RigInstance>()))?;
    for g in geometries {
        add(g.vertices.len().saturating_mul(size_of::<RigVertex>()))?;
        if let Some(s) = &g.skinning {
            add(s.len().saturating_mul(size_of::<([u16; 4], [f32; 4])>()))?;
        }
        add(g.indices.len().saturating_mul(size_of::<[u32; 3]>()))?;
    }
    for s in skins {
        add(s.joints.len().saturating_mul(size_of::<usize>()))?;
        add(s.inv_bind.len().saturating_mul(size_of::<Mat4>()))?;
    }
    for s in samplers {
        add(s.times.len().saturating_mul(size_of::<f32>()))?;
        match &s.values {
            SamplerValues::Vec3(v) => add(v.len().saturating_mul(size_of::<Vec3>()))?,
            SamplerValues::Vec4(v) => add(v.len().saturating_mul(size_of::<Vec4>()))?,
        }
    }
    for c in clips {
        add(c.channels.len().saturating_mul(size_of::<AnimChannel>()))?;
        if let Some(name) = &c.name {
            add(name.len())?;
        }
    }
    Ok(total)
}

pub(in crate::art::mesh) async fn load(
    files: &mut Resources<'_>,
    bytes: &[u8],
    binary: bool,
) -> Result<RawRig> {
    let (json, bin) = if binary {
        buffer::glb(bytes)?
    } else {
        (bytes, None)
    };
    if json
        .iter()
        .filter(|b| matches!(b, b',' | b'[' | b'{'))
        .count()
        > 100_000
    {
        return Err("glTF document too complex");
    }
    let doc: RigDocument = serde_json::from_slice(json).map_err(|_| "invalid glTF document")?;
    if doc.asset.version != "2.0"
        || doc.asset.min_version.as_deref().is_some_and(|v| v != "2.0")
        || !doc.extensions_required.is_empty()
    {
        return Err("expected glTF 2.0 without required extensions");
    }
    if doc.nodes.len() > 4096 || doc.images.len() > 256 || doc.buffers.len() > 256 {
        return Err("glTF resource limit exceeded");
    }
    if doc.skins.len() > MAX_SKINS {
        return Err("too many skins");
    }
    if doc.animations.len() > MAX_ANIMATIONS {
        return Err("too many animations");
    }

    let buffers = buffer::read(files, &doc.buffers, bin).await?;
    let mut arrays = Arrays {
        sources: &doc.buffers,
        buffers: &buffers,
        views: &doc.buffer_views,
        accessors: &doc.accessors,
        embedded: Default::default(),
    };

    let mut materials = Vec::new();
    material::load_into(
        &mut materials,
        &doc.materials,
        &doc.textures,
        &doc.images,
        &doc.samplers,
        files,
        &mut arrays,
    )
    .await?;

    // Build topological scene forest (`parent < child`).
    let mut stack = Vec::new();
    let mut visited = vec![false; doc.nodes.len()];
    let mut node_map: Vec<Option<usize>> = vec![None; doc.nodes.len()];
    let mut rig_nodes: Vec<RigNode> = Vec::new();
    let mut raw_order: Vec<usize> = Vec::new();

    for root in doc.roots()?.into_iter().rev() {
        let seen = visited.get_mut(root).ok_or("unknown node")?;
        if *seen {
            return Err("cyclic or repeated node");
        }
        *seen = true;
        stack.push((root, None::<usize>, 1usize));
    }

    while let Some((raw_id, parent_dense, depth)) = stack.pop() {
        if depth > 64 {
            return Err("excessive node depth");
        }
        let node = &doc.nodes[raw_id];
        let transform = node.parse_transform()?;
        let dense_id = rig_nodes.len();
        node_map[raw_id] = Some(dense_id);
        rig_nodes.push(RigNode {
            parent: parent_dense,
            transform,
        });
        raw_order.push(raw_id);
        for &child in node.children.iter().rev() {
            let seen = visited.get_mut(child).ok_or("unknown node")?;
            if *seen {
                return Err("cyclic or repeated node");
            }
            *seen = true;
            stack.push((child, Some(dense_id), depth + 1));
        }
    }
    if doc.scenes.is_empty() && visited.contains(&false) {
        return Err("cyclic node graph");
    }

    // Validate skins (1..=64 unique valid scene joints, finite affine inverseBindMatrices).
    let mut skins = Vec::with_capacity(doc.skins.len());
    for skin in &doc.skins {
        if skin.joints.is_empty() || skin.joints.len() > MAX_JOINTS_PER_SKIN {
            return Err("invalid skin joint count");
        }
        let mut seen_joints = BTreeSet::new();
        let mut joints = Vec::with_capacity(skin.joints.len());
        for &raw_joint in &skin.joints {
            let Some(&Some(dense_joint)) = node_map.get(raw_joint) else {
                return Err("skin joint outside active scene");
            };
            if !seen_joints.insert(dense_joint) {
                return Err("duplicate skin joint");
            }
            joints.push(dense_joint);
        }
        let inv_bind = if let Some(acc_id) = skin.inverse_bind_matrices {
            let rows = arrays.rows(acc_id, Usage::Mat4Float)?;
            if rows.count < joints.len() {
                return Err("inverseBindMatrices shorter than joints");
            }
            let mut mats = Vec::with_capacity(joints.len());
            for i in 0..joints.len() {
                let m = rows.mat4(i);
                if !m.is_finite()
                    || m.x_axis.w.abs() > 1e-4
                    || m.y_axis.w.abs() > 1e-4
                    || m.z_axis.w.abs() > 1e-4
                    || (m.w_axis.w - 1.0).abs() > 1e-4
                {
                    return Err("invalid inverse bind matrix");
                }
                mats.push(m);
            }
            mats
        } else {
            vec![Mat4::IDENTITY; joints.len()]
        };
        skins.push(RigSkin { joints, inv_bind });
    }

    // Decode primitives once per (mesh_idx, prim_idx) and instantiate across scene nodes.
    let mut geometries: Vec<RigGeometry> = Vec::new();
    let mut geom_max_joint: Vec<Option<u16>> = Vec::new();
    let mut decoded_meshes: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut instances: Vec<RigInstance> = Vec::new();
    let mut total_triangles: usize = 0;

    for (dense_id, &raw_id) in raw_order.iter().enumerate() {
        let node = &doc.nodes[raw_id];
        if let Some(skin_idx) = node.skin
            && skin_idx >= skins.len()
        {
            return Err("unknown skin");
        }
        let Some(mesh_idx) = node.mesh else {
            continue;
        };
        let geom_indices = if let Some(existing) = decoded_meshes.get(&mesh_idx) {
            existing.clone()
        } else {
            let mesh_def = doc.meshes.get(mesh_idx).ok_or("unknown mesh")?;
            if mesh_def.primitives.is_empty() {
                return Err("empty mesh");
            }
            let mut list = Vec::with_capacity(mesh_def.primitives.len());
            for prim in &mesh_def.primitives {
                let (geom, max_j) = decode_primitive(prim, &materials, &arrays)?;
                let g_idx = geometries.len();
                geometries.push(geom);
                geom_max_joint.push(max_j);
                list.push(g_idx);
            }
            decoded_meshes.insert(mesh_idx, list.clone());
            list
        };
        if instances.len().saturating_add(geom_indices.len()) > MAX_RIG_INSTANCES {
            return Err("too many rig instances");
        }
        for geom_idx in geom_indices {
            if let Some(skin_idx) = node.skin {
                if geometries[geom_idx].skinning.is_none() {
                    return Err("skinned mesh missing JOINTS_0/WEIGHTS_0");
                }
                if let Some(max_j) = geom_max_joint[geom_idx]
                    && usize::from(max_j) >= skins[skin_idx].joints.len()
                {
                    return Err("joint index out of skin bounds");
                }
            }
            total_triangles = total_triangles
                .checked_add(geometries[geom_idx].indices.len())
                .ok_or("animated model exceeds 16384 triangle limit")?;
            if total_triangles > MAX_ANIMATED_TRIANGLES {
                return Err("animated model exceeds 16384 triangle limit");
            }
            instances.push(RigInstance {
                node: dense_id,
                skin: node.skin,
                geom_idx,
            });
        }
    }
    if instances.is_empty() || total_triangles == 0 {
        return Err("empty geometry");
    }

    // Decode animations, storing each sampler once in `samplers`.
    let mut samplers: Vec<SamplerData> = Vec::new();
    let mut clips: Vec<AnimClip> = Vec::with_capacity(doc.animations.len());
    let mut expanded_key_values: usize = 0;

    for anim in &doc.animations {
        if anim.channels.len() > MAX_CHANNELS_PER_ANIM
            || anim.samplers.len() > MAX_CHANNELS_PER_ANIM
        {
            return Err("too many animation channels");
        }
        let mut seen_targets: BTreeSet<(usize, AnimPath)> = BTreeSet::new();
        let mut local_sampler_map: BTreeMap<(usize, bool), (usize, f32)> = BTreeMap::new();
        let mut channels = Vec::with_capacity(anim.channels.len());
        let mut duration: f32 = 0.0;

        for ch in &anim.channels {
            let path = match ch.target.path.as_str() {
                "translation" => AnimPath::Translation,
                "rotation" => AnimPath::Rotation,
                "scale" => AnimPath::Scale,
                "weights" => return Err("morph target weight animations are unsupported"),
                _ => return Err("unsupported animation channel path"),
            };
            let raw_node = ch.target.node.ok_or("missing animation target node")?;
            let Some(&Some(dense_node)) = node_map.get(raw_node) else {
                return Err("animation targets node outside scene");
            };
            if matches!(rig_nodes[dense_node].transform, RigNodeTransform::Matrix(_)) {
                return Err("cannot animate matrix node");
            }
            if !seen_targets.insert((dense_node, path)) {
                return Err("duplicate animation channel target");
            }
            let is_quat = path == AnimPath::Rotation;
            let (global_sampler, sampler_dur) =
                if let Some(&cached) = local_sampler_map.get(&(ch.sampler, is_quat)) {
                    cached
                } else {
                    let raw_sampler = anim
                        .samplers
                        .get(ch.sampler)
                        .ok_or("unknown animation sampler")?;
                    let (data, dur, key_vals) = decode_sampler(raw_sampler, path, &arrays)?;
                    expanded_key_values = expanded_key_values
                        .checked_add(key_vals)
                        .ok_or("animation keyframe budget overflow")?;
                    let g_idx = samplers.len();
                    samplers.push(data);
                    local_sampler_map.insert((ch.sampler, is_quat), (g_idx, dur));
                    (g_idx, dur)
                };
            duration = duration.max(sampler_dur);
            channels.push(AnimChannel {
                node: dense_node,
                path,
                sampler: global_sampler,
            });
        }
        clips.push(AnimClip {
            name: anim.name.clone(),
            duration,
            channels,
        });
    }

    let retained_bytes = estimate_rig_bytes(
        &rig_nodes,
        &geometries,
        &instances,
        &skins,
        &samplers,
        &clips,
    )?;

    let mut rig = RawRig {
        materials,
        nodes: rig_nodes,
        geometries,
        instances,
        skins,
        samplers,
        clips,
        total_triangles,
        retained_bytes,
        expanded_key_values,
        rest_min: Vec3::ZERO,
        rest_max: Vec3::ZERO,
        rest_span: 0.0,
    };
    let (rest_min, rest_max, rest_span) = rig.evaluate_raw_rest_bounds()?;
    rig.rest_min = rest_min;
    rig.rest_max = rest_max;
    rig.rest_span = rest_span;
    Ok(rig)
}
