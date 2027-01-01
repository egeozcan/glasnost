//! Pure-math skeletal & node-transform rig evaluation for animated glTF 2.0 models.
//! Keeps geometry compacted per primitive and samplers stored once; evaluates
//! rest and animated poses into normalized model-space triangles on demand.

use std::sync::Arc;

use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

use super::{Material, Mesh, Triangle, Vertex};
use crate::art::resources::Result;

/// Assembled animated model triangle cap (`body + turret + barrel <= 16_384`)
/// so base + shadow (`<= 32_768`) always fits inside a single redraw's `65_536`
/// triangle raster budget.
pub(crate) const MAX_ANIMATED_TRIANGLES: usize = 16_384;
pub(super) const MAX_SKINS: usize = 16;
pub(super) const MAX_JOINTS_PER_SKIN: usize = 64;
pub(super) const MAX_ANIMATIONS: usize = 32;
pub(super) const MAX_CHANNELS_PER_ANIM: usize = 256;
pub(super) const MAX_KEYFRAMES_PER_SAMPLER: usize = 512;
pub(super) const MAX_RIG_INSTANCES: usize = 512;
pub(super) const MAX_CLIP_DURATION_SEC: f32 = 3600.0;
pub(super) const MAX_COORD_ABS: f32 = 1e6;
pub(super) const QUAT_NORM_TOL: f32 = 0.001;

#[cfg(test)]
thread_local! {
    pub(in crate::art) static EVALUATED_NODES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(in crate::art) static EVALUATED_SWEEP_TRIS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Canonical quantized sample-time grid shared across load-time excursion sweeps,
/// runtime animation evaluation, looping clips, one-shots, and `AnimatedKey` caching.
/// Returns exact `0.0` at `step == 0` / zero duration, and exact `duration` bit-for-bit
/// at `step >= steps - 1`.
pub(crate) fn sample_time(step: u8, steps: u8, duration: f32) -> f32 {
    if duration <= 0.0 || steps <= 1 || step == 0 {
        0.0
    } else if step >= steps - 1 {
        duration
    } else {
        duration * (step as f32) / ((steps - 1) as f32)
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum RigNodeTransform {
    Matrix(Mat4),
    Trs {
        translation: Vec3,
        rotation: Quat,
        scale: Vec3,
    },
}

impl RigNodeTransform {
    fn to_mat4(self) -> Mat4 {
        match self {
            Self::Matrix(m) => m,
            Self::Trs {
                translation,
                rotation,
                scale,
            } => Mat4::from_scale_rotation_translation(scale, rotation.normalize(), translation),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RigNode {
    /// Parent index in topological order (`parent < index`).
    pub parent: Option<usize>,
    pub transform: RigNodeTransform,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RigVertex {
    pub position: Vec3,
    pub uv: Vec2,
    pub colour: Vec4,
}

#[derive(Clone, Debug)]
pub(super) struct RigGeometry {
    pub material: usize,
    pub vertices: Vec<RigVertex>,
    /// Optional per-vertex skin weights (`(joints, weights)`), compacted alongside `vertices`.
    pub skinning: Option<Vec<([u16; 4], [f32; 4])>>,
    pub indices: Vec<[u32; 3]>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct RigInstance {
    pub node: usize,
    pub skin: Option<usize>,
    pub geom_idx: usize,
}

#[derive(Clone, Debug)]
pub(super) struct RigSkin {
    pub joints: Vec<usize>,
    pub inv_bind: Vec<Mat4>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Interpolation {
    Step,
    Linear,
    CubicSpline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum AnimPath {
    Translation,
    Rotation,
    Scale,
}

#[derive(Clone, Debug)]
pub(super) enum SamplerValues {
    Vec3(Vec<Vec3>),
    Vec4(Vec<Vec4>),
}

#[derive(Clone, Debug)]
pub(super) struct SamplerData {
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    pub values: SamplerValues,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct AnimChannel {
    pub node: usize,
    pub path: AnimPath,
    pub sampler: usize,
}

#[derive(Clone, Debug)]
pub(super) struct AnimClip {
    pub name: Option<String>,
    pub duration: f32,
    pub channels: Vec<AnimChannel>,
}

#[derive(Debug)]
pub(in crate::art) struct RawRig {
    pub(in crate::art) materials: Vec<Material>,
    pub(super) nodes: Vec<RigNode>,
    pub(super) geometries: Vec<RigGeometry>,
    pub(super) instances: Vec<RigInstance>,
    pub(super) skins: Vec<RigSkin>,
    pub(super) samplers: Vec<SamplerData>,
    pub(super) clips: Vec<AnimClip>,
    pub(in crate::art) total_triangles: usize,
    pub(in crate::art) retained_bytes: u64,
    pub(in crate::art) expanded_key_values: usize,
    pub(in crate::art) rest_min: Vec3,
    pub(in crate::art) rest_max: Vec3,
    pub(in crate::art) rest_span: f32,
}

fn sample_vec3(sampler: &SamplerData, time_sec: f32) -> Result<Vec3> {
    let SamplerValues::Vec3(values) = &sampler.values else {
        return Err("mismatched sampler value type");
    };
    let times = &sampler.times;
    let v = if times.len() == 1 || time_sec <= times[0] {
        match sampler.interpolation {
            Interpolation::CubicSpline => values[1],
            Interpolation::Step | Interpolation::Linear => values[0],
        }
    } else if time_sec >= *times.last().unwrap() {
        let last = times.len() - 1;
        match sampler.interpolation {
            Interpolation::CubicSpline => values[3 * last + 1],
            Interpolation::Step | Interpolation::Linear => values[last],
        }
    } else {
        let hi = times.partition_point(|&t| t <= time_sec);
        let lo = hi - 1;
        let dt = times[hi] - times[lo];
        let s = ((time_sec - times[lo]) / dt).clamp(0.0, 1.0);
        match sampler.interpolation {
            Interpolation::Step => values[lo],
            Interpolation::Linear => values[lo].lerp(values[hi], s),
            Interpolation::CubicSpline => {
                let v0 = values[3 * lo + 1];
                let b0 = values[3 * lo + 2];
                let a1 = values[3 * hi];
                let v1 = values[3 * hi + 1];
                let s2 = s * s;
                let s3 = s2 * s;
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                h00 * v0 + h10 * (dt * b0) + h01 * v1 + h11 * (dt * a1)
            }
        }
    };
    if !v.is_finite() || v.abs().max_element() > MAX_COORD_ABS {
        return Err("non-finite animation transform");
    }
    Ok(v)
}

fn sample_quat(sampler: &SamplerData, time_sec: f32) -> Result<Quat> {
    let SamplerValues::Vec4(values) = &sampler.values else {
        return Err("mismatched sampler value type");
    };
    let times = &sampler.times;
    let q_vec = if times.len() == 1 || time_sec <= times[0] {
        match sampler.interpolation {
            Interpolation::CubicSpline => values[1],
            Interpolation::Step | Interpolation::Linear => values[0],
        }
    } else if time_sec >= *times.last().unwrap() {
        let last = times.len() - 1;
        match sampler.interpolation {
            Interpolation::CubicSpline => values[3 * last + 1],
            Interpolation::Step | Interpolation::Linear => values[last],
        }
    } else {
        let hi = times.partition_point(|&t| t <= time_sec);
        let lo = hi - 1;
        let dt = times[hi] - times[lo];
        let s = ((time_sec - times[lo]) / dt).clamp(0.0, 1.0);
        match sampler.interpolation {
            Interpolation::Step => values[lo],
            Interpolation::Linear => {
                let q0 = values[lo].normalize();
                let mut q1 = values[hi].normalize();
                let mut dot = q0.dot(q1);
                if dot < 0.0 {
                    q1 = -q1;
                    dot = -dot;
                }
                if dot > 0.9995 {
                    q0.lerp(q1, s).normalize()
                } else {
                    Quat::from_vec4(q0).slerp(Quat::from_vec4(q1), s).into()
                }
            }
            Interpolation::CubicSpline => {
                let v0 = values[3 * lo + 1];
                let b0 = values[3 * lo + 2];
                let a1 = values[3 * hi];
                let v1 = values[3 * hi + 1];
                let s2 = s * s;
                let s3 = s2 * s;
                let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
                let h10 = s3 - 2.0 * s2 + s;
                let h01 = -2.0 * s3 + 3.0 * s2;
                let h11 = s3 - s2;
                let p = h00 * v0 + h10 * (dt * b0) + h01 * v1 + h11 * (dt * a1);
                let len2 = p.length_squared();
                if !len2.is_finite() || len2 <= 1e-12 {
                    return Err("degenerate spline rotation");
                }
                p / len2.sqrt()
            }
        }
    };
    let len2 = q_vec.length_squared();
    if !q_vec.is_finite() || (len2 - 1.0).abs() > QUAT_NORM_TOL {
        return Err("invalid animation rotation");
    }
    Ok(Quat::from_vec4(q_vec).normalize())
}

fn matrix_in_range(matrix: &Mat4) -> bool {
    matrix
        .to_cols_array()
        .into_iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORD_ABS)
}

impl RawRig {
    /// Prepay complete grids, including work on nodes with no geometry and
    /// on skins outside the animated channels. Geometry is compacted, but
    /// each instance deforms its own copy of every vertex.
    pub(in crate::art) fn charge_evaluations(
        &self,
        remaining: &mut usize,
        clip: Option<usize>,
        steps: u8,
    ) -> Result<()> {
        let channels = match clip {
            Some(i) => self
                .clips
                .get(i)
                .ok_or("unknown animation clip")?
                .channels
                .len(),
            None => 0,
        };
        let joints = self.skins.iter().map(|s| s.joints.len()).sum::<usize>();
        let vertices = self
            .instances
            .iter()
            .map(|inst| self.geometries[inst.geom_idx].vertices.len())
            .sum::<usize>();
        // Per-pose sums are bounded by the decoder's node, skin, channel
        // and expanded triangle limits on both native and wasm32.
        let per_pose = self.nodes.len() + joints + channels + vertices;
        *remaining = per_pose
            .checked_mul(usize::from(steps))
            .and_then(|cost| remaining.checked_sub(cost))
            .ok_or("rig evaluation work budget exceeded")?;
        Ok(())
    }

    /// Evaluates world matrices for all scene nodes and skin matrices for all skins.
    /// `skin_mat[j] = world[joint[j]] * inv_bind[j]` (never multiplying by `world[mesh_node]`).
    fn evaluate_transforms(
        &self,
        clip_idx: Option<usize>,
        time_sec: f32,
    ) -> Result<(Vec<Mat4>, Vec<Vec<Mat4>>)> {
        let mut locals: Vec<RigNodeTransform> = self.nodes.iter().map(|n| n.transform).collect();
        if let Some(ci) = clip_idx {
            let clip = self.clips.get(ci).ok_or("unknown animation clip")?;
            for ch in &clip.channels {
                let sampler = &self.samplers[ch.sampler];
                let RigNodeTransform::Trs {
                    translation,
                    rotation,
                    scale,
                } = &mut locals[ch.node]
                else {
                    return Err("cannot animate matrix node");
                };
                match ch.path {
                    AnimPath::Translation => *translation = sample_vec3(sampler, time_sec)?,
                    AnimPath::Rotation => *rotation = sample_quat(sampler, time_sec)?,
                    AnimPath::Scale => *scale = sample_vec3(sampler, time_sec)?,
                }
            }
        }
        let mut world = Vec::with_capacity(self.nodes.len());
        for (i, node) in self.nodes.iter().enumerate() {
            let local = locals[i].to_mat4();
            let w = match node.parent {
                Some(p) => world[p] * local,
                None => local,
            };
            if !matrix_in_range(&w) {
                return Err("node world matrix out of range");
            }
            #[cfg(test)]
            EVALUATED_NODES.set(EVALUATED_NODES.get() + 1);
            world.push(w);
        }
        let mut skin_mats = Vec::with_capacity(self.skins.len());
        for skin in &self.skins {
            let mut mats = Vec::with_capacity(skin.joints.len());
            for (&joint_node, &ibm) in skin.joints.iter().zip(&skin.inv_bind) {
                let sm = world[joint_node] * ibm;
                if !matrix_in_range(&sm) {
                    return Err("skin matrix out of range");
                }
                mats.push(sm);
            }
            skin_mats.push(mats);
        }
        Ok((world, skin_mats))
    }

    fn deform_position(
        &self,
        inst: &RigInstance,
        geom: &RigGeometry,
        vi: usize,
        world: &[Mat4],
        skin_mats: &[Vec<Mat4>],
    ) -> Result<Vec3> {
        let p = geom.vertices[vi].position;
        let out = if let Some(skin_idx) = inst.skin {
            let mats = &skin_mats[skin_idx];
            let (joints, weights) = geom
                .skinning
                .as_ref()
                .ok_or("missing skinning attributes")?[vi];
            let m = mats[usize::from(joints[0])] * weights[0]
                + mats[usize::from(joints[1])] * weights[1]
                + mats[usize::from(joints[2])] * weights[2]
                + mats[usize::from(joints[3])] * weights[3];
            m.transform_point3(p)
        } else {
            world[inst.node].transform_point3(p)
        };
        if !out.is_finite() || out.abs().max_element() > MAX_COORD_ABS {
            return Err("deformed vertex position out of range");
        }
        Ok(out)
    }

    /// Evaluates raw unnormalized `(min, max, span)` and checks
    /// non-degenerate visibility for the rest pose.
    pub(super) fn evaluate_raw_rest_bounds(&self) -> Result<(Vec3, Vec3, f32)> {
        let (world, skin_mats) = self.evaluate_transforms(None, 0.0)?;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        let mut max_radius_sq = 0.0f32;
        let mut visible = false;
        let mut deformed = Vec::new();
        for inst in &self.instances {
            let geom = &self.geometries[inst.geom_idx];
            deformed.clear();
            deformed.reserve(geom.vertices.len());
            for vi in 0..geom.vertices.len() {
                let pos = self.deform_position(inst, geom, vi, &world, &skin_mats)?;
                min = min.min(pos);
                max = max.max(pos);
                max_radius_sq = max_radius_sq.max(pos.length_squared());
                deformed.push(pos);
            }
            for &[a, b, c] in &geom.indices {
                let pa = deformed[a as usize];
                let pb = deformed[b as usize];
                let pc = deformed[c as usize];
                visible |= (pb - pa).cross(pc - pa).length_squared() > 0.0;
            }
        }
        let span = (max - min).length();
        let max_radius = max_radius_sq.sqrt();
        if !span.is_finite() || span <= 0.0 || !max_radius.is_finite() {
            return Err("empty geometry");
        }
        if !visible {
            return Err("no usable triangles");
        }
        Ok((min, max, span))
    }

    /// Evaluates raw unnormalized `(min, max, max_radius_from_centre)` at `(clip_idx, time_sec)`
    /// for load-time excursion sweeps without allocating a full `Mesh`.
    pub(in crate::art) fn evaluate_raw_bounds(
        &self,
        clip_idx: usize,
        time_sec: f32,
        centre: Vec3,
    ) -> Result<(Vec3, Vec3, f32)> {
        #[cfg(test)]
        EVALUATED_SWEEP_TRIS.with(|count| count.set(count.get() + self.total_triangles));
        let (world, skin_mats) = self.evaluate_transforms(Some(clip_idx), time_sec)?;
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = -min;
        let mut max_radius_sq = 0.0f32;
        for inst in &self.instances {
            let geom = &self.geometries[inst.geom_idx];
            for vi in 0..geom.vertices.len() {
                let pos = self.deform_position(inst, geom, vi, &world, &skin_mats)?;
                min = min.min(pos);
                max = max.max(pos);
                max_radius_sq = max_radius_sq.max((pos - centre).length_squared());
            }
        }
        let max_radius = max_radius_sq.sqrt();
        if !min.is_finite() || !max.is_finite() || !max_radius.is_finite() {
            return Err("non-finite animation bounds");
        }
        Ok((min, max, max_radius))
    }

    fn evaluate_triangles(
        &self,
        clip_idx: Option<usize>,
        time_sec: f32,
        centre: Vec3,
        inv_span: f32,
    ) -> Result<Vec<Triangle>> {
        let (world, skin_mats) = self.evaluate_transforms(clip_idx, time_sec)?;
        let mut triangles = Vec::with_capacity(self.total_triangles);
        let mut deformed = Vec::new();
        for inst in &self.instances {
            let geom = &self.geometries[inst.geom_idx];
            deformed.clear();
            deformed.reserve(geom.vertices.len());
            for vi in 0..geom.vertices.len() {
                let raw = self.deform_position(inst, geom, vi, &world, &skin_mats)?;
                let norm = (raw - centre) * inv_span;
                if !norm.is_finite() {
                    return Err("non-finite normalized vertex");
                }
                let src = &geom.vertices[vi];
                deformed.push(Vertex {
                    position: norm,
                    uv: src.uv,
                    colour: src.colour,
                });
            }
            for &[a, b, c] in &geom.indices {
                triangles.push(Triangle {
                    material: geom.material,
                    vertices: [
                        deformed[a as usize],
                        deformed[b as usize],
                        deformed[c as usize],
                    ],
                });
            }
        }
        Ok(triangles)
    }

    /// Evaluates the normalized rest pose into a static `Mesh` (used for `Model::mesh`).
    pub(in crate::art) fn evaluate_rest(&self, centre: Vec3, inv_span: f32) -> Result<Arc<Mesh>> {
        let triangles = self.evaluate_triangles(None, 0.0, centre, inv_span)?;
        let visible = triangles.iter().any(|t| {
            let [a, b, c] = t.vertices.map(|v| v.position);
            (b - a).cross(c - a).length_squared() > 0.0
        });
        if !visible {
            return Err("no usable triangles");
        }
        Ok(Arc::new(Mesh {
            triangles,
            materials: self.materials.clone(),
        }))
    }

    /// Evaluates a deformed animated pose into normalized triangles sharing `&self.materials`.
    pub(in crate::art) fn evaluate_pose_triangles(
        &self,
        clip_idx: usize,
        time_sec: f32,
        centre: Vec3,
        inv_span: f32,
    ) -> Result<Vec<Triangle>> {
        self.evaluate_triangles(Some(clip_idx), time_sec, centre, inv_span)
    }

    /// Evaluates a deformed animated pose into a full `Mesh`.
    #[cfg(test)]
    pub(in crate::art) fn evaluate_pose(
        &self,
        clip_idx: usize,
        time_sec: f32,
        centre: Vec3,
        inv_span: f32,
    ) -> Result<Mesh> {
        let triangles = self.evaluate_pose_triangles(clip_idx, time_sec, centre, inv_span)?;
        Ok(Mesh {
            triangles,
            materials: self.materials.clone(),
        })
    }

    pub(in crate::art) fn clip_duration(&self, clip_idx: usize) -> Option<f32> {
        self.clips.get(clip_idx).map(|c| c.duration)
    }

    pub(in crate::art) fn find_clip_by_name(&self, name: &str) -> Option<(u8, f32)> {
        self.clips.iter().enumerate().find_map(|(i, c)| {
            c.name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
                .then_some((i as u8, c.duration))
        })
    }

    pub(in crate::art) fn find_clip_by_index(&self, index: usize) -> Option<(u8, f32)> {
        self.clips.get(index).map(|c| (index as u8, c.duration))
    }
}
