//! Draw each requested heading once. Depth *within* a static model comes
//! from the triangles. The resulting image uses the usual map depth reader,
//! house palette, visibility, selection and object ordering (S-0102).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use glam::{Mat3, Vec2, Vec3, Vec4};
use glasnost_fmt::image::IndexedImage;
use glasnost_render::{scene::Scene, voxel};

use super::{
    GpuDegradeTier, Model, Pack,
    mesh::{Alpha, Material, Triangle, rig::sample_time},
    resources::Result,
};

type Part = (u32, [i32; 2]);
type ArticulatedKey = (usize, u8, u8, u8);

const MAX_HD_POSE_PIXELS: usize = 16 * 1024 * 1024;
const MAX_ARTICULATED_POSES: usize = 512;
const MAX_ARTICULATED_PIXELS: usize = 8 * 1024 * 1024;
const MAX_SCRATCH_BYTES: usize = 24 * 1024 * 1024;
const INITIAL_HD_WORK_BUDGET: usize = 12_000_000;

pub(crate) const MAX_ANIMATED_POSES: usize = 512;
pub(crate) const MAX_ANIMATED_PIXELS: usize = 8_000_000;
const MAX_ANIMATED_FAILED: usize = 512;
#[cfg(target_arch = "wasm32")]
pub(crate) const MAX_ANIM_WORK_UNITS_PER_REDRAW: usize = 6;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const MAX_ANIM_WORK_UNITS_PER_REDRAW: usize = 12;
pub(crate) const MAX_ANIM_TRI_RASTERS_PER_REDRAW: usize = 65_536;
pub(crate) const MAX_ANIM_RASTER_AREA_PER_REDRAW: u64 = 16_000_000;
pub(crate) const MAX_POSE_RASTER_AREA: u64 = 8_000_000;
pub(crate) const MAX_NEW_ANIM_RASTER_PIXELS_PER_REDRAW: usize = 256 * 1024;

/// Proven enclosing 1× projected bounds computed at model load time.
pub(super) struct EnclosingBounds {
    pub raster_origin: i32,
    pub max_body_w_1x: usize,
    pub max_body_h_1x: usize,
    pub max_shadow_w_1x: usize,
    pub max_shadow_h_1x: usize,
}

/// Canonical cache key for animated glTF poses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct AnimatedKey {
    pub(crate) model_id: usize,
    pub(crate) clip_idx: u8,
    pub(crate) frame_step: u8,
    pub(crate) steps: u8,
    pub(crate) body_dir32: u8,
    pub(crate) turret_dir32: u8,
    pub(crate) elev_step: u8,
}

impl AnimatedKey {
    pub(crate) fn new(
        model: &Model,
        clip_idx: u8,
        frame_step: u8,
        steps: u8,
        body: u16,
        turret: u16,
        elevation: u16,
    ) -> Self {
        Self {
            model_id: model.id,
            clip_idx,
            frame_step,
            steps,
            body_dir32: voxel::facing32(body),
            turret_dir32: voxel::facing32(turret),
            elev_step: if model.barrel.is_some() {
                elev_step(elevation)
            } else {
                0
            },
        }
    }
}

/// Per-slot admission state inside a frozen `AdmittedFrame`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotState {
    Ready,
    Pending,
    Failed,
}

/// Frozen per-`view_gen` animated pose working set.
#[derive(Clone, Debug, Default)]
pub(crate) struct AdmittedFrame {
    pub(crate) view_gen: u64,
    pub(crate) slots: Vec<(AnimatedKey, SlotState)>,
}

/// Outcome of a dual-counter metered rasterization pass (`frame_area_remaining`
/// vs `pose_area_remaining`).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RasterOutcome<T> {
    Ok(T),
    FrameBudgetExhausted,
    IntrinsicFailure(&'static str),
}

/// Descriptor for one visible authorized animated pose submitted to `Poses::service_animated_frame`.
#[derive(Clone, Copy)]
pub(crate) struct AnimatedPoseRequest<'a> {
    pub(crate) key: AnimatedKey,
    pub(crate) model: &'a Model,
    pub(crate) body: u16,
    pub(crate) turret: u16,
    pub(crate) duration_sec: f32,
}

#[derive(Clone, Copy, Debug)]
struct HdPlane {
    rgba_id: u32,
    px: usize,
}

#[derive(Clone, Copy)]
struct AnimatedEntry {
    base: BasePose,
    base_px: usize,
    hd_plane: Option<HdPlane>,
    density: u8,
    base_used: u64,
    hd_used: u64,
    hd_drawn_gen: u64,
    hd_settled_gen: u64,
}

/// Quantizes raw barrel elevation into 8 steps `0..=7` from level (`16384`) to
/// vertical (`0`, +90° upward pitch).
pub(super) fn elev_step(elevation: u16) -> u8 {
    let delta = i32::from(elevation.wrapping_sub(voxel::ELEVATION_LEVEL) as i16);
    let clamped = (-delta).clamp(0, 16384);
    ((clamped * 7 + 8192) / 16384) as u8
}

fn elev_pitch_rad(step: u8) -> f32 {
    // Negative X rotation in Y-up/+Z-forward space pitches +Z upward toward +Y.
    -(f32::from(step) / 7.0) * std::f32::consts::FRAC_PI_2
}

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

fn fallback_warning(model: &Model, facing: u8, err: &str, fallback: &str) -> String {
    match &model.layer {
        Some(name) => format!(
            "{name}: glasnost-art entry {} could not draw facing {facing} ({err}), {fallback}",
            model.entry
        ),
        None => format!(
            "glasnost-art entry {} could not draw facing {facing} ({err}), {fallback}",
            model.entry
        ),
    }
}

pub(crate) struct Poses {
    /// Pinned canonical 1× default-heading rest poses (`body=0, turret=0, elev=0`)
    /// charged to load-time `model_pixels` and never evicted by LRU or tier changes.
    pinned_rest: BTreeMap<usize, BasePose>,
    pinned_rest_failed: BTreeSet<usize>,
    /// Legacy static fallback attempts share one allowance for the entire scene.
    legacy_rest_samples: usize,
    /// Pinned 1× poses for static models (reserved at load time across 32
    /// headings; `None` caches deterministic failures).
    cache: BTreeMap<(usize, u8), Option<BasePose>>,
    /// Separate bounded transient cache for HD (`D > 1`) static model bodies,
    /// sharing the 1× shadow and canonical logical rectangle.
    hd_cache: BTreeMap<(usize, u8, u8), (Pose, u64)>,
    /// Deterministic failures for static `(model_id, facing, D)` (separate
    /// from transient cache-budget exhaustion).
    hd_failed: BTreeSet<(usize, u8, u8)>,
    hd_free: Vec<u32>,
    hd_pixels: usize,
    /// Bounded LRU/transient 1× cache for articulated models keyed by
    /// `(model_id, body_dir32, turret_dir32, elev_step)`.
    articulated_cache: BTreeMap<ArticulatedKey, (BasePose, u64)>,
    articulated_failed: BTreeSet<ArticulatedKey>,
    articulated_free_rgba: Vec<u32>,
    articulated_free_shadow: Vec<u32>,
    articulated_pixels: usize,
    /// Bounded transient HD (`D > 1`) cache for articulated model bodies,
    /// sharing `hd_free` and `hd_pixels` against `MAX_HD_POSE_PIXELS`.
    articulated_hd_cache: BTreeMap<(ArticulatedKey, u8), (Pose, u64)>,
    articulated_hd_failed: BTreeSet<(ArticulatedKey, u8)>,
    /// Bounded 2-phase animated pose cache (Section 1.4).
    animated_cache: BTreeMap<AnimatedKey, AnimatedEntry>,
    animated_failed_set: BTreeSet<AnimatedKey>,
    animated_failed_fifo: VecDeque<AnimatedKey>,
    animated_free_rgba: Vec<u32>,
    animated_free_shadow: Vec<u32>,
    retained_px: usize,
    outstanding_reserved_px: usize,
    admitted: AdmittedFrame,
    admitted_reservations: BTreeMap<AnimatedKey, usize>,
    quality_gen: u64,
    last_scene_desired_density: u8,
    gpu_tier: GpuDegradeTier,
    frame_gen: u64,
    hd_queue: VecDeque<AnimatedKey>,
    hd_queue_epoch: (u64, u64),
    hd_queue_populated: bool,
    hd_passes_remaining: u8,
    consecutive_no_progress: u8,
    stalled_view_gen: Option<u64>,
    // Injectable per-redraw & retained caps (default to spec constants).
    max_work_units_per_redraw: usize,
    max_tri_rasters_per_redraw: usize,
    max_raster_area_per_redraw: u64,
    max_pose_raster_area: u64,
    max_new_raster_px_per_redraw: usize,
    max_animated_pixels: usize,
    max_animated_poses: usize,
    warned: BTreeSet<usize>,
    /// One representative fallback for the current drawing's notes.
    pub(crate) warning: Option<String>,
}

impl Default for Poses {
    fn default() -> Self {
        Self {
            pinned_rest: BTreeMap::new(),
            pinned_rest_failed: BTreeSet::new(),
            legacy_rest_samples: 16_000_000,
            cache: BTreeMap::new(),
            hd_cache: BTreeMap::new(),
            hd_failed: BTreeSet::new(),
            hd_free: Vec::new(),
            hd_pixels: 0,
            articulated_cache: BTreeMap::new(),
            articulated_failed: BTreeSet::new(),
            articulated_free_rgba: Vec::new(),
            articulated_free_shadow: Vec::new(),
            articulated_pixels: 0,
            articulated_hd_cache: BTreeMap::new(),
            articulated_hd_failed: BTreeSet::new(),
            animated_cache: BTreeMap::new(),
            animated_failed_set: BTreeSet::new(),
            animated_failed_fifo: VecDeque::new(),
            animated_free_rgba: Vec::new(),
            animated_free_shadow: Vec::new(),
            retained_px: 0,
            outstanding_reserved_px: 0,
            admitted: AdmittedFrame {
                view_gen: u64::MAX,
                slots: Vec::new(),
            },
            admitted_reservations: BTreeMap::new(),
            quality_gen: 1,
            last_scene_desired_density: 1,
            gpu_tier: GpuDegradeTier::Normal,
            frame_gen: 0,
            hd_queue: VecDeque::new(),
            hd_queue_epoch: (u64::MAX, 0),
            hd_queue_populated: false,
            hd_passes_remaining: 0,
            consecutive_no_progress: 0,
            stalled_view_gen: None,
            max_work_units_per_redraw: MAX_ANIM_WORK_UNITS_PER_REDRAW,
            max_tri_rasters_per_redraw: MAX_ANIM_TRI_RASTERS_PER_REDRAW,
            max_raster_area_per_redraw: MAX_ANIM_RASTER_AREA_PER_REDRAW,
            max_pose_raster_area: MAX_POSE_RASTER_AREA,
            max_new_raster_px_per_redraw: MAX_NEW_ANIM_RASTER_PIXELS_PER_REDRAW,
            max_animated_pixels: MAX_ANIMATED_PIXELS,
            max_animated_poses: MAX_ANIMATED_POSES,
            warned: BTreeSet::new(),
            warning: None,
        }
    }
}

impl Poses {
    fn articulated_key(model: &Model, body: u16, turret: u16, elevation: u16) -> ArticulatedKey {
        let step = if model.barrel.is_some() {
            elev_step(elevation)
        } else {
            0
        };
        (
            model.id,
            voxel::facing32(body),
            voxel::facing32(turret),
            step,
        )
    }

    /// Only a successfully drawn 1× heading rules out a fallback (HD poses
    /// always fall back gracefully to the valid 1× pose before original art).
    pub(crate) fn drawn(&self, model: &Model, heading: u16, turret: u16, elevation: u16) -> bool {
        if model.is_articulated() {
            let key = Self::articulated_key(model, heading, turret, elevation);
            self.articulated_cache.contains_key(&key)
        } else {
            self.cache
                .get(&(model.id, voxel::facing32(heading)))
                .is_some_and(Option::is_some)
        }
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn get_scaled(
        &mut self,
        scene: &mut Scene,
        model: &Model,
        heading: u16,
        render_scale: u32,
        now: u64,
    ) -> Option<Pose> {
        self.get_articulated_scaled(
            scene,
            model,
            heading,
            heading,
            voxel::ELEVATION_LEVEL,
            render_scale,
            now,
        )
    }

    /// Resolves a static or articulated model pose at up to
    /// `min(model.max_scale, render_scale)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn get_articulated_scaled(
        &mut self,
        scene: &mut Scene,
        model: &Model,
        body: u16,
        turret: u16,
        elevation: u16,
        render_scale: u32,
        now: u64,
    ) -> Option<Pose> {
        if model.is_articulated() {
            return self.get_articulated_pose(
                scene,
                model,
                body,
                turret,
                elevation,
                render_scale,
                now,
            );
        }
        let facing = voxel::facing32(body);
        let key = (model.id, facing);
        let base = *self
            .cache
            .entry(key)
            .or_insert_with(|| match draw_base(scene, model, body) {
                Ok(base) => Some(base),
                Err(e) => {
                    if self.warned.insert(model.id) {
                        let warning = fallback_warning(model, facing, e, "keeping original art");
                        log::warn!("{warning}");
                        self.warning.get_or_insert(warning);
                    }
                    None
                }
            });
        let base = base?;
        let want = model
            .max_scale
            .min(render_scale.clamp(1, 4) as u8)
            .min(self.gpu_tier.max_scale());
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
            match draw_hd_body(model, body, d, base.rect, &mut work_budget) {
                Ok(body_img) => {
                    let reuse = self.hd_free.last().copied();
                    if let Some(id) = scene.put_rgba_scaled(
                        reuse,
                        body_img.w,
                        body_img.h,
                        d,
                        body_img.rgba,
                        Some(&body_img.indices),
                    ) {
                        if reuse.is_some() {
                            self.hd_free.pop();
                        }
                        let pose = Pose {
                            body: (id, body_img.offset),
                            shadow: base.pose.shadow,
                        };
                        self.hd_pixels += (body_img.w as usize) * (body_img.h as usize);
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

    fn release_articulated_entry(
        &mut self,
        scene: &mut Scene,
        key: ArticulatedKey,
        base: BasePose,
    ) {
        // Drop any HD variants referencing this base pose's shadow first.
        for d in 2..=4u8 {
            if let Some((hd_pose, _)) = self.articulated_hd_cache.remove(&(key, d)) {
                let id = hd_pose.body.0;
                self.hd_pixels = self
                    .hd_pixels
                    .saturating_sub(scene.images[id as usize].pixels().len());
                scene
                    .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                    .expect("an articulated hd pose pair");
                self.hd_free.push(id);
            }
        }
        let body_id = base.pose.body.0;
        self.articulated_pixels = self
            .articulated_pixels
            .saturating_sub(scene.images[body_id as usize].pixels().len());
        scene
            .put_rgba_scaled(Some(body_id), 0, 0, 1, Vec::new(), None)
            .expect("an articulated pose pair");
        self.articulated_free_rgba.push(body_id);
        if let Some((shadow_id, _)) = base.pose.shadow {
            self.articulated_pixels = self
                .articulated_pixels
                .saturating_sub(scene.images[shadow_id as usize].pixels().len());
            let empty = IndexedImage::new(0, 0, Vec::new()).expect("empty indexed image");
            assert!(scene.resize_image(shadow_id, empty));
            self.articulated_free_shadow.push(shadow_id);
        }
    }

    fn evict_articulated_lru(&mut self, scene: &mut Scene, need_px: usize, now: u64) -> bool {
        while self.articulated_cache.len() >= MAX_ARTICULATED_POSES
            || self.articulated_pixels.saturating_add(need_px) > MAX_ARTICULATED_PIXELS
        {
            let Some((victim_key, _)) = self
                .articulated_cache
                .iter()
                .filter(|&(_, &(_, used))| used < now)
                .min_by_key(|&(_, &(_, used))| used)
                .map(|(&k, &(b, _))| (k, b))
            else {
                return false;
            };
            if let Some((base, _)) = self.articulated_cache.remove(&victim_key) {
                self.release_articulated_entry(scene, victim_key, base);
            }
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn get_articulated_pose(
        &mut self,
        scene: &mut Scene,
        model: &Model,
        body: u16,
        turret: u16,
        elevation: u16,
        render_scale: u32,
        now: u64,
    ) -> Option<Pose> {
        let key = Self::articulated_key(model, body, turret, elevation);
        let base = if let Some((base, used)) = self.articulated_cache.get_mut(&key) {
            *used = now;
            *base
        } else {
            if self.articulated_failed.contains(&key) {
                return None;
            }
            let mut budget = MAX_POSE_RASTER_AREA as usize;
            let BaseImages(body_img, shadow_img, rect) =
                match draw_base_images(model, body, turret, key.3, &mut budget) {
                    Ok(imgs) => imgs,
                    Err(e) => {
                        self.articulated_failed.insert(key);
                        if self.warned.insert(model.id) {
                            let warning = fallback_warning(model, key.1, e, "keeping original art");
                            log::warn!("{warning}");
                            self.warning.get_or_insert(warning);
                        }
                        return None;
                    }
                };
            let body_px = (body_img.w as usize).saturating_mul(body_img.h as usize);
            let shadow_px = shadow_img
                .as_ref()
                .map_or(0, |s| (s.w as usize).saturating_mul(s.h as usize));
            let need_px = body_px.saturating_add(shadow_px);
            if !self.evict_articulated_lru(scene, need_px, now) {
                // Transient exhaustion within the same frame: do NOT poison `articulated_failed`.
                return None;
            }
            let reuse_body = self.articulated_free_rgba.last().copied();
            let Some(body_id) = scene.put_rgba_scaled(
                reuse_body,
                body_img.w,
                body_img.h,
                1,
                body_img.rgba,
                Some(&body_img.indices),
            ) else {
                self.articulated_failed.insert(key);
                return None;
            };
            if reuse_body.is_some() {
                self.articulated_free_rgba.pop();
            }
            let shadow = shadow_img.map(|s| {
                let image = IndexedImage::new(s.w, s.h, s.indices).expect("raster dimensions");
                let id = if let Some(reuse_s) = self.articulated_free_shadow.pop() {
                    assert!(scene.resize_image(reuse_s, image));
                    reuse_s
                } else {
                    scene.add_image(image)
                };
                (id, s.offset)
            });
            let base = BasePose {
                pose: Pose {
                    body: (body_id, body_img.offset),
                    shadow,
                },
                rect,
            };
            self.articulated_pixels = self.articulated_pixels.saturating_add(need_px);
            self.articulated_cache.insert(key, (base, now));
            base
        };

        let want = model
            .max_scale
            .min(render_scale.clamp(1, 4) as u8)
            .min(self.gpu_tier.max_scale());
        if want <= 1 {
            return Some(base.pose);
        }
        if let Some((pose, used)) = self.articulated_hd_cache.get_mut(&(key, want)) {
            *used = now;
            return Some(*pose);
        }
        let mut work_budget = INITIAL_HD_WORK_BUDGET;
        let lw = base.rect.x1 - base.rect.x0;
        let lh = base.rect.y1 - base.rect.y0;
        for d in (2..=want).rev() {
            let hd_key = (key, d);
            if let Some((pose, used)) = self.articulated_hd_cache.get_mut(&hd_key) {
                *used = now;
                return Some(*pose);
            }
            if self.articulated_hd_failed.contains(&hd_key) {
                continue;
            }
            let need_px = (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
            if self.hd_pixels.saturating_add(need_px) > MAX_HD_POSE_PIXELS {
                continue;
            }
            let started_full = work_budget == INITIAL_HD_WORK_BUDGET;
            match draw_articulated_hd_body(
                model,
                body,
                turret,
                key.3,
                d,
                base.rect,
                &mut work_budget,
            ) {
                Ok(body_img) => {
                    let reuse = self.hd_free.last().copied();
                    if let Some(id) = scene.put_rgba_scaled(
                        reuse,
                        body_img.w,
                        body_img.h,
                        d,
                        body_img.rgba,
                        Some(&body_img.indices),
                    ) {
                        if reuse.is_some() {
                            self.hd_free.pop();
                        }
                        let pose = Pose {
                            body: (id, body_img.offset),
                            shadow: base.pose.shadow,
                        };
                        self.hd_pixels += (body_img.w as usize) * (body_img.h as usize);
                        self.articulated_hd_cache.insert(hd_key, (pose, now));
                        return Some(pose);
                    }
                }
                Err(HdError::Deterministic) => {
                    self.articulated_hd_failed.insert(hd_key);
                }
                Err(HdError::WorkLimit) => {
                    if started_full {
                        self.articulated_hd_failed.insert(hd_key);
                    } else {
                        for lower in (2..d).rev() {
                            if let Some((pose, used)) =
                                self.articulated_hd_cache.get_mut(&(key, lower))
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

    /// Retires stale transient HD and articulated poses after a completed
    /// redraw, releasing their image slots cleanly while keeping pinned static
    /// 1× poses intact.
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
        self.articulated_hd_cache.retain(|_, &mut (pose, used)| {
            if !stale(used) {
                return true;
            }
            let id = pose.body.0;
            self.hd_pixels = self
                .hd_pixels
                .saturating_sub(scene.images[id as usize].pixels().len());
            scene
                .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                .expect("an articulated hd pose pair");
            self.hd_free.push(id);
            false
        });
        let stale_keys: Vec<ArticulatedKey> = self
            .articulated_cache
            .iter()
            .filter_map(|(&key, &(_, used))| stale(used).then_some(key))
            .collect();
        for key in stale_keys {
            if let Some((base, _)) = self.articulated_cache.remove(&key) {
                self.release_articulated_entry(scene, key, base);
            }
        }
    }

    /// Install a validated pose, or try a legacy vehicle/aircraft fallback
    /// on demand. A failure never consumes a second allowance in this scene.
    pub(crate) fn ensure_pinned_rest(&mut self, scene: &mut Scene, model: &Model) -> Option<Pose> {
        if let Some(base) = self.pinned_rest.get(&model.id) {
            return Some(base.pose);
        }
        // The ordinary static cache already pins both successes and failures.
        // Articulated entries can be evicted, so never borrow their image IDs.
        if !model.is_articulated()
            && let Some(cached) = self.cache.get(&(model.id, 0))
        {
            return cached.map(|base| base.pose);
        }
        if self.pinned_rest_failed.contains(&model.id)
            || (model.prepared_rest.is_none()
                && self.articulated_failed.contains(&(model.id, 0, 0, 0)))
        {
            return None;
        }
        let images = match model.prepared_rest.as_deref() {
            Some(prepared) => Ok(prepared.clone()),
            None => prepare_rest_pose(model, &mut self.legacy_rest_samples),
        };
        match images.and_then(|images| images.install(scene)) {
            Ok(base) => {
                self.pinned_rest.insert(model.id, base);
                if !model.is_articulated() {
                    self.cache.insert((model.id, 0), Some(base));
                }
                Some(base.pose)
            }
            Err(e) => {
                self.pinned_rest_failed.insert(model.id);
                if self.warned.insert(model.id) {
                    let warning = fallback_warning(model, 0, e, "keeping original art");
                    log::warn!("{warning}");
                    self.warning.get_or_insert(warning);
                }
                None
            }
        }
    }

    /// Only copy already validated pixels into the scene. Unused legacy
    /// mappings must never start raster work when a live session opens.
    pub(crate) fn pin_all_rest_poses(&mut self, scene: &mut Scene, pack: &Pack) {
        for model in pack.models.values().filter(|m| m.prepared_rest.is_some()) {
            let _ = self.ensure_pinned_rest(scene, model);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn retained_animated_px(&self) -> usize {
        self.retained_px
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn outstanding_reserved_px(&self) -> usize {
        self.outstanding_reserved_px
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn admitted_frame(&self) -> &AdmittedFrame {
        &self.admitted
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn animated_density(&self, key: AnimatedKey) -> Option<u8> {
        self.animated_cache.get(&key).map(|e| e.density)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn animated_hd_settled(&self, key: AnimatedKey) -> bool {
        self.animated_cache
            .get(&key)
            .is_some_and(|e| e.hd_settled_gen >= self.quality_gen)
    }

    /// Whether pending mandatory 1× or bounded Phase B HD animated pose work
    /// requires another redraw wakeup (strictly `false` at `Tier2+` or once settled).
    pub(crate) fn has_pending_redraw(&self) -> bool {
        if self.gpu_tier >= GpuDegradeTier::Tier2 {
            return false;
        }
        if self.stalled_view_gen == Some(self.admitted.view_gen) {
            return false;
        }
        let has_pending = self
            .admitted
            .slots
            .iter()
            .any(|(_, s)| *s == SlotState::Pending);
        has_pending || (!self.hd_queue.is_empty() && self.hd_passes_remaining > 0)
    }

    fn target_density(model: &Model, scene_desired: u8, tier: GpuDegradeTier) -> u8 {
        model
            .max_scale
            .min(scene_desired)
            .min(tier.max_scale())
            .max(1)
    }

    /// Only permanent 1× failures belong here. A partly spent frame can retry
    /// on the next redraw without warning or populating the negative cache.
    fn fail_animated_pose(&mut self, idx: usize, req: &AnimatedPoseRequest<'_>, reason: &str) {
        let key = req.key;
        if self.warned.insert(req.model.id) {
            let warning =
                fallback_warning(req.model, key.body_dir32, reason, "using pinned rest pose");
            log::warn!("{warning}");
            self.warning.get_or_insert(warning);
        }
        self.release_reservation(&key);
        self.admitted.slots[idx].1 = SlotState::Failed;
        if self.animated_failed_set.insert(key) {
            self.animated_failed_fifo.push_back(key);
            while self.animated_failed_fifo.len() > MAX_ANIMATED_FAILED {
                if let Some(old) = self.animated_failed_fifo.pop_front() {
                    self.animated_failed_set.remove(&old);
                }
            }
        }
    }

    fn release_reservation(&mut self, key: &AnimatedKey) -> usize {
        let px = self.admitted_reservations.remove(key).unwrap_or(0);
        self.outstanding_reserved_px = self.outstanding_reserved_px.saturating_sub(px);
        px
    }

    fn release_animated_hd_plane(&mut self, scene: &mut Scene, key: AnimatedKey) -> bool {
        let Some(entry) = self.animated_cache.get_mut(&key) else {
            return false;
        };
        let Some(hd) = entry.hd_plane.take() else {
            return false;
        };
        scene
            .put_rgba_scaled(Some(hd.rgba_id), 0, 0, 1, Vec::new(), None)
            .expect("animated hd slot");
        self.animated_free_rgba.push(hd.rgba_id);
        self.retained_px = self.retained_px.saturating_sub(hd.px);
        entry.density = 1;
        entry.hd_settled_gen = 0;
        true
    }

    fn release_animated_entry(&mut self, scene: &mut Scene, entry: AnimatedEntry) {
        if let Some(hd) = entry.hd_plane {
            scene
                .put_rgba_scaled(Some(hd.rgba_id), 0, 0, 1, Vec::new(), None)
                .expect("animated hd slot");
            self.animated_free_rgba.push(hd.rgba_id);
            self.retained_px = self.retained_px.saturating_sub(hd.px);
        }
        let body_id = entry.base.pose.body.0;
        scene
            .put_rgba_scaled(Some(body_id), 0, 0, 1, Vec::new(), None)
            .expect("animated base slot");
        self.animated_free_rgba.push(body_id);
        if let Some((shadow_id, _)) = entry.base.pose.shadow {
            let empty = IndexedImage::new(0, 0, Vec::new()).expect("empty indexed image");
            assert!(scene.resize_image(shadow_id, empty));
            self.animated_free_shadow.push(shadow_id);
        }
        self.retained_px = self.retained_px.saturating_sub(entry.base_px);
    }

    /// Clears all transient animated poses and pending admission state while
    /// preserving `pinned_rest` and pinned static 1× poses.
    pub(crate) fn clear_animated(&mut self, scene: &mut Scene) {
        let entries: Vec<AnimatedEntry> = std::mem::take(&mut self.animated_cache)
            .into_values()
            .collect();
        for entry in entries {
            self.release_animated_entry(scene, entry);
        }
        self.retained_px = 0;
        self.admitted.view_gen = u64::MAX;
        self.admitted.slots.clear();
        self.admitted_reservations.clear();
        self.outstanding_reserved_px = 0;
        self.hd_queue.clear();
        self.hd_queue_epoch = (u64::MAX, 0);
        self.hd_queue_populated = false;
        self.hd_passes_remaining = 0;
        self.consecutive_no_progress = 0;
        self.stalled_view_gen = None;
    }

    /// Applies a `GpuDegradeTier` change immediately, releasing prohibited HD
    /// (`Tier1+`) or transient animated/articulated (`Tier2+`) pose slots while
    /// ALWAYS keeping `pinned_rest` intact.
    pub(crate) fn evict_for_tier(&mut self, scene: &mut Scene, tier: GpuDegradeTier) {
        if tier != self.gpu_tier {
            self.gpu_tier = tier;
            self.quality_gen = self.quality_gen.wrapping_add(1);
        }
        let max_scale = tier.max_scale();
        if max_scale <= 1 {
            // Evict static HD poses.
            let static_hd: Vec<_> = std::mem::take(&mut self.hd_cache).into_values().collect();
            for (pose, _) in static_hd {
                let id = pose.body.0;
                self.hd_pixels = self
                    .hd_pixels
                    .saturating_sub(scene.images[id as usize].pixels().len());
                scene
                    .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                    .expect("an hd pose pair");
                self.hd_free.push(id);
            }
            // Evict articulated HD poses.
            let art_hd: Vec<_> = std::mem::take(&mut self.articulated_hd_cache)
                .into_values()
                .collect();
            for (pose, _) in art_hd {
                let id = pose.body.0;
                self.hd_pixels = self
                    .hd_pixels
                    .saturating_sub(scene.images[id as usize].pixels().len());
                scene
                    .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                    .expect("an articulated hd pose pair");
                self.hd_free.push(id);
            }
            // Evict animated HD planes (keeping 1× animated bases intact at Tier 1).
            let keys: Vec<AnimatedKey> = self
                .animated_cache
                .iter()
                .filter_map(|(&k, e)| e.hd_plane.is_some().then_some(k))
                .collect();
            for k in keys {
                self.release_animated_hd_plane(scene, k);
            }
            self.hd_queue.clear();
            self.hd_queue_populated = false;
            self.hd_passes_remaining = 0;
        }
        if tier >= GpuDegradeTier::Tier2 {
            self.clear_animated(scene);
            let art_keys: Vec<ArticulatedKey> = self.articulated_cache.keys().copied().collect();
            for key in art_keys {
                if let Some((base, _)) = self.articulated_cache.remove(&key) {
                    self.release_articulated_entry(scene, key, base);
                }
            }
        }
    }

    /// Looks up a cached animated pose (marking any active HD plane drawn in the
    /// current `frame_gen` so it cannot be reclaimed mid-frame), falling back to
    /// the guaranteed pinned `1×` rest pose for `Pending`, `Failed`, overflow, or `Tier2+`.
    pub(crate) fn lookup_animated(
        &mut self,
        scene: &mut Scene,
        model: &Model,
        key: AnimatedKey,
    ) -> Option<Pose> {
        if self.gpu_tier >= GpuDegradeTier::Tier2 {
            return self.ensure_pinned_rest(scene, model);
        }
        if let Some(entry) = self.animated_cache.get_mut(&key) {
            if let Some(hd) = entry.hd_plane {
                entry.hd_drawn_gen = self.frame_gen;
                return Some(Pose {
                    body: (hd.rgba_id, entry.base.pose.body.1),
                    shadow: entry.base.pose.shadow,
                });
            }
            return Some(entry.base.pose);
        }
        self.ensure_pinned_rest(scene, model)
    }

    /// Runs the mandatory-drained-first 2-phase animated pose scheduler (Section 1.4):
    /// 1. Enforces `GpuDegradeTier::Tier2+` disablement first,
    /// 2. Releases over-target HD planes (`4× -> 2×`, `2× -> 1×`) & pins `base_used` vs `hd_used`,
    /// 3. Builds/freezes `AdmittedFrame` on `view_gen` change with 2-stage pre-admission reclamation,
    /// 4. Services Phase A (mandatory `1×`) completely before Phase B (bounded 2-pass HD queue),
    /// 5. Terminally settles all admitted `Ready` entries when `hd_passes_remaining == 0`.
    pub(crate) fn service_animated_frame(
        &mut self,
        scene: &mut Scene,
        requests: &[AnimatedPoseRequest<'_>],
        view_gen: u64,
        scene_desired_density: u32,
        now: u64,
    ) {
        self.frame_gen = self.frame_gen.wrapping_add(1);
        let frame_gen = self.frame_gen;
        let desired = scene_desired_density.clamp(1, 4) as u8;
        if desired != self.last_scene_desired_density {
            self.last_scene_desired_density = desired;
            self.quality_gen = self.quality_gen.wrapping_add(1);
        }

        // Tier2+ disables all transient animated pose admission and wakeups.
        if self.gpu_tier >= GpuDegradeTier::Tier2 {
            self.admitted.slots.clear();
            self.admitted_reservations.clear();
            self.outstanding_reserved_px = 0;
            self.hd_queue.clear();
            self.hd_queue_populated = false;
            self.hd_passes_remaining = 0;
            self.consecutive_no_progress = 0;
            self.stalled_view_gen = None;
            return;
        }

        // Deduplicate visible requests in deterministic caller order.
        let mut req_by_key: BTreeMap<AnimatedKey, &AnimatedPoseRequest<'_>> = BTreeMap::new();
        let mut unique_reqs: Vec<&AnimatedPoseRequest<'_>> = Vec::with_capacity(requests.len());
        for req in requests {
            if req_by_key.insert(req.key, req).is_none() {
                unique_reqs.push(req);
            }
        }

        // Step 1a: Over-target HD plane release (M08: e.g. 4× -> 2× or 2× -> 1×).
        let over_target_keys: Vec<AnimatedKey> = self
            .animated_cache
            .iter()
            .filter_map(|(&k, entry)| {
                let target_d = req_by_key
                    .get(&k)
                    .map(|r| Self::target_density(r.model, desired, self.gpu_tier))
                    .unwrap_or_else(|| desired.min(self.gpu_tier.max_scale()).max(1));
                (entry.hd_plane.is_some()
                    && entry.density > target_d
                    && entry.hd_drawn_gen < frame_gen)
                    .then_some(k)
            })
            .collect();
        for k in over_target_keys {
            self.release_animated_hd_plane(scene, k);
        }

        // Step 1b: Separate base_used vs hd_used pinning (L06, M08).
        for req in &unique_reqs {
            if let Some(entry) = self.animated_cache.get_mut(&req.key) {
                entry.base_used = now;
                let td = Self::target_density(req.model, desired, self.gpu_tier);
                if td > 1 && entry.hd_plane.is_some() && entry.density <= td {
                    entry.hd_used = now;
                }
            }
        }

        // Step 2: Rebuild frozen AdmittedFrame on view_gen change with 2-stage reclamation.
        if self.admitted.view_gen != view_gen {
            self.admitted_reservations.clear();
            self.outstanding_reserved_px = 0;
            self.consecutive_no_progress = 0;
            self.stalled_view_gen = None;
            self.admitted.view_gen = view_gen;
            self.admitted.slots.clear();

            // Admit already-cached visible keys first as SlotState::Ready.
            for req in &unique_reqs {
                if self.admitted.slots.len() >= self.max_animated_poses {
                    break;
                }
                if self.animated_cache.contains_key(&req.key) {
                    self.admitted.slots.push((req.key, SlotState::Ready));
                }
            }

            // Admit remaining visible misses with pre-admission 2-stage reclamation.
            let mut pending_count = 0usize;
            for req in &unique_reqs {
                if self.animated_cache.contains_key(&req.key) {
                    continue;
                }
                if self.admitted.slots.len() >= self.max_animated_poses {
                    break;
                }
                if self.animated_failed_set.contains(&req.key) {
                    self.admitted.slots.push((req.key, SlotState::Failed));
                    continue;
                }
                let est_base_px = req.model.est_base_px();
                while self.animated_cache.len() + pending_count >= self.max_animated_poses
                    || self
                        .retained_px
                        .saturating_add(self.outstanding_reserved_px)
                        .saturating_add(est_base_px)
                        > self.max_animated_pixels
                {
                    // Stage 1: Evict cold unpinned whole entries (`base_used < now`).
                    let cold_victim = self
                        .animated_cache
                        .iter()
                        .filter(|&(_, e)| e.base_used < now)
                        .min_by_key(|&(&k, e)| (e.base_used, k))
                        .map(|(&k, _)| k);
                    if let Some(vk) = cold_victim
                        && let Some(entry) = self.animated_cache.remove(&vk)
                    {
                        self.release_animated_entry(scene, entry);
                        continue;
                    }
                    // Stage 2: Reclaim optional HD planes before rejecting mandatory 1×.
                    if self.animated_cache.len() + pending_count < self.max_animated_poses
                        && self
                            .retained_px
                            .saturating_add(self.outstanding_reserved_px)
                            .saturating_add(est_base_px)
                            > self.max_animated_pixels
                    {
                        let unpinned_hd = self
                            .animated_cache
                            .iter()
                            .filter(|&(&k, e)| {
                                if e.hd_plane.is_none() || e.hd_drawn_gen >= frame_gen {
                                    return false;
                                }
                                let td = req_by_key
                                    .get(&k)
                                    .map(|r| Self::target_density(r.model, desired, self.gpu_tier))
                                    .unwrap_or_else(|| {
                                        desired.min(self.gpu_tier.max_scale()).max(1)
                                    });
                                e.density > td || e.hd_used < now
                            })
                            .min_by_key(|&(&k, e)| (e.hd_used, k))
                            .map(|(&k, _)| k);
                        let hd_victim = unpinned_hd.or_else(|| {
                            self.animated_cache
                                .iter()
                                .filter(|&(_, e)| {
                                    e.hd_plane.is_some() && e.hd_drawn_gen < frame_gen
                                })
                                .min_by_key(|&(&k, e)| (e.hd_used, k))
                                .map(|(&k, _)| k)
                        });
                        if let Some(hk) = hd_victim
                            && self.release_animated_hd_plane(scene, hk)
                        {
                            continue;
                        }
                    }
                    // Stage 3: Nothing reclaimable.
                    break;
                }
                if self.animated_cache.len() + pending_count < self.max_animated_poses
                    && self
                        .retained_px
                        .saturating_add(self.outstanding_reserved_px)
                        .saturating_add(est_base_px)
                        <= self.max_animated_pixels
                {
                    self.admitted.slots.push((req.key, SlotState::Pending));
                    self.admitted_reservations.insert(req.key, est_base_px);
                    self.outstanding_reserved_px =
                        self.outstanding_reserved_px.saturating_add(est_base_px);
                    pending_count += 1;
                }
            }
        }

        // Step 3: Epoch reset for Phase B queue once per (view_gen, quality_gen).
        if self.hd_queue_epoch != (view_gen, self.quality_gen) {
            self.hd_queue_epoch = (view_gen, self.quality_gen);
            self.hd_queue.clear();
            self.hd_queue_populated = false;
            self.hd_passes_remaining = 0;
        }

        if self.stalled_view_gen == Some(view_gen) {
            return;
        }

        // Step 4: Service within unchanged view_gen.
        let mut work_units_rem = self.max_work_units_per_redraw;
        let mut tris_rem = self.max_tri_rasters_per_redraw;
        let mut frame_area_rem = self.max_raster_area_per_redraw;
        let mut output_px_rem = self.max_new_raster_px_per_redraw;

        let pending_before = self
            .admitted
            .slots
            .iter()
            .filter(|(_, s)| *s == SlotState::Pending)
            .count();
        let hd_passes_before = self.hd_passes_remaining;

        // Phase A — Mandatory 1× (base + shadow) over SlotState::Pending slots.
        for idx in 0..self.admitted.slots.len() {
            if self.admitted.slots[idx].1 != SlotState::Pending {
                continue;
            }
            let key = self.admitted.slots[idx].0;
            let Some(&req) = req_by_key.get(&key) else {
                continue;
            };
            let assembled_tris = req.model.assembled_triangles();
            let mandatory_tris = if req.model.shadow {
                assembled_tris.saturating_mul(2)
            } else {
                assembled_tris
            };
            let est_base_px = req.model.est_base_px();
            let scratch_ok = Raster::scratch_fits(
                req.model.raster_origin.max(req.model.size as i32 + 1),
                false,
                1,
            );
            let failure = if mandatory_tris > self.max_tri_rasters_per_redraw {
                Some("animated pose exceeds the triangle limit per redraw")
            } else if est_base_px > self.max_new_raster_px_per_redraw {
                Some("animated pose estimate exceeds the output pixel limit per redraw")
            } else if !scratch_ok {
                Some("model raster scratch limit exceeded")
            } else {
                None
            };
            if let Some(reason) = failure {
                self.fail_animated_pose(idx, req, reason);
                continue;
            }
            if work_units_rem == 0 || frame_area_rem == 0 {
                break;
            }
            if mandatory_tris > tris_rem || est_base_px > output_px_rem {
                continue;
            }
            let frame_area_before = frame_area_rem;
            work_units_rem -= 1;
            tris_rem = tris_rem.saturating_sub(mandatory_tris);
            match raster_animated_base_metered(
                req,
                &mut frame_area_rem,
                self.max_pose_raster_area,
                &mut output_px_rem,
            ) {
                RasterOutcome::Ok((body_img, shadow_img, rect)) => {
                    let body_px = (body_img.w as usize).saturating_mul(body_img.h as usize);
                    let shadow_px = shadow_img
                        .as_ref()
                        .map_or(0, |s| (s.w as usize).saturating_mul(s.h as usize));
                    let actual_base_px = body_px.saturating_add(shadow_px);
                    let _ = self.release_reservation(&key);
                    // Strict J03 pre-insertion guard.
                    if self
                        .retained_px
                        .saturating_add(self.outstanding_reserved_px)
                        .saturating_add(actual_base_px)
                        <= self.max_animated_pixels
                        && self.animated_cache.len() < self.max_animated_poses
                    {
                        let reuse_body = self.animated_free_rgba.last().copied();
                        if let Some(body_id) = scene.put_rgba_scaled_owned(
                            reuse_body,
                            body_img.w,
                            body_img.h,
                            1,
                            body_img.rgba,
                            Some(body_img.indices),
                        ) {
                            if reuse_body.is_some() {
                                self.animated_free_rgba.pop();
                            }
                            let shadow = shadow_img.map(|s| {
                                let image = IndexedImage::new(s.w, s.h, s.indices)
                                    .expect("raster dimensions");
                                let id = if let Some(reuse_s) = self.animated_free_shadow.pop() {
                                    assert!(scene.resize_image(reuse_s, image));
                                    reuse_s
                                } else {
                                    scene.add_image(image)
                                };
                                (id, s.offset)
                            });
                            let entry = AnimatedEntry {
                                base: BasePose {
                                    pose: Pose {
                                        body: (body_id, body_img.offset),
                                        shadow,
                                    },
                                    rect,
                                },
                                base_px: actual_base_px,
                                hd_plane: None,
                                density: 1,
                                base_used: now,
                                hd_used: 0,
                                hd_drawn_gen: 0,
                                hd_settled_gen: 0,
                            };
                            self.retained_px = self.retained_px.saturating_add(actual_base_px);
                            self.animated_cache.insert(key, entry);
                            self.admitted.slots[idx].1 = SlotState::Ready;
                        } else {
                            self.admitted.slots[idx].1 = SlotState::Failed;
                        }
                    } else {
                        self.admitted.slots[idx].1 = SlotState::Failed;
                    }
                }
                RasterOutcome::IntrinsicFailure(reason) => {
                    self.fail_animated_pose(idx, req, reason);
                }
                RasterOutcome::FrameBudgetExhausted => {
                    if frame_area_before == self.max_raster_area_per_redraw {
                        self.fail_animated_pose(
                            idx,
                            req,
                            "animated pose exceeds the raster area limit per redraw",
                        );
                    } else {
                        // Partially-used frame (K04): keep Pending without poisoning
                        // negative cache so the next fresh frame succeeds.
                        break;
                    }
                }
            }
        }

        let pending_after = self
            .admitted
            .slots
            .iter()
            .filter(|(_, s)| *s == SlotState::Pending)
            .count();

        // Phase B — Mandatory-Drained-First, Per-Key-Capped, Terminating Optional HD Queue.
        if pending_after == 0 {
            if !self.hd_queue_populated {
                self.hd_queue_populated = true;
                for &(key, state) in &self.admitted.slots {
                    if state != SlotState::Ready {
                        continue;
                    }
                    let Some(&req) = req_by_key.get(&key) else {
                        continue;
                    };
                    let Some(entry) = self.animated_cache.get(&key) else {
                        continue;
                    };
                    let want = Self::target_density(req.model, desired, self.gpu_tier);
                    if want > 1 && entry.density != want && entry.hd_settled_gen < self.quality_gen
                    {
                        self.hd_queue.push_back(key);
                    }
                }
                self.hd_passes_remaining = if !self.hd_queue.is_empty() { 2 } else { 0 };
            }

            if !self.hd_queue.is_empty() && self.hd_passes_remaining > 0 {
                // Transition-redraw guard (L05, M05): if Phase A spent frame budget
                // on this redraw and cannot even start the first feasible HD item,
                // keep `hd_passes_remaining` unchanged so Phase B gets fresh frames.
                let transition_blocked = pending_before > 0
                    && (work_units_rem == 0 || frame_area_rem == 0 || {
                        self.hd_queue.front().is_some_and(|front_key| {
                            if let (Some(&req), Some(entry)) = (
                                req_by_key.get(front_key),
                                self.animated_cache.get(front_key),
                            ) {
                                let want = Self::target_density(req.model, desired, self.gpu_tier);
                                let lw = entry.base.rect.x1 - entry.base.rect.x0;
                                let lh = entry.base.rect.y1 - entry.base.rect.y0;
                                let old_hd_px = entry.hd_plane.map_or(0, |p| p.px);
                                let assembled_tris = req.model.assembled_triangles();
                                let origin = req.model.raster_origin.max(req.model.size as i32 + 1);
                                let best_d = ((entry.density + 1)..=want).rev().find(|&d| {
                                    let new_hd_px =
                                        (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
                                    assembled_tris <= self.max_tri_rasters_per_redraw
                                        && new_hd_px <= self.max_new_raster_px_per_redraw
                                        && Raster::scratch_fits(origin, false, d)
                                        && self
                                            .retained_px
                                            .saturating_sub(old_hd_px)
                                            .saturating_add(self.outstanding_reserved_px)
                                            .saturating_add(new_hd_px)
                                            <= self.max_animated_pixels
                                });
                                if let Some(d) = best_d {
                                    let new_hd_px =
                                        (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
                                    tris_rem < assembled_tris || output_px_rem < new_hd_px
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        })
                    });

                if !transition_blocked {
                    self.hd_passes_remaining -= 1;
                    while let Some(key) = self.hd_queue.pop_front() {
                        let Some(&req) = req_by_key.get(&key) else {
                            continue;
                        };
                        let Some(&entry) = self.animated_cache.get(&key) else {
                            continue;
                        };
                        let want = Self::target_density(req.model, desired, self.gpu_tier);
                        if want <= 1
                            || entry.density == want
                            || entry.hd_settled_gen >= self.quality_gen
                        {
                            continue;
                        }
                        let assembled_tris = req.model.assembled_triangles();
                        let lw = entry.base.rect.x1 - entry.base.rect.x0;
                        let lh = entry.base.rect.y1 - entry.base.rect.y0;
                        let old_hd_px = entry.hd_plane.map_or(0, |p| p.px);
                        let origin = req.model.raster_origin.max(req.model.size as i32 + 1);

                        // Highest missing density d in (entry.density + 1..=want) fitting
                        // fresh-frame & L04 incremental retained limits simultaneously.
                        let best_d = ((entry.density + 1)..=want).rev().find(|&d| {
                            let new_hd_px =
                                (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
                            assembled_tris <= self.max_tri_rasters_per_redraw
                                && new_hd_px <= self.max_new_raster_px_per_redraw
                                && Raster::scratch_fits(origin, false, d)
                                && self
                                    .retained_px
                                    .saturating_sub(old_hd_px)
                                    .saturating_add(self.outstanding_reserved_px)
                                    .saturating_add(new_hd_px)
                                    <= self.max_animated_pixels
                        });
                        let Some(d) = best_d else {
                            if let Some(e) = self.animated_cache.get_mut(&key) {
                                e.hd_settled_gen = self.quality_gen;
                            }
                            continue;
                        };
                        let new_hd_px = (lw * usize::from(d)).saturating_mul(lh * usize::from(d));
                        if work_units_rem == 0
                            || tris_rem < assembled_tris
                            || output_px_rem < new_hd_px
                            || frame_area_rem == 0
                        {
                            if self.hd_passes_remaining > 0 {
                                self.hd_queue.push_front(key);
                            } else if let Some(e) = self.animated_cache.get_mut(&key) {
                                e.hd_settled_gen = self.quality_gen;
                            }
                            break;
                        }
                        let frame_area_before = frame_area_rem;
                        work_units_rem -= 1;
                        tris_rem = tris_rem.saturating_sub(assembled_tris);
                        match raster_animated_hd_metered(
                            req,
                            d,
                            entry.base.rect,
                            &mut frame_area_rem,
                            self.max_pose_raster_area,
                            &mut output_px_rem,
                        ) {
                            RasterOutcome::Ok(hd_img) => {
                                let actual_hd_px =
                                    (hd_img.w as usize).saturating_mul(hd_img.h as usize);
                                // Exact incremental L04 guard (never double-counting 1× base).
                                if self
                                    .retained_px
                                    .saturating_sub(old_hd_px)
                                    .saturating_add(self.outstanding_reserved_px)
                                    .saturating_add(actual_hd_px)
                                    <= self.max_animated_pixels
                                {
                                    let reuse = entry
                                        .hd_plane
                                        .map(|p| p.rgba_id)
                                        .or_else(|| self.animated_free_rgba.last().copied());
                                    let used_free = entry.hd_plane.is_none() && reuse.is_some();
                                    if let Some(rgba_id) = scene.put_rgba_scaled_owned(
                                        reuse,
                                        hd_img.w,
                                        hd_img.h,
                                        d,
                                        hd_img.rgba,
                                        Some(hd_img.indices),
                                    ) {
                                        if used_free {
                                            self.animated_free_rgba.pop();
                                        }
                                        self.retained_px = self
                                            .retained_px
                                            .saturating_sub(old_hd_px)
                                            .saturating_add(actual_hd_px);
                                        if let Some(e) = self.animated_cache.get_mut(&key) {
                                            e.hd_plane = Some(HdPlane {
                                                rgba_id,
                                                px: actual_hd_px,
                                            });
                                            e.density = d;
                                            e.hd_used = now;
                                            e.hd_settled_gen = self.quality_gen;
                                        }
                                    } else if let Some(e) = self.animated_cache.get_mut(&key) {
                                        e.hd_settled_gen = self.quality_gen;
                                    }
                                } else if let Some(e) = self.animated_cache.get_mut(&key) {
                                    e.hd_settled_gen = self.quality_gen;
                                }
                            }
                            RasterOutcome::FrameBudgetExhausted => {
                                if frame_area_before < self.max_raster_area_per_redraw
                                    && self.hd_passes_remaining > 0
                                {
                                    self.hd_queue.push_front(key);
                                } else if let Some(e) = self.animated_cache.get_mut(&key) {
                                    e.hd_settled_gen = self.quality_gen;
                                }
                                break;
                            }
                            RasterOutcome::IntrinsicFailure(_) => {
                                if let Some(e) = self.animated_cache.get_mut(&key) {
                                    e.hd_settled_gen = self.quality_gen;
                                }
                                continue;
                            }
                        }
                    }
                }
            }

            // Deterministic terminal settlement drain & full-admitted sweep (L05, M05).
            if self.hd_queue_populated && self.hd_passes_remaining == 0 {
                while let Some(key) = self.hd_queue.pop_front() {
                    if let Some(e) = self.animated_cache.get_mut(&key) {
                        e.hd_settled_gen = self.quality_gen;
                    }
                }
                for &(key, state) in &self.admitted.slots {
                    if state == SlotState::Ready
                        && let Some(e) = self.animated_cache.get_mut(&key)
                    {
                        e.hd_settled_gen = self.quality_gen;
                    }
                }
            }
        }

        // Stall cutoff (`consecutive_no_progress >= 2`).
        let transitioned_to_phase_b =
            pending_before > 0 && pending_after == 0 && !self.hd_queue.is_empty();
        let made_progress = pending_after < pending_before
            || self.hd_passes_remaining < hd_passes_before
            || transitioned_to_phase_b;
        if made_progress {
            self.consecutive_no_progress = 0;
        } else if pending_after > 0 || (!self.hd_queue.is_empty() && self.hd_passes_remaining > 0) {
            self.consecutive_no_progress = self.consecutive_no_progress.saturating_add(1);
            if self.consecutive_no_progress >= 2 {
                self.stalled_view_gen = Some(view_gen);
                while let Some(key) = self.hd_queue.pop_front() {
                    if let Some(e) = self.animated_cache.get_mut(&key) {
                        e.hd_settled_gen = self.quality_gen;
                    }
                }
                self.hd_passes_remaining = 0;
            }
        }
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

/// View-only projection (without body rotation), mapping world-aligned
/// Y-up/+Z-forward coordinates into pixels.
fn view_projection_for(size: u32) -> Mat3 {
    let q = voxel::VoxelQuirks::default();
    let rows = voxel::view(&q).0;
    let [x, y, z] = rows.map(|[a, b, c, _]| Vec3::new(b, c, a));
    Mat3::from_cols(x, -y, z).transpose() * size as f32
}

fn view_projection(model: &Model) -> Mat3 {
    view_projection_for(model.size)
}

/// Projects the swept normalized 3D AABB across all 32 body headings to compute
/// proven enclosing 1× projected bounds (`raster_origin`, `max_body_w_1x`,
/// `max_body_h_1x`, `max_shadow_w_1x`, `max_shadow_h_1x`).
pub(super) fn compute_enclosing_bounds(
    size: u32,
    yaw: f32,
    shadow: bool,
    norm_min: Vec3,
    norm_max: Vec3,
) -> Result<EnclosingBounds> {
    if !norm_min.is_finite() || !norm_max.is_finite() {
        return Err("non-finite animation bounds");
    }
    let view_proj = view_projection_for(size);
    let yaw_rad = f64::from(yaw).to_radians();
    let corners = [
        Vec3::new(norm_min.x, norm_min.y, norm_min.z),
        Vec3::new(norm_max.x, norm_min.y, norm_min.z),
        Vec3::new(norm_min.x, norm_max.y, norm_min.z),
        Vec3::new(norm_max.x, norm_max.y, norm_min.z),
        Vec3::new(norm_min.x, norm_min.y, norm_max.z),
        Vec3::new(norm_max.x, norm_min.y, norm_max.z),
        Vec3::new(norm_min.x, norm_max.y, norm_max.z),
        Vec3::new(norm_max.x, norm_max.y, norm_max.z),
    ];
    let shadow_corners = [
        Vec3::new(norm_min.x, 0.0, norm_min.z),
        Vec3::new(norm_max.x, 0.0, norm_min.z),
        Vec3::new(norm_min.x, 0.0, norm_max.z),
        Vec3::new(norm_max.x, 0.0, norm_max.z),
    ];

    let mut max_abs = 0.0f32;
    let mut max_body_span_x = 0.0f32;
    let mut max_body_span_y = 0.0f32;
    let mut max_shadow_span_x = 0.0f32;
    let mut max_shadow_span_y = 0.0f32;

    for dir in 0..32u16 {
        let angle = (voxel::body_angle(dir * 2048) - yaw_rad) as f32;
        let rot = Mat3::from_rotation_y(angle);
        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
        for c in corners {
            let p = view_proj * (rot * c);
            max_abs = max_abs.max(p.x.abs()).max(p.y.abs());
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_y = min_y.min(p.y);
            max_y = max_y.max(p.y);
        }
        max_body_span_x = max_body_span_x.max(max_x - min_x);
        max_body_span_y = max_body_span_y.max(max_y - min_y);
        if shadow {
            let (mut smin_x, mut smax_x) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut smin_y, mut smax_y) = (f32::INFINITY, f32::NEG_INFINITY);
            for c in shadow_corners {
                let p = view_proj * (rot * c);
                max_abs = max_abs.max(p.x.abs()).max(p.y.abs());
                smin_x = smin_x.min(p.x);
                smax_x = smax_x.max(p.x);
                smin_y = smin_y.min(p.y);
                smax_y = smax_y.max(p.y);
            }
            max_shadow_span_x = max_shadow_span_x.max(smax_x - smin_x);
            max_shadow_span_y = max_shadow_span_y.max(smax_y - smin_y);
        }
    }
    if !max_abs.is_finite()
        || !max_body_span_x.is_finite()
        || !max_body_span_y.is_finite()
        || !max_shadow_span_x.is_finite()
        || !max_shadow_span_y.is_finite()
    {
        return Err("non-finite projected bounds");
    }
    let raster_origin = (max_abs.ceil() as i32 + 2).max(size as i32 + 1);
    if !Raster::scratch_fits(raster_origin, false, 1) {
        return Err("model raster scratch limit exceeded");
    }
    let grid_max = (2 * raster_origin as usize).max(1);
    let max_body_w_1x = (max_body_span_x.ceil() as usize + 2).clamp(1, grid_max);
    let max_body_h_1x = (max_body_span_y.ceil() as usize + 2).clamp(1, grid_max);
    let (max_shadow_w_1x, max_shadow_h_1x) = if shadow {
        (
            (max_shadow_span_x.ceil() as usize + 2).clamp(1, grid_max),
            (max_shadow_span_y.ceil() as usize + 2).clamp(1, grid_max),
        )
    } else {
        (0, 0)
    };
    Ok(EnclosingBounds {
        raster_origin,
        max_body_w_1x,
        max_body_h_1x,
        max_shadow_w_1x,
        max_shadow_h_1x,
    })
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

#[derive(Clone, Debug)]
struct Image {
    w: u32,
    h: u32,
    offset: [i32; 2],
    rgba: Vec<u8>,
    indices: Vec<u8>,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    static HD_RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Raster {
    #[cfg(test)]
    fn new(model: &Model, shadow: bool) -> Self {
        Self::with_density(model, shadow, 1).expect("1x scratch always fits")
    }

    fn scratch_fits(origin: i32, shadow: bool, density: u8) -> bool {
        if origin <= 0 {
            return false;
        }
        let density = if shadow {
            1
        } else {
            usize::from(density.clamp(1, 4))
        };
        let aa = if shadow || density >= 2 { 1 } else { 2 };
        let total_scale = density * aa;
        let Some(stride) = (origin as usize)
            .checked_mul(2)
            .and_then(|n| n.checked_mul(total_scale))
        else {
            return false;
        };
        stride
            .checked_mul(stride)
            .and_then(|n| n.checked_mul(std::mem::size_of::<Sample>()))
            .is_some_and(|bytes| bytes <= MAX_SCRATCH_BYTES)
    }

    fn with_density(model: &Model, shadow: bool, density: u8) -> Result<Self> {
        // The feet are the origin. `raster_origin` encloses all static, articulated,
        // and swept animated excursions without clipping.
        let origin = model.raster_origin.max(model.size as i32 + 1);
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

    fn triangle_metered(
        &mut self,
        t: &Triangle,
        m: &Material,
        projection: Mat3,
        frame_area_remaining: &mut u64,
        pose_area_remaining: &mut u64,
    ) -> RasterOutcome<()> {
        let scale = self.total_scale as f32;
        let projected = t.vertices.map(|mut vertex| {
            if self.shadow {
                vertex.position.y = 0.;
            }
            let p = projection * vertex.position;
            let xy = (p.truncate() + self.origin as f32) * scale;
            xy.extend(p.z)
        });
        self.rasterize_projected_metered(
            t,
            m,
            projected,
            scale,
            frame_area_remaining,
            pose_area_remaining,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn triangle_transformed_metered(
        &mut self,
        t: &Triangle,
        m: &Material,
        view_proj: Mat3,
        part_rot: Mat3,
        part_trans: Vec3,
        frame_area_remaining: &mut u64,
        pose_area_remaining: &mut u64,
    ) -> RasterOutcome<()> {
        let scale = self.total_scale as f32;
        let projected = t.vertices.map(|vertex| {
            let mut wp = part_rot * vertex.position + part_trans;
            if self.shadow {
                wp.y = 0.;
            }
            let p = view_proj * wp;
            let xy = (p.truncate() + self.origin as f32) * scale;
            xy.extend(p.z)
        });
        self.rasterize_projected_metered(
            t,
            m,
            projected,
            scale,
            frame_area_remaining,
            pose_area_remaining,
        )
    }

    fn rasterize_projected_metered(
        &mut self,
        t: &Triangle,
        m: &Material,
        [a, b, c]: [Vec3; 3],
        scale: f32,
        frame_area_remaining: &mut u64,
        pose_area_remaining: &mut u64,
    ) -> RasterOutcome<()> {
        let (ab, ac) = (b - a, c - a);
        let normal = ab.cross(ac);
        if normal.z.abs() < 1e-6 {
            return RasterOutcome::Ok(());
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
        let area = u64::from(max.x - min.x) * u64::from(max.y - min.y);
        // Check single-pose cap FIRST (intrinsic failure), then frame cap SECOND (K04).
        if area > *pose_area_remaining {
            return RasterOutcome::IntrinsicFailure("model raster work limit exceeded");
        }
        if area > *frame_area_remaining {
            *frame_area_remaining = 0;
            return RasterOutcome::FrameBudgetExhausted;
        }
        *pose_area_remaining -= area;
        *frame_area_remaining -= area;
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
        RasterOutcome::Ok(())
    }

    fn triangle(
        &mut self,
        t: &Triangle,
        m: &Material,
        projection: Mat3,
        budget: &mut usize,
    ) -> Result<()> {
        let scale = self.total_scale as f32;
        let projected = t.vertices.map(|mut vertex| {
            if self.shadow {
                vertex.position.y = 0.;
            }
            let p = projection * vertex.position;
            let xy = (p.truncate() + self.origin as f32) * scale;
            xy.extend(p.z)
        });
        self.rasterize_projected(t, m, projected, scale, budget)
    }

    fn triangle_transformed(
        &mut self,
        t: &Triangle,
        m: &Material,
        view_proj: Mat3,
        part_rot: Mat3,
        part_trans: Vec3,
        budget: &mut usize,
    ) -> Result<()> {
        let scale = self.total_scale as f32;
        let projected = t.vertices.map(|vertex| {
            let mut wp = part_rot * vertex.position + part_trans;
            if self.shadow {
                wp.y = 0.;
            }
            let p = view_proj * wp;
            let xy = (p.truncate() + self.origin as f32) * scale;
            xy.extend(p.z)
        });
        self.rasterize_projected(t, m, projected, scale, budget)
    }

    fn rasterize_projected(
        &mut self,
        t: &Triangle,
        m: &Material,
        [a, b, c]: [Vec3; 3],
        scale: f32,
        budget: &mut usize,
    ) -> Result<()> {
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
        let mut unlimited = usize::MAX;
        self.finish_metered(canonical, &mut unlimited)
    }

    fn finish_metered(
        self,
        canonical: Option<CanonicalRect>,
        output_remaining: &mut usize,
    ) -> Option<(Image, CanonicalRect)> {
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
        // The entire rectangle is written even when every HD tap misses.
        // Debit on resolve, independently of admission into the pose cache.
        *output_remaining = output_remaining.checked_sub(w * h)?;
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if self.density > 1 {
            HD_RESOLVES.set(HD_RESOLVES.get() + 1);
        }
        let mut rgba = if self.shadow {
            Vec::new()
        } else {
            Vec::with_capacity(w * h * 4)
        };
        let mut indices = Vec::with_capacity(w * h);
        let n = (self.aa * self.aa) as u32;
        let mut covered = false;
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
                covered |= alpha != 0;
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
        // A finer sample grid can miss a thin surface that the 1× grid hit.
        // Keep the last usable plane instead of installing an empty upgrade.
        if !covered {
            return None;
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

#[derive(Clone, Debug)]
pub(super) struct BaseImages(Image, Option<Image>, CanonicalRect);

impl BaseImages {
    pub(super) fn pixels(&self) -> u64 {
        self.0.indices.len() as u64 + self.1.as_ref().map_or(0, |s| s.indices.len() as u64)
    }

    fn install(self, scene: &mut Scene) -> Result<BasePose> {
        let Self(body, shadow, rect) = self;
        let id = scene
            .put_rgba_scaled_owned(None, body.w, body.h, 1, body.rgba, Some(body.indices))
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
}

fn draw_base(scene: &mut Scene, model: &Model, heading: u16) -> Result<BasePose> {
    let mut budget = MAX_POSE_RASTER_AREA as usize;
    draw_base_images(model, heading, 0, 0, &mut budget)?.install(scene)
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

fn rasterize_articulated_parts(
    raster: &mut Raster,
    model: &Model,
    body: u16,
    turret: u16,
    elev_step: u8,
    budget: &mut usize,
) -> Result<()> {
    let view_proj = view_projection(model);
    let yaw_rad = f64::from(model.yaw).to_radians();
    let body_angle = (voxel::body_angle(body) - yaw_rad) as f32;
    let turret_angle = (voxel::body_angle(turret) - yaw_rad) as f32;
    let rot_body = Mat3::from_rotation_y(body_angle);
    let rot_turret = Mat3::from_rotation_y(turret_angle);
    let turret_origin = rot_body * Vec3::from(model.turret_offset);
    for t in &model.mesh.triangles {
        raster.triangle_transformed(
            t,
            &model.mesh.materials[t.material],
            view_proj,
            rot_body,
            Vec3::ZERO,
            budget,
        )?;
    }
    if let Some(turret_mesh) = &model.turret {
        for t in &turret_mesh.triangles {
            raster.triangle_transformed(
                t,
                &turret_mesh.materials[t.material],
                view_proj,
                rot_turret,
                turret_origin,
                budget,
            )?;
        }
    }
    if let Some(barrel_mesh) = &model.barrel {
        let barrel_origin = turret_origin + rot_turret * Vec3::from(model.barrel_offset);
        let rot_yaw = Mat3::from_rotation_y((-yaw_rad) as f32);
        let rot_barrel = Mat3::from_rotation_y(voxel::body_angle(turret) as f32)
            * Mat3::from_rotation_x(elev_pitch_rad(elev_step))
            * rot_yaw;
        for t in &barrel_mesh.triangles {
            raster.triangle_transformed(
                t,
                &barrel_mesh.materials[t.material],
                view_proj,
                rot_barrel,
                barrel_origin,
                budget,
            )?;
        }
    }
    Ok(())
}

fn draw_base_images(
    model: &Model,
    body: u16,
    turret: u16,
    elev_step: u8,
    budget: &mut usize,
) -> Result<BaseImages> {
    let canonical = voxel::facing32(body) == 0 && voxel::facing32(turret) == 0 && elev_step == 0;
    if canonical && let Some(rest) = model.prepared_rest.as_deref() {
        return Ok(rest.clone());
    }
    #[cfg(test)]
    if canonical {
        REST_RASTERS.set(REST_RASTERS.get() + 1);
    }
    let mut pass = |shadow| {
        let mut raster = Raster::with_density(model, shadow, 1)?;
        if model.is_articulated() {
            rasterize_articulated_parts(&mut raster, model, body, turret, elev_step, budget)?;
        } else {
            let projection = projection(body, model);
            for t in &model.mesh.triangles {
                raster.triangle(t, &model.mesh.materials[t.material], projection, budget)?;
            }
        }
        Ok::<_, &'static str>(raster.finish_with_rect(None))
    };
    let (body_img, rect) = pass(false)?.ok_or("no visible model pixels")?;
    let shadow_img = if model.shadow {
        pass(true)?.map(|(img, _)| img)
    } else {
        None
    };
    Ok(BaseImages(body_img, shadow_img, rect))
}

#[cfg(test)]
thread_local! {
    pub(super) static REST_RASTERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Canonical validation also pays for initializing and scanning the scratch
/// grids, even for an edge-on or fully transparent model.
pub(super) fn prepare_rest_pose(model: &Model, remaining: &mut usize) -> Result<BaseImages> {
    let origin = model.raster_origin.max(model.size as i32 + 1);
    if !Raster::scratch_fits(origin, false, 1) {
        return Err("model raster scratch limit exceeded");
    }
    let grid = (2 * origin as usize).pow(2);
    // The body uses 2×2 subsamples, the optional shadow uses one.
    let setup = grid * (4 + usize::from(model.shadow))
        + model.assembled_triangles() * (1 + usize::from(model.shadow));
    *remaining = remaining
        .checked_sub(setup)
        .ok_or("rest validation work budget exceeded")?;
    // Commit the actual bounding-box work before propagating even a late
    // shadow or visibility failure. Smaller poses can still use the remainder.
    let start = (*remaining).min(MAX_POSE_RASTER_AREA as usize);
    let mut budget = start;
    let result = draw_base_images(model, 0, 0, 0, &mut budget);
    *remaining -= start - budget;
    result
}

#[allow(clippy::too_many_arguments)]
fn rasterize_animated_triangles_metered(
    raster: &mut Raster,
    model: &Model,
    body_tris: &[Triangle],
    body_mats: &[Material],
    body: u16,
    turret: u16,
    elev_step: u8,
    frame_area_remaining: &mut u64,
    pose_area_remaining: &mut u64,
) -> RasterOutcome<()> {
    if !model.is_articulated() {
        let proj = projection(body, model);
        for t in body_tris {
            match raster.triangle_metered(
                t,
                &body_mats[t.material],
                proj,
                frame_area_remaining,
                pose_area_remaining,
            ) {
                RasterOutcome::Ok(()) => {}
                other => return other,
            }
        }
        return RasterOutcome::Ok(());
    }
    let view_proj = view_projection(model);
    let yaw_rad = f64::from(model.yaw).to_radians();
    let body_angle = (voxel::body_angle(body) - yaw_rad) as f32;
    let turret_angle = (voxel::body_angle(turret) - yaw_rad) as f32;
    let rot_body = Mat3::from_rotation_y(body_angle);
    let rot_turret = Mat3::from_rotation_y(turret_angle);
    let turret_origin = rot_body * Vec3::from(model.turret_offset);
    for t in body_tris {
        match raster.triangle_transformed_metered(
            t,
            &body_mats[t.material],
            view_proj,
            rot_body,
            Vec3::ZERO,
            frame_area_remaining,
            pose_area_remaining,
        ) {
            RasterOutcome::Ok(()) => {}
            other => return other,
        }
    }
    if let Some(turret_mesh) = &model.turret {
        for t in &turret_mesh.triangles {
            match raster.triangle_transformed_metered(
                t,
                &turret_mesh.materials[t.material],
                view_proj,
                rot_turret,
                turret_origin,
                frame_area_remaining,
                pose_area_remaining,
            ) {
                RasterOutcome::Ok(()) => {}
                other => return other,
            }
        }
    }
    if let Some(barrel_mesh) = &model.barrel {
        let barrel_origin = turret_origin + rot_turret * Vec3::from(model.barrel_offset);
        let rot_yaw = Mat3::from_rotation_y((-yaw_rad) as f32);
        let rot_barrel = Mat3::from_rotation_y(voxel::body_angle(turret) as f32)
            * Mat3::from_rotation_x(elev_pitch_rad(elev_step))
            * rot_yaw;
        for t in &barrel_mesh.triangles {
            match raster.triangle_transformed_metered(
                t,
                &barrel_mesh.materials[t.material],
                view_proj,
                rot_barrel,
                barrel_origin,
                frame_area_remaining,
                pose_area_remaining,
            ) {
                RasterOutcome::Ok(()) => {}
                other => return other,
            }
        }
    }
    RasterOutcome::Ok(())
}

fn evaluate_request_body<'a>(
    req: &'a AnimatedPoseRequest<'a>,
) -> Result<(Option<Vec<Triangle>>, &'a [Material])> {
    if let Some(rig) = &req.model.rig {
        let t = sample_time(req.key.frame_step, req.key.steps, req.duration_sec);
        let tris = rig.evaluate_pose_triangles(
            usize::from(req.key.clip_idx),
            t,
            Vec3::from(req.model.rig_centre),
            req.model.rig_inv_span,
        )?;
        Ok((Some(tris), &rig.materials))
    } else {
        Ok((None, &req.model.mesh.materials))
    }
}

fn raster_animated_base_metered(
    req: &AnimatedPoseRequest<'_>,
    frame_area_remaining: &mut u64,
    max_pose_area: u64,
    output_remaining: &mut usize,
) -> RasterOutcome<(Image, Option<Image>, CanonicalRect)> {
    let (deformed, mats) = match evaluate_request_body(req) {
        Ok(v) => v,
        Err(e) => return RasterOutcome::IntrinsicFailure(e),
    };
    let body_tris: &[Triangle] = deformed.as_deref().unwrap_or(&req.model.mesh.triangles);
    let mut pose_area_rem = max_pose_area;

    let mut body_raster = match Raster::with_density(req.model, false, 1) {
        Ok(r) => r,
        Err(e) => return RasterOutcome::IntrinsicFailure(e),
    };
    match rasterize_animated_triangles_metered(
        &mut body_raster,
        req.model,
        body_tris,
        mats,
        req.body,
        req.turret,
        req.key.elev_step,
        frame_area_remaining,
        &mut pose_area_rem,
    ) {
        RasterOutcome::Ok(()) => {}
        RasterOutcome::FrameBudgetExhausted => return RasterOutcome::FrameBudgetExhausted,
        RasterOutcome::IntrinsicFailure(e) => return RasterOutcome::IntrinsicFailure(e),
    }
    let Some((body_img, rect)) = body_raster.finish_metered(None, output_remaining) else {
        return RasterOutcome::IntrinsicFailure("no visible model pixels");
    };

    let shadow_img = if req.model.shadow {
        let mut shadow_raster = match Raster::with_density(req.model, true, 1) {
            Ok(r) => r,
            Err(e) => return RasterOutcome::IntrinsicFailure(e),
        };
        match rasterize_animated_triangles_metered(
            &mut shadow_raster,
            req.model,
            body_tris,
            mats,
            req.body,
            req.turret,
            req.key.elev_step,
            frame_area_remaining,
            &mut pose_area_rem,
        ) {
            RasterOutcome::Ok(()) => {}
            RasterOutcome::FrameBudgetExhausted => return RasterOutcome::FrameBudgetExhausted,
            RasterOutcome::IntrinsicFailure(e) => return RasterOutcome::IntrinsicFailure(e),
        }
        shadow_raster
            .finish_metered(None, output_remaining)
            .map(|(img, _)| img)
    } else {
        None
    };

    RasterOutcome::Ok((body_img, shadow_img, rect))
}

fn raster_animated_hd_metered(
    req: &AnimatedPoseRequest<'_>,
    density: u8,
    rect: CanonicalRect,
    frame_area_remaining: &mut u64,
    max_pose_area: u64,
    output_remaining: &mut usize,
) -> RasterOutcome<Image> {
    let (deformed, mats) = match evaluate_request_body(req) {
        Ok(v) => v,
        Err(e) => return RasterOutcome::IntrinsicFailure(e),
    };
    let body_tris: &[Triangle] = deformed.as_deref().unwrap_or(&req.model.mesh.triangles);
    let mut pose_area_rem = max_pose_area;
    let mut raster = match Raster::with_density(req.model, false, density) {
        Ok(r) => r,
        Err(e) => return RasterOutcome::IntrinsicFailure(e),
    };
    match rasterize_animated_triangles_metered(
        &mut raster,
        req.model,
        body_tris,
        mats,
        req.body,
        req.turret,
        req.key.elev_step,
        frame_area_remaining,
        &mut pose_area_rem,
    ) {
        RasterOutcome::Ok(()) => {}
        RasterOutcome::FrameBudgetExhausted => return RasterOutcome::FrameBudgetExhausted,
        RasterOutcome::IntrinsicFailure(e) => return RasterOutcome::IntrinsicFailure(e),
    }
    match raster.finish_metered(Some(rect), output_remaining) {
        Some((img, _)) => RasterOutcome::Ok(img),
        None => RasterOutcome::IntrinsicFailure("no visible model pixels"),
    }
}

fn draw_articulated_hd_body(
    model: &Model,
    body: u16,
    turret: u16,
    elev_step: u8,
    density: u8,
    rect: CanonicalRect,
    budget: &mut usize,
) -> std::result::Result<Image, HdError> {
    let mut raster =
        Raster::with_density(model, false, density).map_err(|_| HdError::Deterministic)?;
    rasterize_articulated_parts(&mut raster, model, body, turret, elev_step, budget)
        .map_err(|_| HdError::WorkLimit)?;
    raster
        .finish_with_rect(Some(rect))
        .map(|(img, _)| img)
        .ok_or(HdError::Deterministic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{
        ModelAnimations,
        mesh::{Mesh, Vertex},
    };
    use std::sync::Arc;

    fn test_model(
        id: usize,
        entry: usize,
        mesh: Arc<Mesh>,
        size: u32,
        shadow: bool,
        max_scale: u8,
    ) -> Model {
        let s2 = (size + 2) as usize;
        Model {
            id,
            layer: None,
            entry,
            mesh,
            prepared_rest: None,
            turret: None,
            barrel: None,
            turret_offset: [0.0; 3],
            barrel_offset: [0.0; 3],
            rig: None,
            rig_centre: [0.0; 3],
            rig_inv_span: 1.0,
            animations: ModelAnimations::default(),
            size,
            yaw: 0.0,
            shadow,
            ground_anchor: false,
            max_scale,
            raster_origin: size as i32 + 1,
            max_body_w_1x: s2,
            max_body_h_1x: s2,
            max_shadow_w_1x: if shadow { s2 } else { 0 },
            max_shadow_h_1x: if shadow { s2 } else { 0 },
        }
    }

    #[test]
    fn nearest_surface_wins_in_both_orders_and_work_is_bounded() {
        let model = test_model(0, 1, Arc::new(Mesh::default()), 24, false, 1);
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
        let model = test_model(
            0,
            1,
            Arc::new(Mesh {
                triangles: vec![tri],
                materials: vec![Material::default()],
            }),
            24,
            true,
            2,
        );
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
        let probe_model = test_model(0, 1, Arc::new(Mesh::default()), 64, false, 4);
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

    #[test]
    fn articulated_model_distinguishes_body_turret_and_elevation_and_bounds_lru_cache() {
        let make_tri = |pts: [[f32; 3]; 3], colour: Vec4| Triangle {
            material: 0,
            vertices: pts.map(|[x, y, z]| Vertex {
                position: Vec3::new(x, y, z),
                uv: Vec2::ZERO,
                colour,
            }),
        };
        // Asymmetric body wedge, green turret fin along +Z, blue barrel rod along +Z.
        let body_mesh = Arc::new(Mesh {
            triangles: vec![make_tri(
                [[-0.35, 0.0, -0.35], [0.35, 0.0, -0.35], [0.0, 0.15, 0.45]],
                Vec4::new(0.8, 0.2, 0.2, 1.0),
            )],
            materials: vec![Material::default()],
        });
        let turret_mesh = Arc::new(Mesh {
            triangles: vec![make_tri(
                [[-0.18, 0.0, -0.1], [0.18, 0.0, -0.1], [0.0, 0.2, 0.35]],
                Vec4::new(0.2, 0.9, 0.2, 1.0),
            )],
            materials: vec![Material::default()],
        });
        let barrel_mesh = Arc::new(Mesh {
            triangles: vec![make_tri(
                [[-0.06, 0.0, 0.0], [0.06, 0.0, 0.0], [0.0, 0.08, 0.55]],
                Vec4::new(0.2, 0.3, 1.0, 1.0),
            )],
            materials: vec![Material::default()],
        });
        let model = Model {
            turret: Some(turret_mesh),
            barrel: Some(barrel_mesh),
            turret_offset: [0.0, 0.18, 0.0],
            barrel_offset: [0.0, 0.08, 0.15],
            ..test_model(7, 8, body_mesh, 32, true, 1)
        };
        assert!(model.is_articulated());
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        let snapshot = |scene: &Scene, p: Pose| {
            (
                p.body.1,
                scene.images[p.body.0 as usize].width(),
                scene.images[p.body.0 as usize].height(),
                scene.rgb_indices(p.body.0).unwrap().to_vec(),
            )
        };

        let p_base = poses
            .get_articulated_scaled(&mut scene, &model, 0, 0, voxel::ELEVATION_LEVEL, 1, 1)
            .unwrap();
        assert!(p_base.shadow.is_some());
        let p_turret = poses
            .get_articulated_scaled(&mut scene, &model, 0, 16384, voxel::ELEVATION_LEVEL, 1, 1)
            .unwrap();
        let p_elev = poses
            .get_articulated_scaled(&mut scene, &model, 0, 16384, 4096, 1, 1)
            .unwrap();
        let p_body = poses
            .get_articulated_scaled(
                &mut scene,
                &model,
                16384,
                16384,
                voxel::ELEVATION_LEVEL,
                1,
                1,
            )
            .unwrap();

        let s_base = snapshot(&scene, p_base);
        let s_turret = snapshot(&scene, p_turret);
        let s_elev = snapshot(&scene, p_elev);
        let s_body = snapshot(&scene, p_body);
        assert_ne!(s_base, s_turret, "rotating turret must change pixels");
        assert_ne!(s_turret, s_elev, "elevating barrel must change pixels");
        assert_ne!(s_turret, s_body, "rotating body must change pixels");

        // Cache hit reuses the exact same scene image ID.
        let p_hit = poses
            .get_articulated_scaled(&mut scene, &model, 0, 16384, 4096, 1, 2)
            .unwrap();
        assert_eq!(p_hit.body, p_elev.body);

        // Retiring stale entries frees older poses while retaining recently used ones.
        poses.retire(&mut scene, |used| used < 2);
        assert_eq!(poses.articulated_cache.len(), 1);
        assert!(!poses.articulated_free_rgba.is_empty());
        assert!(!poses.articulated_free_shadow.is_empty());

        // Bounded LRU eviction: inserting more than MAX_ARTICULATED_POSES across ticks
        // keeps cache size <= MAX_ARTICULATED_POSES and recycles scene slots.
        let mut tick = 10u64;
        for b in 0..32u16 {
            for t in 0..18u16 {
                let pose = poses
                    .get_articulated_scaled(
                        &mut scene,
                        &model,
                        b * 2048,
                        t * 2048,
                        voxel::ELEVATION_LEVEL,
                        1,
                        tick,
                    )
                    .unwrap();
                assert!(scene.images[pose.body.0 as usize].width() > 0);
                tick += 1;
            }
        }
        assert!(
            poses.articulated_cache.len() <= MAX_ARTICULATED_POSES,
            "articulated cache grew past bound: {}",
            poses.articulated_cache.len()
        );
        assert!(
            poses.articulated_pixels <= MAX_ARTICULATED_PIXELS,
            "articulated pixel budget exceeded: {}",
            poses.articulated_pixels
        );
    }

    #[test]
    fn articulated_barrel_pitch_elevates_upward_for_all_model_yaws() {
        let make_tri = |pts: [Vec3; 3], colour: Vec4| Triangle {
            material: 0,
            vertices: pts.map(|position| Vertex {
                position,
                uv: Vec2::ZERO,
                colour,
            }),
        };
        let min_blue_screen_y = |scene: &Scene, pose: Pose| -> i32 {
            let id = pose.body.0;
            let w = scene.images[id as usize].width() as usize;
            let h = scene.images[id as usize].height() as usize;
            let mask = scene.images[id as usize].pixels();
            let rgb = scene.rgb_indices(id).unwrap();
            let mut min_y = None;
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if mask[i] != 0 && rgb[i][2] > rgb[i][0].saturating_add(60) {
                        min_y = Some(min_y.map_or(y as i32, |m: i32| m.min(y as i32)));
                    }
                }
            }
            pose.body.1[1] + min_y.expect("barrel must produce visible blue pixels")
        };

        let mut baseline_up: Option<i32> = None;
        for (i, yaw) in [0.0f32, 90.0, -90.0, 180.0].into_iter().enumerate() {
            // Author the barrel pointing along `+Z` rotated by `+yaw`, so `-yaw`
            // brings it back to canonical `+Z`-forward before pitching upward.
            let authored_rot = Mat3::from_rotation_y(yaw.to_radians());
            let body_pts = [
                Vec3::new(-0.12, 0.0, -0.12),
                Vec3::new(0.12, 0.0, -0.12),
                Vec3::new(0.0, 0.08, 0.12),
            ]
            .map(|p| authored_rot * p);
            let barrel_pts = [
                Vec3::new(-0.08, 0.0, 0.0),
                Vec3::new(0.08, 0.0, 0.0),
                Vec3::new(0.0, 0.06, 0.8),
            ]
            .map(|p| authored_rot * p);
            let model = Model {
                barrel: Some(Arc::new(Mesh {
                    triangles: vec![make_tri(barrel_pts, Vec4::new(0.1, 0.2, 1.0, 1.0))],
                    materials: vec![Material::default()],
                })),
                turret_offset: [0.0, 0.05, 0.0],
                yaw,
                ..test_model(
                    i,
                    i + 1,
                    Arc::new(Mesh {
                        triangles: vec![make_tri(body_pts, Vec4::new(0.9, 0.1, 0.1, 1.0))],
                        materials: vec![Material::default()],
                    }),
                    40,
                    false,
                    1,
                )
            };
            let mut scene = Scene::default();
            let mut poses = Poses::default();
            for turret in [0u16, 16384u16] {
                let level_pose = poses
                    .get_articulated_scaled(
                        &mut scene,
                        &model,
                        0,
                        turret,
                        voxel::ELEVATION_LEVEL,
                        1,
                        1,
                    )
                    .unwrap();
                let up_pose = poses
                    .get_articulated_scaled(&mut scene, &model, 0, turret, 0, 1, 1)
                    .unwrap();
                let level_y = min_blue_screen_y(&scene, level_pose);
                let up_y = min_blue_screen_y(&scene, up_pose);
                assert!(
                    up_y < level_y - 8 && up_y < -10,
                    "yaw={yaw}, turret={turret}: elevated barrel tip must pitch upward above center (level_y={level_y}, up_y={up_y})"
                );
                if turret == 0 {
                    if let Some(expected) = baseline_up {
                        assert!(
                            (up_y - expected).abs() <= 1,
                            "yaw={yaw} elevated tip y={up_y} diverged from yaw=0 baseline {expected}"
                        );
                    } else {
                        baseline_up = Some(up_y);
                    }
                }
            }
        }
    }

    fn unit_tri_model(
        id: usize,
        size: u32,
        shadow: bool,
        max_scale: u8,
        tri_count: usize,
    ) -> Model {
        let tri = Triangle {
            material: 0,
            vertices: [[-0.4, 0.0, -0.4], [0.4, 0.0, -0.4], [0.0, 0.5, 0.4]].map(|[x, y, z]| {
                Vertex {
                    position: Vec3::new(x, y, z),
                    uv: Vec2::ZERO,
                    colour: Vec4::new(0.2, 0.8, 0.3, 1.0),
                }
            }),
        };
        let mesh = Arc::new(Mesh {
            triangles: vec![tri; tri_count],
            materials: vec![Material::default()],
        });
        test_model(id, id + 1, mesh, size, shadow, max_scale)
    }

    impl Model {
        /// Small synthetic model for map-view admission tests.
        pub(crate) fn test_triangle(id: usize) -> Self {
            unit_tri_model(id, 32, true, 1, 1)
        }
    }

    impl Poses {
        pub(crate) fn limit_animated_for_test(&mut self, slots: usize, work: usize) {
            self.max_animated_poses = slots;
            self.max_work_units_per_redraw = work;
        }
    }

    #[test]
    fn lazy_legacy_rest_shares_setup_and_failed_raster_work_across_ids() {
        let first = unit_tri_model(1, 16, true, 1, 2);
        let second = Model {
            id: 2,
            ..first.clone()
        };
        let third = Model {
            id: 3,
            ..first.clone()
        };
        let mut probe = 100_000;
        prepare_rest_pose(&first, &mut probe).unwrap();
        let cost = 100_000 - probe;
        // One complete pose and all but the last shadow triangle of another.
        let mut poses = Poses {
            legacy_rest_samples: 2 * cost - 1,
            ..Poses::default()
        };
        let mut scene = Scene::default();
        REST_RASTERS.set(0);
        let ready = poses.ensure_pinned_rest(&mut scene, &first).unwrap();
        assert_eq!(poses.legacy_rest_samples, cost - 1);
        assert!(poses.ensure_pinned_rest(&mut scene, &second).is_none());
        let left = poses.legacy_rest_samples;
        assert!(left < cost - 1 - (20 * 17 * 17 + 4));
        assert!(poses.ensure_pinned_rest(&mut scene, &second).is_none());
        assert!(poses.ensure_pinned_rest(&mut scene, &third).is_none());
        assert_eq!(poses.legacy_rest_samples, left);
        assert_eq!(poses.get(&mut scene, &first, 0).unwrap().body, ready.body);
        assert_eq!(REST_RASTERS.get(), 2);

        // A validated fallback is independent of the exhausted legacy pool.
        let mut required = Model { id: 4, ..first };
        required.prepared_rest = Some(Arc::new(prepare_rest_pose(&required, &mut probe).unwrap()));
        assert!(poses.ensure_pinned_rest(&mut scene, &required).is_some());
        assert_eq!(poses.legacy_rest_samples, left);
        assert_eq!(REST_RASTERS.get(), 3);
    }

    #[test]
    fn pinned_rest_pose_survives_retire_clear_and_tier2_eviction() {
        let model = unit_tri_model(1, 32, true, 2, 1);
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        let rest = poses.ensure_pinned_rest(&mut scene, &model).unwrap();
        assert!(scene.images[rest.body.0 as usize].width() > 0);
        assert!(rest.shadow.is_some());

        let key = AnimatedKey::new(&model, 0, 0, 4, 0, 0, voxel::ELEVATION_LEVEL);
        let req = AnimatedPoseRequest {
            key,
            model: &model,
            body: 0,
            turret: 0,
            duration_sec: 1.0,
        };
        poses.service_animated_frame(&mut scene, &[req], 1, 2, 1);
        assert_eq!(poses.animated_density(key), Some(2));
        poses.evict_for_tier(&mut scene, GpuDegradeTier::Tier2);
        assert!(!poses.has_pending_redraw());
        assert_eq!(poses.retained_animated_px(), 0);
        // Pinned rest stays valid and is returned by lookup_animated at Tier2+.
        let fallback = poses.lookup_animated(&mut scene, &model, key).unwrap();
        assert_eq!(fallback.body, rest.body);
        assert!(scene.images[rest.body.0 as usize].width() > 0);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn empty_hd_resolve_spends_output_allowance_without_retaining_pixels() {
        let pack = crate::art::tests::thin_endpoint_pack();
        let first = crate::art::tests::thin_endpoint_request(&pack);
        // Turret facing distinguishes the keys but leaves this body unchanged.
        let mut second = first;
        second.turret = 16384;
        second.key.turret_dir32 = voxel::facing32(second.turret);
        assert_ne!(first.key, second.key);
        let requests = [first, second];
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        poses.service_animated_frame(&mut scene, &requests, 1, 1, 1);
        let rect = poses.animated_cache[&first.key].base.rect;
        assert_eq!(rect, poses.animated_cache[&second.key].base.rect);
        let retained = poses.retained_animated_px();
        poses.max_new_raster_px_per_redraw = (rect.x1 - rect.x0) * (rect.y1 - rect.y0) * 16;
        HD_RESOLVES.set(0);
        poses.service_animated_frame(&mut scene, &requests, 1, 4, 2);
        assert_eq!(HD_RESOLVES.get(), 1);
        assert_eq!(poses.retained_animated_px(), retained);
        assert!(poses.animated_hd_settled(first.key));
        assert!(!poses.animated_hd_settled(second.key));
        assert_eq!(poses.hd_queue, VecDeque::from([second.key]));
        assert!(poses.has_pending_redraw());

        poses.service_animated_frame(&mut scene, &requests, 1, 4, 3);
        assert_eq!(HD_RESOLVES.get(), 2);
        assert_eq!(poses.retained_animated_px(), retained);
        assert!(!poses.has_pending_redraw());
        for request in requests {
            assert!(poses.animated_hd_settled(request.key));
            assert_eq!(poses.animated_density(request.key), Some(1));
        }
    }

    #[test]
    fn oversized_animation_sweep_warns_once_and_uses_pinned_rest_without_retry() {
        // A small triangle sweeping across X can fit at rest while its
        // projected body and shadow together exceed a full redraw's budget.
        let half_span = Vec3::new(2.2, 0.3, 0.4);
        let bounds = compute_enclosing_bounds(128, 0.0, true, -half_span, half_span).unwrap();
        let model = Model {
            raster_origin: bounds.raster_origin,
            max_body_w_1x: bounds.max_body_w_1x,
            max_body_h_1x: bounds.max_body_h_1x,
            max_shadow_w_1x: bounds.max_shadow_w_1x,
            max_shadow_h_1x: bounds.max_shadow_h_1x,
            ..unit_tri_model(6, 128, true, 1, 1)
        };
        assert!(model.est_base_px() > MAX_NEW_ANIM_RASTER_PIXELS_PER_REDRAW);
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        let rest = poses.ensure_pinned_rest(&mut scene, &model).unwrap();
        for step in 0..2 {
            let body = 8192;
            let key = AnimatedKey::new(&model, 0, step, 2, body, 0, voxel::ELEVATION_LEVEL);
            let req = AnimatedPoseRequest {
                key,
                model: &model,
                body,
                turret: 0,
                duration_sec: 1.0,
            };
            let generation = u64::from(step) + 1;
            poses.service_animated_frame(&mut scene, &[req], generation, 1, generation);
            assert_eq!(poses.admitted_frame().slots, [(key, SlotState::Failed)]);
            assert!(!poses.has_pending_redraw());
            assert_eq!(poses.outstanding_reserved_px, 0);
            let pose = poses.lookup_animated(&mut scene, &model, key).unwrap();
            assert_eq!(pose.body, rest.body);
            assert_eq!(pose.shadow, rest.shadow);
            if step == 0 {
                let warning = poses.warning.take().unwrap();
                assert!(
                    warning.contains(&format!("entry 7 could not draw facing {}", key.body_dir32))
                );
                assert!(warning.contains("output pixel limit per redraw"));
                assert!(warning.contains("using pinned rest pose"));
            } else {
                assert!(poses.warning.is_none());
            }
        }
    }

    #[test]
    fn k04_dual_counter_area_exhaustion_defers_pending_without_poisoning_negative_cache() {
        let model = unit_tri_model(2, 32, false, 2, 4);
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        // Force a tiny frame area budget so the second pose hits FrameBudgetExhausted
        // on a partially-used frame, while single-pose area cap stays generous.
        let k0 = AnimatedKey::new(&model, 0, 0, 4, 0, 0, voxel::ELEVATION_LEVEL);
        let k1 = AnimatedKey::new(&model, 0, 1, 4, 0, 0, voxel::ELEVATION_LEVEL);
        let reqs = [
            AnimatedPoseRequest {
                key: k0,
                model: &model,
                body: 0,
                turret: 0,
                duration_sec: 1.0,
            },
            AnimatedPoseRequest {
                key: k1,
                model: &model,
                body: 0,
                turret: 0,
                duration_sec: 1.0,
            },
        ];
        // Measure exact single-pose area by probing one pose.
        let mut probe_area = MAX_ANIM_RASTER_AREA_PER_REDRAW;
        let mut probe_output = MAX_NEW_ANIM_RASTER_PIXELS_PER_REDRAW;
        assert!(matches!(
            raster_animated_base_metered(
                &reqs[0],
                &mut probe_area,
                MAX_POSE_RASTER_AREA,
                &mut probe_output
            ),
            RasterOutcome::Ok(_)
        ));
        let one_pose_area = MAX_ANIM_RASTER_AREA_PER_REDRAW - probe_area;
        assert!(one_pose_area > 10);
        // Set frame area to 1.5× one pose: k0 finishes, k1 exhausts partially-used frame!
        poses.max_raster_area_per_redraw = one_pose_area + one_pose_area / 2;
        poses.service_animated_frame(&mut scene, &reqs, 10, 1, 1);
        assert_eq!(poses.admitted_frame().slots[0], (k0, SlotState::Ready));
        assert_eq!(poses.admitted_frame().slots[1], (k1, SlotState::Pending));
        assert!(!poses.animated_failed_set.contains(&k1));
        assert!(poses.warning.is_none());
        assert!(poses.has_pending_redraw());

        // Next fresh redraw finishes k1 cleanly!
        poses.service_animated_frame(&mut scene, &reqs, 10, 1, 2);
        assert_eq!(poses.admitted_frame().slots[1], (k1, SlotState::Ready));
        assert!(!poses.has_pending_redraw());

        // Intrinsic failure (> single-pose area cap) marks Failed immediately.
        let k2 = AnimatedKey::new(&model, 0, 2, 4, 0, 0, voxel::ELEVATION_LEVEL);
        let req_fail = AnimatedPoseRequest { key: k2, ..reqs[0] };
        poses.max_pose_raster_area = 1;
        poses.max_raster_area_per_redraw = MAX_ANIM_RASTER_AREA_PER_REDRAW;
        poses.service_animated_frame(&mut scene, &[req_fail], 11, 1, 3);
        assert_eq!(poses.admitted_frame().slots[0], (k2, SlotState::Failed));
        assert!(poses.animated_failed_set.contains(&k2));
        assert!(!poses.has_pending_redraw());
    }

    #[test]
    fn m05_l05_m08_mandatory_drained_first_hd_termination_and_4x_to_2x_release() {
        // 5 poses at 2× requested, triangle cap allowing 2 shadowed poses/redraw (M05).
        let model_hd = unit_tri_model(3, 24, true, 4, 12);
        let model_1x = unit_tri_model(4, 24, false, 1, 4);
        let mut scene = Scene::default();
        // Each shadowed model_hd base+shadow costs 24 tris; HD costs 12 tris.
        // Set per-redraw tri cap = 52 -> 2 mandatory bases (48 tris) per redraw!
        let mut poses = Poses {
            max_tri_rasters_per_redraw: 52,
            ..Poses::default()
        };

        let reqs: Vec<AnimatedPoseRequest<'_>> = (0..5u8)
            .map(|step| AnimatedPoseRequest {
                key: AnimatedKey::new(&model_hd, 0, step, 6, 0, 0, voxel::ELEVATION_LEVEL),
                model: &model_hd,
                body: 0,
                turret: 0,
                duration_sec: 1.0,
            })
            .chain(std::iter::once(AnimatedPoseRequest {
                key: AnimatedKey::new(&model_1x, 0, 0, 4, 0, 0, voxel::ELEVATION_LEVEL),
                model: &model_1x,
                body: 0,
                turret: 0,
                duration_sec: 1.0,
            }))
            .collect();

        // Redraw 1: Phase A renders 2 mandatory bases; Phase B MUST NOT start while pending > 0!
        poses.service_animated_frame(&mut scene, &reqs, 1, 4, 1);
        assert!(poses.has_pending_redraw());
        assert!(
            reqs[..5]
                .iter()
                .all(|r| poses.animated_density(r.key) != Some(4))
        );

        // Pump until settled (strictly bounded).
        let mut redraws = 1;
        while poses.has_pending_redraw() && redraws < 16 {
            redraws += 1;
            poses.service_animated_frame(&mut scene, &reqs, 1, 4, redraws);
        }
        assert!(!poses.has_pending_redraw(), "must terminate cleanly");
        assert!(
            redraws <= 6,
            "bounded mandatory + <=2 Phase B passes: {redraws}"
        );
        // 1x-capped model stays at 1x (M08); all 5 HD models reach 4x and settle.
        assert_eq!(poses.animated_density(reqs[5].key), Some(1));
        for r in &reqs[..5] {
            assert_eq!(poses.animated_density(r.key), Some(4));
            assert!(poses.animated_hd_settled(r.key));
        }

        // M08: 4x -> 2x transition releases over-target 4x planes atomically, clears
        // hd_settled_gen, and schedules/rasterizes 2x replacements cleanly!
        poses.max_tri_rasters_per_redraw = MAX_ANIM_TRI_RASTERS_PER_REDRAW;
        poses.service_animated_frame(&mut scene, &reqs, 1, 2, redraws + 1);
        for r in &reqs[..5] {
            assert_eq!(poses.animated_density(r.key), Some(2));
            assert!(poses.animated_hd_settled(r.key));
        }
        assert!(!poses.has_pending_redraw());

        // Tier 1 drops to 1x immediately and keeps 1x bases intact.
        poses.evict_for_tier(&mut scene, GpuDegradeTier::Tier1);
        for r in &reqs[..5] {
            assert_eq!(poses.animated_density(r.key), Some(1));
        }
    }

    #[test]
    fn l04_l06_incremental_phase_b_guard_and_zoom_out_hd_reclamation() {
        let model = unit_tri_model(5, 32, false, 2, 1);
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        // Pre-fill 4 keys at 2x, then measure exact retained px.
        let reqs4: Vec<AnimatedPoseRequest<'_>> = (0..4u8)
            .map(|step| AnimatedPoseRequest {
                key: AnimatedKey::new(&model, 0, step, 8, 0, 0, voxel::ELEVATION_LEVEL),
                model: &model,
                body: 0,
                turret: 0,
                duration_sec: 1.0,
            })
            .collect();
        poses.service_animated_frame(&mut scene, &reqs4, 1, 2, 1);
        while poses.has_pending_redraw() {
            poses.service_animated_frame(&mut scene, &reqs4, 1, 2, 1);
        }
        for r in &reqs4 {
            assert_eq!(poses.animated_density(r.key), Some(2));
        }
        let one_entry = poses.animated_cache[&reqs4[0].key];
        let base_px = one_entry.base_px;
        let hd_px = one_entry.hd_plane.unwrap().px;
        assert_eq!(poses.retained_animated_px(), 4 * (base_px + hd_px));

        // L04: Admit k5 at 1x while reqs4[0..4] remain at 2x (using 1 work unit so
        // Phase A finishes k5 and Phase B is deferred to the next redraw).
        let k5 = AnimatedKey::new(&model, 0, 4, 8, 0, 0, voxel::ELEVATION_LEVEL);
        let mut reqs5 = reqs4.clone();
        reqs5.push(AnimatedPoseRequest {
            key: k5,
            ..reqs4[0]
        });
        let est_base = model.est_base_px();
        poses.max_animated_pixels = (4 * (base_px + hd_px) + est_base).max(5 * (base_px + hd_px));
        poses.max_work_units_per_redraw = 1;
        poses.service_animated_frame(&mut scene, &reqs5, 2, 2, 2);
        assert_eq!(poses.animated_density(k5), Some(1));
        for r in &reqs4 {
            assert_eq!(poses.animated_density(r.key), Some(2));
        }
        assert_eq!(
            poses.retained_animated_px(),
            4 * (base_px + hd_px) + base_px
        );
        // Now tighten cap to exact 5*(base+hd) so ONLY hd_px headroom remains (zero extra base_px)!
        poses.max_animated_pixels = 4 * (base_px + hd_px) + base_px + hd_px;
        poses.max_work_units_per_redraw = MAX_ANIM_WORK_UNITS_PER_REDRAW;
        poses.service_animated_frame(&mut scene, &reqs5, 2, 2, 3);
        assert_eq!(
            poses.animated_density(k5),
            Some(2),
            "L04 incremental upgrade must not double-count base_px"
        );
        assert_eq!(poses.retained_animated_px(), poses.max_animated_pixels);
        assert!(
            poses.retained_animated_px() + poses.outstanding_reserved_px()
                <= poses.max_animated_pixels
        );

        // L06: Zoom out (desired = 1) and reveal 2 new keys while first 5 stay visible:
        // optional 2x planes are reclaimed atomically so all 7 1x bases fit!
        poses.max_animated_pixels = 5 * base_px + 2 * est_base;
        let mut reqs7 = reqs5.clone();
        for step in 5..7u8 {
            reqs7.push(AnimatedPoseRequest {
                key: AnimatedKey::new(&model, 0, step, 8, 0, 0, voxel::ELEVATION_LEVEL),
                ..reqs4[0]
            });
        }
        poses.service_animated_frame(&mut scene, &reqs7, 3, 1, 4);
        assert_eq!(poses.animated_cache.len(), 7);
        for r in &reqs7 {
            assert_eq!(poses.animated_density(r.key), Some(1));
        }
        assert!(
            poses.retained_animated_px() + poses.outstanding_reserved_px()
                <= poses.max_animated_pixels
        );
    }
}
