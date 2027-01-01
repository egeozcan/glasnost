//! glTF 2.0 skeletal and node-transform rig decoder.
//! Child module of `gltf` so it shares `super::buffer` and `super::material`
//! directly while keeping static `gltf::load` strictly isolated.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::super::rig::{
    AnimChannel, AnimClip, AnimPath, Interpolation, MAX_ANIMATED_TRIANGLES, MAX_ANIMATIONS,
    MAX_CHANNELS_PER_ANIM, MAX_CLIP_DURATION_SEC, MAX_COORD_ABS, MAX_JOINTS_PER_SKIN,
    MAX_KEYFRAMES_PER_SAMPLER, MAX_RIG_INSTANCES, MAX_SKINS, QUAT_NORM_TOL, RawRig, RigGeometry,
    RigInstance, RigNode, RigNodeTransform, RigSkin, RigVertex, SamplerData, SamplerValues,
};
use super::{Resources, Result, RigDecodeBudget, buffer, material};
use buffer::{Arrays, Rows, Usage};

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

/// Only borrowed views go in the plan. No vertex or index arrays are expanded
/// until all active mesh instances and animation samplers fit.
struct PrimitivePlan<'a> {
    prim: &'a Primitive,
    positions: Rows<'a>,
    indices: Option<Rows<'a>>,
}

impl PrimitivePlan<'_> {
    fn count(&self) -> usize {
        self.indices
            .as_ref()
            .map_or(self.positions.count, |v| v.count)
    }

    fn vertex_capacity(&self) -> usize {
        // A sparse indexed primitive cannot reference more than one vertex per index.
        self.count().min(self.positions.count)
    }
}

struct GeometryPlan<'a> {
    ranges: BTreeMap<usize, Range<usize>>,
    primitives: Vec<PrimitivePlan<'a>>,
    instance_count: usize,
}

fn plan_geometry<'a>(
    doc: &'a RigDocument,
    raw_order: &[(usize, Option<usize>)],
    arrays: &'a Arrays<'_>,
    budget: &mut RigDecodeBudget,
) -> Result<GeometryPlan<'a>> {
    // Count the entire active scene before constructing any primitive list.
    let mut uses = BTreeMap::<usize, usize>::new();
    let mut instance_count = 0;
    for &(raw_id, _) in raw_order {
        let node = &doc.nodes[raw_id];
        if node.skin.is_some_and(|i| i >= doc.skins.len()) {
            return Err("unknown skin");
        }
        let Some(mesh_idx) = node.mesh else { continue };
        let mesh = doc.meshes.get(mesh_idx).ok_or("unknown mesh")?;
        let n = mesh.primitives.len();
        if n == 0 {
            return Err("empty mesh");
        }
        if n > MAX_RIG_INSTANCES - instance_count {
            return Err("too many rig instances");
        }
        instance_count += n;
        *uses.entry(mesh_idx).or_default() += 1;
    }
    if instance_count == 0 {
        return Err("empty geometry");
    }
    budget.reserve_array::<RigInstance>(instance_count)?;

    let mut model_remaining = MAX_ANIMATED_TRIANGLES;
    let mut ranges = BTreeMap::new();
    let mut primitives = Vec::new();
    for (mesh_idx, copies) in uses {
        let start = primitives.len();
        for prim in &doc.meshes[mesh_idx].primitives {
            let positions = arrays.rows(prim.attributes.position, Usage::Position)?;
            let indices = prim
                .indices
                .map(|id| arrays.rows(id, Usage::Indices))
                .transpose()?;
            let data = PrimitivePlan {
                prim,
                positions,
                indices,
            };
            if !data.count().is_multiple_of(3) {
                return Err("incomplete triangle");
            }
            // One raw allocation, but every instance expands in the pose.
            let triangles = data.count() / 3;
            let expanded = triangles
                .checked_mul(copies)
                .ok_or("rig triangle budget exceeded")?;
            model_remaining = model_remaining
                .checked_sub(expanded)
                .ok_or("animated model exceeds 16384 triangle limit")?;
            budget.reserve_triangles(expanded)?;
            budget.reserve_array::<RigGeometry>(1)?;
            budget.reserve_array::<[u32; 3]>(triangles)?;
            budget.reserve_array::<RigVertex>(data.vertex_capacity())?;
            if prim.attributes.joints_0.is_some() {
                budget.reserve_array::<([u16; 4], [f32; 4])>(data.vertex_capacity())?;
            }
            primitives.push(data);
        }
        ranges.insert(mesh_idx, start..primitives.len());
    }
    Ok(GeometryPlan {
        ranges,
        primitives,
        instance_count,
    })
}

#[cfg(test)]
#[derive(Default)]
struct DecodeStats {
    primitives: usize,
    samplers: usize,
    payload_bytes: usize,
}

#[cfg(test)]
thread_local! {
    static DECODE_STATS: std::cell::RefCell<DecodeStats> = std::cell::RefCell::default();
}

fn payload_vec<T>(count: usize) -> Vec<T> {
    let values = Vec::with_capacity(count);
    #[cfg(test)]
    DECODE_STATS.with_borrow_mut(|stats| stats.payload_bytes += values.capacity() * size_of::<T>());
    values
}

fn decode_primitive(
    plan: PrimitivePlan<'_>,
    materials: &[super::Material],
    arrays: &Arrays<'_>,
) -> Result<(RigGeometry, Option<u16>)> {
    #[cfg(test)]
    DECODE_STATS.with_borrow_mut(|stats| stats.primitives += 1);
    let count = plan.count();
    let capacity = plan.vertex_capacity();
    let PrimitivePlan {
        prim,
        positions,
        indices: indices_rows,
    } = plan;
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
    let uv = attr.uv.map(|i| arrays.rows(i, Usage::Uv)).transpose()?;
    let colours = attr
        .colour
        .map(|i| arrays.rows(i, Usage::Colour))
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
    // Compact referenced vertices only so sparse vertex buffers do not bloat storage.
    let mut remap: BTreeMap<usize, u32> = BTreeMap::new();
    let mut vertices = payload_vec(capacity);
    let mut skinning = joints_rows.as_ref().map(|_| payload_vec(capacity));
    let mut max_raw_joint: Option<u16> = None;
    let mut indices = payload_vec(count / 3);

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

struct SamplerPlan<'a> {
    interpolation: Interpolation,
    path: AnimPath,
    input: Rows<'a>,
    output: Rows<'a>,
}

fn plan_sampler<'a>(
    sampler: &AnimSampler,
    path: AnimPath,
    arrays: &'a Arrays<'_>,
    budget: &mut RigDecodeBudget,
) -> Result<SamplerPlan<'a>> {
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
    // The per-sampler key limit above also bounds this multiplication.
    let values = if interpolation == Interpolation::CubicSpline {
        count * 3
    } else {
        count
    };
    let usage = match path {
        AnimPath::Translation | AnimPath::Scale => Usage::Vec3Float,
        AnimPath::Rotation => Usage::Vec4Float,
    };
    let output = arrays.rows(sampler.output, usage)?;
    if output.count != values {
        return Err("animation output count mismatch");
    }
    budget.key_values = budget
        .key_values
        .checked_sub(values)
        .ok_or("rig keyframe budget exceeded")?;
    budget.reserve_array::<SamplerData>(1)?;
    budget.reserve_array::<f32>(count)?;
    match path {
        AnimPath::Translation | AnimPath::Scale => budget.reserve_array::<Vec3>(values)?,
        AnimPath::Rotation => budget.reserve_array::<Vec4>(values)?,
    }
    Ok(SamplerPlan {
        interpolation,
        path,
        input,
        output,
    })
}

fn decode_sampler(plan: SamplerPlan<'_>) -> Result<SamplerData> {
    #[cfg(test)]
    DECODE_STATS.with_borrow_mut(|stats| stats.samplers += 1);
    let SamplerPlan {
        interpolation,
        path,
        input,
        output: out,
    } = plan;
    let count = input.count;
    let mut times = payload_vec(count);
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
    let values = match path {
        AnimPath::Translation | AnimPath::Scale => {
            let mut vecs = payload_vec(out.count);
            for i in 0..out.count {
                let v = out.vec3(i);
                if !v.is_finite() || v.abs().max_element() > MAX_COORD_ABS {
                    return Err("invalid animation output value");
                }
                vecs.push(v);
            }
            SamplerValues::Vec3(vecs)
        }
        AnimPath::Rotation => {
            let mut vecs = payload_vec(out.count);
            for i in 0..out.count {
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

    Ok(SamplerData {
        interpolation,
        times,
        values,
    })
}

pub(in crate::art::mesh) async fn load(
    files: &mut Resources<'_>,
    bytes: &[u8],
    binary: bool,
    allowance: RigDecodeBudget,
) -> Result<RawRig> {
    let mut budget = allowance;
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

    if doc.materials.len() >= super::MATERIALS {
        return Err("too many materials");
    }
    budget.reserve_arc::<RawRig>()?;
    budget.reserve_array::<super::Material>(doc.materials.len() + 1)?;
    let mut materials = Vec::with_capacity(doc.materials.len() + 1);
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
    let mut raw_order = Vec::new();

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
        let dense_id = raw_order.len();
        node_map[raw_id] = Some(dense_id);
        raw_order.push((raw_id, parent_dense));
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

    budget.reserve_array::<RigNode>(raw_order.len())?;
    let geometry = plan_geometry(&doc, &raw_order, &arrays, &mut budget)?;
    let mut rig_nodes = Vec::with_capacity(raw_order.len());
    for &(raw_id, parent) in &raw_order {
        rig_nodes.push(RigNode {
            parent,
            transform: doc.nodes[raw_id].parse_transform()?,
        });
    }

    // Validate skins (1..=64 unique valid scene joints, finite affine inverseBindMatrices).
    budget.reserve_array::<RigSkin>(doc.skins.len())?;
    let mut skins = Vec::with_capacity(doc.skins.len());
    for skin in &doc.skins {
        if skin.joints.is_empty() || skin.joints.len() > MAX_JOINTS_PER_SKIN {
            return Err("invalid skin joint count");
        }
        budget.reserve_array::<usize>(skin.joints.len())?;
        budget.reserve_array::<Mat4>(skin.joints.len())?;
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

    // A sampler shared by compatible channels is retained and charged only once.
    budget.reserve_array::<AnimClip>(doc.animations.len())?;
    let mut sampler_plans = Vec::new();
    let mut clips = Vec::with_capacity(doc.animations.len());
    for anim in &doc.animations {
        if anim.channels.len() > MAX_CHANNELS_PER_ANIM
            || anim.samplers.len() > MAX_CHANNELS_PER_ANIM
        {
            return Err("too many animation channels");
        }
        budget.reserve_array::<AnimChannel>(anim.channels.len())?;
        if let Some(name) = &anim.name {
            budget.reserve_array::<u8>(name.len())?;
        }
        let mut seen_targets: BTreeSet<(usize, AnimPath)> = BTreeSet::new();
        let mut local_sampler_map = BTreeMap::new();
        let mut channels = Vec::with_capacity(anim.channels.len());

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
            let global_sampler =
                if let Some(&cached) = local_sampler_map.get(&(ch.sampler, is_quat)) {
                    cached
                } else {
                    let raw_sampler = anim
                        .samplers
                        .get(ch.sampler)
                        .ok_or("unknown animation sampler")?;
                    let g_idx = sampler_plans.len();
                    sampler_plans.push(plan_sampler(raw_sampler, path, &arrays, &mut budget)?);
                    local_sampler_map.insert((ch.sampler, is_quat), g_idx);
                    g_idx
                };
            channels.push(AnimChannel {
                node: dense_node,
                path,
                sampler: global_sampler,
            });
        }
        clips.push(AnimClip {
            name: anim.name.clone(),
            duration: 0.0,
            channels,
        });
    }

    // Planning alone does not spend expansion work. Once decoding starts,
    // a bad primitive, sampler or rest bound cannot refund the planned work.
    files.model_work.charge_rig(
        allowance.triangles - budget.triangles,
        allowance.key_values - budget.key_values,
    )?;
    // The full expansion fits. Every retained vector uses its reserved capacity.
    let mut geometries = Vec::with_capacity(geometry.primitives.len());
    let mut geom_max_joint = Vec::with_capacity(geometry.primitives.len());
    for primitive in geometry.primitives {
        let (geom, max_j) = decode_primitive(primitive, &materials, &arrays)?;
        geometries.push(geom);
        geom_max_joint.push(max_j);
    }
    let mut instances = Vec::with_capacity(geometry.instance_count);
    for (dense_id, &(raw_id, _)) in raw_order.iter().enumerate() {
        let node = &doc.nodes[raw_id];
        let Some(mesh_idx) = node.mesh else { continue };
        for geom_idx in geometry.ranges[&mesh_idx].clone() {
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
            instances.push(RigInstance {
                node: dense_id,
                skin: node.skin,
                geom_idx,
            });
        }
    }
    let mut samplers = Vec::with_capacity(sampler_plans.len());
    for plan in sampler_plans {
        samplers.push(decode_sampler(plan)?);
    }
    for clip in &mut clips {
        for channel in &clip.channels {
            let times = &samplers[channel.sampler].times;
            clip.duration = clip.duration.max(*times.last().unwrap());
        }
    }

    let mut rig = RawRig {
        materials,
        nodes: rig_nodes,
        geometries,
        instances,
        skins,
        samplers,
        clips,
        total_triangles: allowance.triangles - budget.triangles,
        retained_bytes: allowance.bytes - budget.bytes,
        expanded_key_values: allowance.key_values - budget.key_values,
        rest_min: Vec3::ZERO,
        rest_max: Vec3::ZERO,
        rest_span: 0.0,
    };
    rig.charge_evaluations(&mut files.model_work.rig_evaluations, None, 1)?;
    let (rest_min, rest_max, rest_span) = rig.evaluate_raw_rest_bounds()?;
    rig.rest_min = rest_min;
    rig.rest_max = rest_max;
    rig.rest_span = rest_span;
    Ok(rig)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::art::mesh;
    use crate::art::tests::{glb, picked, synthetic_skinned_source, triangle};
    use pollster::block_on;
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn decode(bytes: Vec<u8>, budget: &mut RigDecodeBudget) -> Result<Arc<RawRig>> {
        let vfs = picked(vec![("rig.glb", bytes)]);
        DECODE_STATS.set(DecodeStats::default());
        block_on(mesh::load_rig(
            &mut Resources::picked(&vfs).unwrap(),
            "rig.glb",
            budget,
        ))
    }

    fn assert_preflight_failure(bytes: Vec<u8>, mut budget: RigDecodeBudget, reason: &str) {
        let before = budget;
        assert_eq!(decode(bytes, &mut budget).unwrap_err(), reason);
        assert_eq!(budget, before);
        let stats = DECODE_STATS.take();
        assert_eq!(stats.primitives, 0);
        assert_eq!(stats.samplers, 0);
        assert_eq!(stats.payload_bytes, 0);
    }

    #[test]
    fn repeated_position_accessor_rejected_before_primitive_expansion() {
        let (mut doc, bin) = triangle(2);
        let primitive = json!({"attributes":{"POSITION":0}});
        doc["meshes"][0]["primitives"] = json!([primitive, primitive]);
        let budget = RigDecodeBudget {
            triangles: 1,
            bytes: 4096,
            key_values: 0,
        };
        assert_preflight_failure(
            glb(doc.clone(), bin.clone()),
            budget,
            "rig triangle budget exceeded",
        );

        doc["meshes"][0]["primitives"] = Value::Array(vec![primitive; MAX_RIG_INSTANCES + 1]);
        assert_preflight_failure(glb(doc, bin), budget, "too many rig instances");
    }

    #[test]
    fn shared_geometry_charges_each_instance_before_decoding_once() {
        let (mut doc, bin) = triangle(2);
        let single = decode(
            glb(doc.clone(), bin.clone()),
            &mut RigDecodeBudget::default(),
        )
        .unwrap();
        // Both existing nodes now instantiate the same indexed primitive.
        doc["nodes"][0]["mesh"] = json!(0);
        let bytes = glb(doc, bin);
        let mut budget = RigDecodeBudget {
            triangles: 2,
            bytes: single.retained_bytes + size_of::<RigInstance>() as u64,
            key_values: 0,
        };
        assert_preflight_failure(
            bytes.clone(),
            RigDecodeBudget {
                triangles: 1,
                ..budget
            },
            "rig triangle budget exceeded",
        );
        assert_preflight_failure(
            bytes.clone(),
            RigDecodeBudget {
                bytes: budget.bytes - 1,
                ..budget
            },
            "rig retained byte budget exceeded",
        );
        let rig = decode(bytes, &mut budget).unwrap();
        assert_eq!(rig.instances.len(), 2);
        assert_eq!(rig.geometries.len(), 1);
        assert_eq!(rig.total_triangles, 2);
        assert_eq!((budget.triangles, budget.bytes), (0, 0));
        let stats = DECODE_STATS.take();
        assert_eq!(stats.primitives, 1);
        assert_eq!(
            stats.payload_bytes,
            3 * size_of::<RigVertex>() + size_of::<[u32; 3]>()
        );
    }

    #[test]
    fn repeated_cubic_sampler_accessors_preflight_triples_and_bytes() {
        let (mut doc, bin) = synthetic_skinned_source();
        let mut clip = doc["animations"][2].clone();
        // Within each clip the two targets share storage. Across clips the
        // same two accessors expand into distinct time and quaternion arrays.
        clip["channels"].as_array_mut().unwrap().push(json!({
            "sampler":0, "target":{"node":0, "path":"rotation"}
        }));
        doc["animations"] = Value::Array(vec![clip; MAX_ANIMATIONS]);
        let bytes = glb(doc, bin);
        let key_values = MAX_ANIMATIONS * 2 * 3;
        let mut budget = RigDecodeBudget {
            key_values,
            ..RigDecodeBudget::default()
        };
        let rig = decode(bytes.clone(), &mut budget).unwrap();
        assert_eq!(budget.key_values, 0);
        assert_eq!(rig.samplers.len(), MAX_ANIMATIONS);
        let stats = DECODE_STATS.take();
        assert_eq!(stats.samplers, MAX_ANIMATIONS);
        assert!(
            stats.payload_bytes >= MAX_ANIMATIONS * (2 * size_of::<f32>() + 6 * size_of::<Vec4>())
        );
        let outer_storage = size_of::<RawRig>()
            + size_of::<RigGeometry>()
            + size_of::<RigSkin>()
            + MAX_ANIMATIONS * (size_of::<SamplerData>() + size_of::<AnimClip>());
        assert!(rig.retained_bytes >= (outer_storage + stats.payload_bytes) as u64);
        let exact = RigDecodeBudget {
            triangles: 1,
            key_values,
            bytes: rig.retained_bytes,
        };
        assert_preflight_failure(
            bytes.clone(),
            RigDecodeBudget {
                key_values: key_values - 1,
                ..exact
            },
            "rig keyframe budget exceeded",
        );
        assert_preflight_failure(
            bytes,
            RigDecodeBudget {
                bytes: exact.bytes - 1,
                ..exact
            },
            "rig retained byte budget exceeded",
        );
    }
}
