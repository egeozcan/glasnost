//! Pillar 2 & Pillar 3 runtime: data-driven VFX particles, beams, decals,
//! trails, status tag rules, and unit status styling.
//!
//! Strictly presentation-only: uses a dedicated cosmetic `Rng(0x6350_0001)`
//! and never mutates simulation state or `World::rng`.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::sync::Arc;

use glasnost_num::F64;
use glasnost_render::compose::{
    DepthTest, Paint, Profile, Shade, StatusTint, TintMode, Translucency,
};
use glasnost_render::projection::{height_lift, project_lifted};
use glasnost_render::scene::{Group, Item, ItemDepth, Scene};
use glasnost_render::spots::{Spot, SpotGroup, SpotKind};
use glasnost_sim::cloak::CloakState;
use glasnost_sim::combat::effects::Effect;
use glasnost_sim::combat::veterancy::{Rank, rank_of};
use glasnost_sim::mutation::MakerEvent;
use glasnost_sim::rules::{Kind as SimKind, SimRules};
use glasnost_sim::world::{HouseId, Object, ObjectId, Pos, Target, World};

use super::FastHashMap;
use super::combat::flat;
use super::model_anim::{
    DeployAnimSource, TickEffectIndex, ViewMode, offset_pos, point_visible, real_type_authorized,
    sim_player_anim_bytes, warning_marker_authorized,
};
use super::protection;
use super::watch::Sight as WatchSight;
use crate::art::{Frames, GpuDegradeTier, Sheet};
use crate::game::mod_vfx::{
    BeamBlend, BeamId, BlendMode, BuiltinSimState, DecalEndMode, DecalFrameSelect, DecalId,
    HookAnchor, HookEvent, ModVfx, ParticleId, StatusId, StatusStyleSpec, StatusTarget,
    TagPredicate, VfxSpriteSheet, VfxTintMode,
};
use crate::settings::VfxQuality;

/// Fixed seed for presentation-only cosmetic VFX randomness (NEVER touches `World::rng`).
pub(crate) const COSMETIC_VFX_SEED: u32 = 0x6350_0001;

/// Zero-dependency inline status tag storage per object (cap 8, shortest-remaining eviction).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnitTags {
    entries: [(StatusId, i64); 8],
    len: u8,
}

impl UnitTags {
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        usize::from(self.len)
    }

    /// Inserts or refreshes `status` with `expires_at_ms`. On a 9th distinct
    /// tag, evicts the entry with the smallest `(expires_at_ms, status_id)`.
    pub(crate) fn insert(&mut self, status: StatusId, expires_at_ms: i64) {
        let n = usize::from(self.len);
        for slot in &mut self.entries[..n] {
            if slot.0 == status {
                slot.1 = slot.1.max(expires_at_ms);
                return;
            }
        }
        if n < 8 {
            self.entries[n] = (status, expires_at_ms);
            self.len += 1;
            return;
        }
        let mut victim = 0usize;
        for i in 1..8 {
            let (si, ei) = self.entries[i];
            let (sv, ev) = self.entries[victim];
            if (ei, si) < (ev, sv) {
                victim = i;
            }
        }
        self.entries[victim] = (status, expires_at_ms);
    }

    /// Removes tags whose `expires_at_ms <= clock_ms`.
    pub(crate) fn prune(&mut self, clock_ms: i64) {
        let mut write = 0usize;
        let n = usize::from(self.len);
        for read in 0..n {
            if self.entries[read].1 > clock_ms {
                self.entries[write] = self.entries[read];
                write += 1;
            }
        }
        self.len = write as u8;
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = StatusId> + '_ {
        self.entries[..usize::from(self.len)]
            .iter()
            .map(|&(id, _)| id)
    }
}

/// Per-quality-tier runtime caps (Section 2.3).
#[derive(Clone, Copy, Debug)]
pub(crate) struct VfxTierCaps {
    pub particles: usize,
    pub beams: usize,
    pub decals: usize,
    pub spawns_per_tick: usize,
    pub spots_acc: usize,
    pub spots_test: usize,
    pub sprite_draws: usize,
    pub sprite_sampled_px: usize,
    pub sprite_screen_px: usize,
    pub delayed: usize,
    pub trails: usize,
    pub tags: usize,
    pub count_scale: f32,
}

impl VfxTierCaps {
    pub(crate) fn of(q: VfxQuality) -> Self {
        match q {
            VfxQuality::High => Self {
                particles: 1024,
                beams: 128,
                decals: 256,
                spawns_per_tick: 128,
                spots_acc: 8192,
                spots_test: 16384,
                sprite_draws: 128,
                sprite_sampled_px: 2_000_000,
                sprite_screen_px: 4_000_000,
                delayed: 256,
                trails: 512,
                tags: 512,
                count_scale: 1.0,
            },
            VfxQuality::Medium => Self {
                particles: 512,
                beams: 64,
                decals: 128,
                spawns_per_tick: 64,
                spots_acc: 4096,
                spots_test: 8192,
                sprite_draws: 64,
                sprite_sampled_px: 1_000_000,
                sprite_screen_px: 2_000_000,
                delayed: 128,
                trails: 256,
                tags: 384,
                count_scale: 0.75,
            },
            VfxQuality::Low => Self {
                particles: 128,
                beams: 24,
                decals: 48,
                spawns_per_tick: 24,
                spots_acc: 1536,
                spots_test: 3072,
                sprite_draws: 24,
                sprite_sampled_px: 384_000,
                sprite_screen_px: 1_000_000,
                delayed: 64,
                trails: 128,
                tags: 256,
                count_scale: 0.5,
            },
        }
    }
}

/// Dual-metric per-draw sprite budget shared across decals, textured particles,
/// and status overlays (carried from `effects_end` into `redraw_status`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SpriteDrawBudget {
    pub remaining_draws: usize,
    pub remaining_sampled_px: usize,
    pub remaining_screen_px: usize,
    pub render_scale: u32,
}

impl SpriteDrawBudget {
    pub(crate) fn for_quality(q: VfxQuality, render_scale: u32) -> Self {
        let c = VfxTierCaps::of(q);
        Self {
            remaining_draws: c.sprite_draws,
            remaining_sampled_px: c.sprite_sampled_px,
            remaining_screen_px: c.sprite_screen_px,
            render_scale: render_scale.clamp(1, 4),
        }
    }

    /// Check affordability before cropping, but only spend the budget when
    /// the frame is available for emission. A full cache still permits hits.
    fn try_frame(
        &mut self,
        frames: &mut Frames,
        scene: &mut Scene,
        sheet: &Sheet,
        frame: u32,
        max_density: u8,
    ) -> Option<u32> {
        let mut trial = *self;
        let density = trial.try_charge(sheet, max_density)?;
        let image = frames.try_get_scaled(scene, sheet, frame, density)?;
        *self = trial;
        Some(image)
    }

    /// Selects the highest affordable sheet density `d ∈ 1..=max_density` and
    /// charges draw, sampled pixel, and screen pixel counters atomically.
    pub(crate) fn try_charge(&mut self, sheet: &Sheet, max_density: u8) -> Option<u8> {
        if self.remaining_draws == 0 {
            return None;
        }
        let lw = sheet.logical_size.0.max(0) as usize;
        let lh = sheet.logical_size.1.max(0) as usize;
        if lw == 0 || lh == 0 {
            return None;
        }
        let rs = self.render_scale as usize;
        let screen_px = lw.saturating_mul(lh).saturating_mul(rs).saturating_mul(rs);
        if screen_px > self.remaining_screen_px {
            return None;
        }
        let cap = sheet.scale.min(max_density).max(1);
        for d in (1..=cap).rev() {
            let ds = usize::from(d);
            let sampled_px = lw.saturating_mul(ds).saturating_mul(lh.saturating_mul(ds));
            if sampled_px <= self.remaining_sampled_px {
                self.remaining_draws -= 1;
                self.remaining_sampled_px -= sampled_px;
                self.remaining_screen_px -= screen_px;
                return Some(d);
            }
        }
        None
    }
}

/// Geometry snapshot of visible decals for paint-only vs. geometry-rebuild cell-pass updates.
pub(crate) type DecalSnapshot = Vec<(u64, u32, u64, i32, i32, u32, u32)>;
/// Paint state snapshot of visible decals to detect Shade/opacity changes cleanly.
pub(crate) type DecalPaintState = Vec<(u64, Paint)>;

/// Anchor provenance for a spawned ground decal (incorporating Round 16 F06).
#[derive(Clone, Debug)]
pub(crate) enum DecalAnchor {
    /// Fixed ground position, optionally retaining minimal kill provenance
    /// (`hidden_from`) after an authorized lethal impact transitions to ground (F06).
    Ground {
        pos: Pos,
        kill_hidden_from: Option<Vec<HouseId>>,
    },
    /// Live host attachment (`ShotAnim` or `Anim` with `owner`).
    Attached { host: ObjectId, displacement: Pos },
    /// Live object target (`weapon` hook with `anchor: Target` on `Target::Object`).
    /// Transitions to `Ground { pos, kill_hidden_from }` if the target later dies
    /// while authorized (F06).
    ObjectTarget { target: ObjectId },
    /// Deploy-attributed ground decal (`DeployAnimSource::Owned(vid)`).
    SourceVehicleGround { pos: Pos, source_vehicle: ObjectId },
    /// Warning-marker ground decal (`sim_anim.warning.is_some()`).
    WarningGround { pos: Pos, sim_anim_id: ObjectId },
}

impl DecalAnchor {
    fn visible_pos(
        &self,
        w: &World,
        mode: ViewMode,
        sight: Option<&WatchSight>,
        sensors: &mut Option<Vec<ObjectId>>,
    ) -> Option<Pos> {
        let viewer = mode.house();
        let pos = match self {
            Self::Ground {
                pos,
                kill_hidden_from,
            } => {
                if kill_hidden_from
                    .as_ref()
                    .is_some_and(|hf| viewer.is_some_and(|h| hf.contains(&h)))
                {
                    return None;
                }
                *pos
            }
            Self::Attached { host, displacement } => {
                if !TickEffectIndex::live_body_authorized(w, mode, sight, *host) {
                    return None;
                }
                offset_pos(w.obj(*host)?.pos, *displacement)
            }
            Self::ObjectTarget { target } => {
                return EffectEndpoint::LiveObject { id: *target }.visible_pos(w, mode, sight);
            }
            Self::SourceVehicleGround {
                pos,
                source_vehicle,
            } => {
                if !TickEffectIndex::live_body_authorized(w, mode, sight, *source_vehicle) {
                    return None;
                }
                *pos
            }
            Self::WarningGround { pos, sim_anim_id } => {
                let anim = w.anims.anims.get(sim_anim_id)?;
                let at = anim.pos.unwrap_or(*pos);
                if !warning_marker_authorized(w, mode, anim.warning?, at, sensors) {
                    return None;
                }
                at
            }
        };
        point_visible(w, viewer, sight, pos).then_some(pos)
    }
}

#[derive(Clone, Debug)]
struct ActiveDecal {
    uid: u64,
    spec_id: DecalId,
    anchor: DecalAnchor,
    frame_seed: u32,
    born_ms: i64,
}

/// Anchor provenance for an active particle.
#[derive(Clone, Debug)]
enum ParticleProvenance {
    Free,
    Target(EffectEndpoint),
    Attached { host: ObjectId, displacement: Pos },
    SourceVehicle { vehicle: ObjectId, event_pos: Pos },
    Warning(ObjectId),
}

#[derive(Clone, Debug)]
struct ActiveParticle {
    spec_id: ParticleId,
    x: f32,
    y: f32,
    z: f32,
    vx: f32,
    vy: f32,
    vz: f32,
    age_ms: f32,
    lifetime_ms: f32,
    provenance: ParticleProvenance,
}

impl ActiveParticle {
    fn position(&self) -> Pos {
        Pos::new(
            self.x.round() as i32,
            self.y.round() as i32,
            self.z.round() as i32,
        )
    }
}

/// Endpoint provenance shared by beams and weapon-target particles.
#[derive(Clone, Copy, Debug)]
enum EffectEndpoint {
    Fixed(Pos),
    Muzzle { firer: ObjectId, displacement: Pos },
    LiveObject { id: ObjectId },
    AuthorizedKill { pos: Pos },
}

impl EffectEndpoint {
    fn visible_pos(self, w: &World, mode: ViewMode, sight: Option<&WatchSight>) -> Option<Pos> {
        let p = match self {
            Self::Fixed(pos) | Self::AuthorizedKill { pos } => pos,
            Self::Muzzle {
                firer,
                displacement,
            } => {
                if !TickEffectIndex::live_body_authorized(w, mode, sight, firer) {
                    return None;
                }
                offset_pos(w.obj(firer)?.pos, displacement)
            }
            Self::LiveObject { id } => {
                if !TickEffectIndex::live_body_authorized(w, mode, sight, id) {
                    return None;
                }
                glasnost_sim::combat::range::target_point(w, Target::Object(id))
            }
        };
        point_visible(w, mode.house(), sight, p).then_some(p)
    }
}

#[derive(Clone, Debug)]
struct ActiveBeam {
    spec_id: BeamId,
    from: EffectEndpoint,
    to: EffectEndpoint,
    age_ms: f32,
    duration_ms: f32,
    /// Pre-generated spawn-time arc jitter offsets (NEVER call `self.rng` in `draw_*`).
    jitter: Vec<(i16, i16)>,
}

impl ActiveBeam {
    fn visible_endpoints(
        &self,
        w: &World,
        mode: ViewMode,
        sight: Option<&WatchSight>,
    ) -> Option<(Pos, Pos)> {
        Some((
            self.from.visible_pos(w, mode, sight)?,
            self.to.visible_pos(w, mode, sight)?,
        ))
    }
}

/// Pending authorization metadata shared by start-time (`loop_delay`) and delayed (`delay_ms`) hooks.
#[derive(Clone, Debug)]
struct HookExecution {
    hook_idx: usize,
    pos: Pos,
    attached: Option<(ObjectId, Pos)>,
    source_vehicle: Option<ObjectId>,
    sim_anim_id: Option<ObjectId>,
    maker_id: Option<ObjectId>,
    is_warning: bool,
}

#[derive(Clone, Debug)]
struct PendingStartHook {
    exec: HookExecution,
}

#[derive(Clone, Debug)]
struct DelayedHook {
    exec: HookExecution,
    fire_at_ms: i64,
}

/// Pre-resolved `StatusTagRule` with unit type strings compiled to `(SimKind, u32)`.
#[derive(Clone, Debug)]
struct ResolvedTagRule {
    status: StatusId,
    unit_types: Option<BTreeSet<(SimKind, u32)>>,
    when: TagPredicate,
}

/// Resolved winning custom status visual style for one unit/building on a frame.
#[derive(Clone, Debug)]
pub(crate) struct ResolvedStatusStyle {
    pub(crate) tint: Option<StatusTint>,
    pub(crate) translucency: Option<Translucency>,
    pub(crate) overlay_sheet_id: Option<usize>,
    pub(crate) overlay_frame: u32,
}

fn to_render_tint_mode(m: VfxTintMode) -> TintMode {
    match m {
        VfxTintMode::Mix => TintMode::Mix,
        VfxTintMode::Additive => TintMode::Additive,
        VfxTintMode::Multiply => TintMode::Multiply,
        VfxTintMode::Desaturate => TintMode::Desaturate,
        VfxTintMode::Rim => TintMode::Rim,
        VfxTintMode::Scanline => TintMode::Scanline,
    }
}

/// Presentation-only runtime player for Pillar 2 (VFX) & Pillar 3 (Unit Status Styles).
pub(crate) struct ModVfxPlayer {
    vfx: Option<Arc<ModVfx>>,
    sheets: BTreeMap<usize, Sheet>,
    quality: VfxQuality,
    gpu_tier: GpuDegradeTier,
    rng: glasnost_sim::rng::Rng,
    clock_ms: i64,
    next_decal_uid: u64,
    particles: VecDeque<ActiveParticle>,
    beams: VecDeque<ActiveBeam>,
    decals: VecDeque<ActiveDecal>,
    pending_start: VecDeque<PendingStartHook>,
    delayed: VecDeque<DelayedHook>,
    /// One horizontal sample per authorized mobile with a movement hook.
    /// Stationary units need a baseline but must not occupy an emitter slot.
    trail_positions: FastHashMap<ObjectId, (i32, i32)>,
    trail_accum: FastHashMap<(ObjectId, usize, usize), f32>,
    unit_tags: FastHashMap<ObjectId, UnitTags>,
    tag_rules: Vec<ResolvedTagRule>,
    frames: Frames,
    decal_paint_dirty: bool,
    last_decal_snapshot: DecalSnapshot,
    last_decal_paints: DecalPaintState,
    /// Sprite draw budget carried from `draw_effects` into `draw_status`.
    carried_budget: Option<SpriteDrawBudget>,
    /// Scene image IDs used by currently surviving visible decals (protected at Tier 2, F03).
    active_decal_image_ids: HashSet<u32>,
}

impl Default for ModVfxPlayer {
    fn default() -> Self {
        Self::new(None, VfxQuality::default(), None)
    }
}

impl ModVfxPlayer {
    pub(crate) fn new(
        vfx: Option<Arc<ModVfx>>,
        quality: VfxQuality,
        rules: Option<&SimRules>,
    ) -> Self {
        let mut sheets = BTreeMap::new();
        if let Some(ref v) = vfx {
            let mut install = |source: &VfxSpriteSheet| match source.render_sheet() {
                Ok(sheet) => {
                    sheets.insert(source.sheet_id, sheet);
                }
                Err(reason) => {
                    log::warn!("Failed to install VFX sheet {}: {reason}", source.sheet_id)
                }
            };
            for p in &v.particles {
                if let Some(sp) = &p.sprite {
                    install(&sp.sheet);
                }
            }
            for d in &v.decals {
                install(&d.sheet);
            }
            for st in &v.statuses {
                if let Some(ov) = &st.overlay {
                    install(&ov.sheet);
                }
            }
        }
        let mut player = Self {
            vfx,
            sheets,
            quality,
            gpu_tier: GpuDegradeTier::Normal,
            rng: glasnost_sim::rng::Rng::new(COSMETIC_VFX_SEED),
            clock_ms: 0,
            next_decal_uid: 1,
            particles: VecDeque::new(),
            beams: VecDeque::new(),
            decals: VecDeque::new(),
            pending_start: VecDeque::new(),
            delayed: VecDeque::new(),
            trail_positions: FastHashMap::default(),
            trail_accum: FastHashMap::default(),
            unit_tags: FastHashMap::default(),
            tag_rules: Vec::new(),
            frames: Frames::default(),
            decal_paint_dirty: false,
            last_decal_snapshot: Vec::new(),
            last_decal_paints: Vec::new(),
            carried_budget: None,
            active_decal_image_ids: HashSet::new(),
        };
        if let Some(r) = rules {
            player.compile_tag_rules(r);
        }
        player
    }

    pub(crate) fn decal_paint_dirty(&self) -> bool {
        self.decal_paint_dirty
    }

    pub(crate) fn clear_decal_paint_dirty(&mut self) {
        self.decal_paint_dirty = false;
    }

    pub(crate) fn active_decal_image_ids(&self) -> &HashSet<u32> {
        &self.active_decal_image_ids
    }

    /// Pre-resolves `ModVfx::tag_rules` unit type names into `(SimKind, u32)` once at load/reset.
    pub(crate) fn compile_tag_rules(&mut self, rules: &SimRules) {
        self.tag_rules.clear();
        let Some(vfx) = &self.vfx else {
            return;
        };
        for r in &vfx.tag_rules {
            let unit_types = if r.when.unit_types.is_empty() {
                None
            } else {
                let mut set = BTreeSet::new();
                for name in &r.when.unit_types {
                    for kind in [
                        SimKind::Infantry,
                        SimKind::Vehicle,
                        SimKind::Aircraft,
                        SimKind::Building,
                    ] {
                        if let Some(idx) = rules.index_of(kind, name) {
                            set.insert((kind, idx));
                        }
                    }
                }
                Some(set)
            };
            self.tag_rules.push(ResolvedTagRule {
                status: r.status,
                unit_types,
                when: r.when.clone(),
            });
        }
    }

    /// Clears all viewer-dependent state on `Live::resume` or `ViewMode` change.
    pub(crate) fn reset(&mut self, rules: Option<&SimRules>) {
        self.rng = glasnost_sim::rng::Rng::new(COSMETIC_VFX_SEED);
        self.clock_ms = 0;
        self.particles.clear();
        self.beams.clear();
        self.decals.clear();
        self.pending_start.clear();
        self.delayed.clear();
        self.trail_positions.clear();
        self.trail_accum.clear();
        self.unit_tags.clear();
        // These describe the scene still on screen. Compare them with the
        // replacement prefix even if the new viewer has no active decals.
        self.carried_budget = None;
        self.active_decal_image_ids.clear();
        self.decal_paint_dirty = false;
        if let Some(r) = rules {
            self.compile_tag_rules(r);
        }
    }

    /// Installs a new `VfxQuality` tier, trimming all active pools to the new caps.
    pub(crate) fn set_quality(&mut self, quality: VfxQuality) {
        self.quality = quality;
        let caps = VfxTierCaps::of(quality);
        while self.particles.len() > caps.particles {
            self.particles.pop_front();
        }
        while self.beams.len() > caps.beams {
            self.beams.pop_front();
        }
        while self.decals.len() > caps.decals {
            self.decals.pop_front();
        }
        while self.delayed.len() > caps.delayed {
            self.delayed.pop_front();
        }
        while self.pending_start.len() > caps.delayed {
            self.pending_start.pop_front();
        }
        if self.trail_accum.len() > caps.trails {
            let excess = self.trail_accum.len() - caps.trails;
            let mut keys: Vec<_> = self.trail_accum.keys().copied().collect();
            keys.sort_unstable();
            for k in keys.into_iter().take(excess) {
                self.trail_accum.remove(&k);
            }
        }
        if self.unit_tags.len() > caps.tags {
            let excess = self.unit_tags.len() - caps.tags;
            let mut keys: Vec<_> = self.unit_tags.keys().copied().collect();
            keys.sort_unstable();
            for k in keys.into_iter().take(excess) {
                self.unit_tags.remove(&k);
            }
        }
    }

    /// Sets `GpuDegradeTier`, downgrading HD sheet slots in place at Tier 1+ and
    /// evicting unused optional VFX/status sheet slots at Tier 2+ (Round 16 F03).
    pub(crate) fn apply_gpu_degrade_tier(
        &mut self,
        scene: &mut Scene,
        tier: GpuDegradeTier,
        protected_ids: &HashSet<u32>,
    ) -> crate::art::DowngradeReport {
        self.gpu_tier = tier;
        let max_scale = tier.max_scale();
        let sheets = &self.sheets;
        let report = self
            .frames
            .downgrade_in_place_for_tier(scene, max_scale, |id| sheets.get(&id));
        if !report.duplicate_remap.is_empty() {
            self.active_decal_image_ids = self
                .active_decal_image_ids
                .iter()
                .map(|&id| report.duplicate_remap.get(&id).copied().unwrap_or(id))
                .collect();
        }
        if tier >= GpuDegradeTier::Tier2 {
            let mut keep = protected_ids.clone();
            keep.extend(self.active_decal_image_ids.iter().copied());
            self.frames.evict_unused_optional_for_tier2(scene, &keep);
        }
        report
    }

    pub(crate) fn release_redundant_slots(&mut self, scene: &mut Scene, ids: &[u32]) {
        self.frames.release_redundant_slots(scene, ids);
    }

    pub(crate) fn mark_decals_paint_dirty(&mut self) {
        if !self.decals.is_empty() || !self.last_decal_snapshot.is_empty() {
            self.decal_paint_dirty = true;
        }
    }

    fn rng_f32(&mut self) -> f32 {
        (self.rng.raw() as f32) / (u32::MAX as f32)
    }

    fn rng_range(&mut self, lo: f32, hi: f32) -> f32 {
        if hi <= lo {
            lo
        } else {
            lo + (hi - lo) * self.rng_f32()
        }
    }

    fn object_type_name(w: &World, kind: SimKind, index: u32) -> Option<&str> {
        match kind {
            SimKind::Building => w
                .rules()
                .buildings
                .get(index as usize)
                .map(|b| b.name.as_str()),
            SimKind::Terrain => w
                .rules()
                .terrain
                .get(index as usize)
                .map(|t| t.name.as_str()),
            _ => w.rules().unit(kind, index).map(|u| u.name.as_str()),
        }
    }

    fn resolve_execution_anchor(
        &self,
        w: &World,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        exec: &HookExecution,
        sensors: &mut Option<Vec<ObjectId>>,
    ) -> Option<Pos> {
        let viewer = view_mode.house();
        if let Some(vid) = exec.source_vehicle
            && !TickEffectIndex::live_body_authorized(w, view_mode, sight, vid)
        {
            return None;
        }
        if exec.is_warning {
            let aid = exec.sim_anim_id?;
            let s = w.anims.anims.get(&aid)?;
            let warning = s.warning?;
            let at = s.pos.unwrap_or(exec.pos);
            if !warning_marker_authorized(w, view_mode, warning, at, sensors)
                || !point_visible(w, viewer, sight, at)
            {
                return None;
            }
            return Some(at);
        }
        if let Some((host, disp)) = exec.attached {
            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, host) {
                return None;
            }
            let h = w.obj(host)?;
            let anchor = offset_pos(h.pos, disp);
            if !point_visible(w, viewer, sight, anchor) {
                return None;
            }
            return Some(anchor);
        }
        if !point_visible(w, viewer, sight, exec.pos) {
            return None;
        }
        Some(exec.pos)
    }

    fn spawn_particles_from_spec(
        &mut self,
        spec_id: ParticleId,
        pos: Pos,
        provenance: ParticleProvenance,
        spawns_left: &mut usize,
    ) {
        let Some(vfx) = self.vfx.as_ref().cloned() else {
            return;
        };
        let Some(spec) = vfx.particles.get(usize::from(spec_id.0)) else {
            return;
        };
        let caps = VfxTierCaps::of(self.quality);
        let desired = ((f32::from(spec.count) * caps.count_scale).round() as usize).max(1);
        let count = desired.min(*spawns_left);
        if count == 0 {
            return;
        }
        *spawns_left -= count;
        let spread_rad = spec.spread_deg.to_radians();
        for _ in 0..count {
            let angle = self.rng_range(0.0, std::f32::consts::TAU);
            let elev = if spread_rad <= 0.001 {
                std::f32::consts::FRAC_PI_2
            } else {
                std::f32::consts::FRAC_PI_2 - self.rng_range(0.0, spread_rad * 0.5)
            };
            let spd = self.rng_range(spec.speed[0], spec.speed[1]);
            let horiz = spd * elev.cos();
            let vx = horiz * angle.cos();
            let vy = horiz * angle.sin();
            let vz = spd * elev.sin();
            let life = self.rng_range(spec.lifetime_ms[0] as f32, spec.lifetime_ms[1] as f32);
            if self.particles.len() >= caps.particles {
                self.particles.pop_front();
            }
            self.particles.push_back(ActiveParticle {
                spec_id,
                x: pos.x as f32,
                y: pos.y as f32,
                z: (pos.z.saturating_add(spec.z_offset)) as f32,
                vx,
                vy,
                vz,
                age_ms: 0.0,
                lifetime_ms: life.max(1.0),
                provenance: provenance.clone(),
            });
        }
    }

    fn spawn_decal(&mut self, spec_id: DecalId, anchor: DecalAnchor) {
        let caps = VfxTierCaps::of(self.quality);
        let frame_seed = self.rng.raw();
        if self.decals.len() >= caps.decals {
            self.decals.pop_front();
        }
        let uid = self.next_decal_uid;
        self.next_decal_uid = self.next_decal_uid.wrapping_add(1);
        self.decals.push_back(ActiveDecal {
            uid,
            spec_id,
            anchor,
            frame_seed,
            born_ms: self.clock_ms,
        });
    }

    fn spawn_beam(&mut self, spec_id: BeamId, from: EffectEndpoint, to: EffectEndpoint) {
        let Some(vfx) = self.vfx.as_ref().cloned() else {
            return;
        };
        let Some(spec) = vfx.beams.get(usize::from(spec_id.0)) else {
            return;
        };
        let caps = VfxTierCaps::of(self.quality);
        let segs = usize::from(spec.arc_segments.max(1));
        let mut jitter = Vec::with_capacity(segs.saturating_sub(1));
        let j = i32::from(spec.arc_jitter);
        if segs > 1 && j > 0 {
            for _ in 1..segs {
                let jx = self.rng.ranged(-j, j, false) as i16;
                let jy = self.rng.ranged(-j, j, false) as i16;
                jitter.push((jx, jy));
            }
        }
        if self.beams.len() >= caps.beams {
            self.beams.pop_front();
        }
        self.beams.push_back(ActiveBeam {
            spec_id,
            from,
            to,
            age_ms: 0.0,
            duration_ms: spec.duration_ms.max(1) as f32,
            jitter,
        });
    }

    fn apply_status_tag(
        &mut self,
        w: &World,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        recipient: ObjectId,
        status: StatusId,
        duration_ms: u32,
    ) {
        if !TickEffectIndex::live_body_authorized(w, view_mode, sight, recipient) {
            return;
        }
        let caps = VfxTierCaps::of(self.quality);
        if !self.unit_tags.contains_key(&recipient) && self.unit_tags.len() >= caps.tags {
            return;
        }
        let expires = self.clock_ms.saturating_add(i64::from(duration_ms));
        self.unit_tags
            .entry(recipient)
            .or_default()
            .insert(status, expires);
    }

    fn fire_anim_hook(
        &mut self,
        hook_idx: usize,
        pos: Pos,
        exec: &HookExecution,
        spawns_left: &mut usize,
    ) {
        let Some(vfx) = self.vfx.as_ref().cloned() else {
            return;
        };
        let Some(hook) = vfx.hooks.get(hook_idx) else {
            return;
        };
        let provenance = if exec.is_warning {
            exec.sim_anim_id
                .map_or(ParticleProvenance::Free, ParticleProvenance::Warning)
        } else if let Some((host, displacement)) = exec.attached {
            ParticleProvenance::Attached { host, displacement }
        } else if let Some(vid) = exec.source_vehicle {
            ParticleProvenance::SourceVehicle {
                vehicle: vid,
                event_pos: exec.pos,
            }
        } else {
            ParticleProvenance::Free
        };
        for &pid in &hook.particles {
            self.spawn_particles_from_spec(pid, pos, provenance.clone(), spawns_left);
        }
        let decal_anchor = if exec.is_warning {
            exec.sim_anim_id
                .map(|sim_anim_id| DecalAnchor::WarningGround { pos, sim_anim_id })
        } else if let Some((host, displacement)) = exec.attached {
            Some(DecalAnchor::Attached { host, displacement })
        } else if let Some(source_vehicle) = exec.source_vehicle {
            Some(DecalAnchor::SourceVehicleGround {
                pos,
                source_vehicle,
            })
        } else {
            Some(DecalAnchor::Ground {
                pos,
                kill_hidden_from: None,
            })
        };
        if let Some(anchor) = decal_anchor {
            for &did in &hook.decals {
                self.spawn_decal(did, anchor.clone());
            }
        }
    }

    /// Per-tick update called ONCE in `Live::after_tick()` (NEVER in `redraw()`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn take_effects(
        &mut self,
        w: &World,
        effects: &[Effect],
        kill_index: &TickEffectIndex,
        deploy_sources: &[DeployAnimSource],
        dt_ms: f32,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
    ) {
        let Some(vfx) = self.vfx.clone() else {
            return;
        };
        let viewer = view_mode.house();
        let caps = VfxTierCaps::of(self.quality);
        let dt_i64 = dt_ms.round().max(0.0) as i64;
        self.clock_ms = self.clock_ms.saturating_add(dt_i64);
        let dt_sec = dt_ms / 1000.0;

        // 1. Prune expired tags and removed/unauthorized objects from unit_tags.
        let clock = self.clock_ms;
        self.unit_tags.retain(|&id, tags| {
            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, id) {
                return false;
            }
            tags.prune(clock);
            !tags.is_empty()
        });

        // 2. Round 16 F06: transition any active ObjectTarget decals whose target
        //    was killed on this tick while authorized to a fixed ground anchor!
        let mut sensors = None;
        self.decals.retain_mut(|d| {
            if let DecalAnchor::ObjectTarget { target } = d.anchor
                && let Some(kill) = kill_index.authorized_first_live_kill(w, target, viewer, sight)
            {
                d.anchor = DecalAnchor::Ground {
                    pos: kill.pos,
                    kill_hidden_from: Some(kill.hidden_from.clone()),
                };
            }
            // Convert an authorized kill before testing the surviving anchor.
            if d.anchor
                .visible_pos(w, view_mode, sight, &mut sensors)
                .is_none()
            {
                return false;
            }
            // Drop expired finite-lifetime decals.
            let Some(spec) = vfx.decals.get(usize::from(d.spec_id.0)) else {
                return false;
            };
            if spec.lifetime_ms > 0 {
                let age = clock.saturating_sub(d.born_ms);
                if age >= i64::from(spec.lifetime_ms) {
                    return false;
                }
            }
            true
        });

        // 3. Advance active particle kinematics ONCE per tick (semi-implicit Euler).
        let particles_specs = &vfx.particles;
        self.particles.retain_mut(|p| {
            p.age_ms += dt_ms;
            if p.age_ms >= p.lifetime_ms {
                return false;
            }
            let Some(spec) = particles_specs.get(usize::from(p.spec_id.0)) else {
                return false;
            };
            let drag_factor = (1.0 - spec.drag * dt_sec).max(0.0);
            p.vx *= drag_factor;
            p.vy *= drag_factor;
            p.vz = p.vz * drag_factor - spec.gravity * dt_sec;
            p.x += p.vx * dt_sec;
            p.y += p.vy * dt_sec;
            p.z += p.vz * dt_sec;
            Self::particle_authorized(
                w,
                view_mode,
                sight,
                p.position(),
                &p.provenance,
                &mut sensors,
            )
        });

        // 4. Advance active beams.
        self.beams.retain_mut(|b| {
            b.age_ms += dt_ms;
            b.age_ms < b.duration_ms && b.visible_endpoints(w, view_mode, sight).is_some()
        });

        let mut spawns_left = caps.spawns_per_tick;

        // 5. Release ready start-time hooks (loop_delay reached 0).
        let mut still_pending_start = VecDeque::new();
        while let Some(ps) = self.pending_start.pop_front() {
            let ready = if let Some(aid) = ps.exec.sim_anim_id {
                match w.anims.anims.get(&aid) {
                    None => continue, // Anim left play -> drop.
                    Some(s) => s.player.loop_delay() <= 0,
                }
            } else if let Some(mid) = ps.exec.maker_id {
                match w.mutation.makers.get(&mid) {
                    None => continue, // Maker left play -> drop.
                    Some(m) => m.player.loop_delay() <= 0,
                }
            } else {
                true
            };
            // Lost authorization cancels an event even between redraws,
            // throughout both the simulation and the hook delay.
            let Some(anchor) =
                self.resolve_execution_anchor(w, view_mode, sight, &ps.exec, &mut sensors)
            else {
                continue;
            };
            if !ready {
                still_pending_start.push_back(ps);
                continue;
            }
            let delay_ms = vfx.hooks.get(ps.exec.hook_idx).map_or(0, |h| h.delay_ms);
            if delay_ms > 0 {
                if self.delayed.len() >= caps.delayed {
                    self.delayed.pop_front();
                }
                self.delayed.push_back(DelayedHook {
                    exec: ps.exec,
                    fire_at_ms: self.clock_ms.saturating_add(i64::from(delay_ms)),
                });
            } else {
                self.fire_anim_hook(ps.exec.hook_idx, anchor, &ps.exec, &mut spawns_left);
            }
        }
        self.pending_start = still_pending_start;

        // 6. Release ready delayed hooks (`delay_ms`).
        let mut still_delayed = VecDeque::new();
        while let Some(dh) = self.delayed.pop_front() {
            let Some(anchor) =
                self.resolve_execution_anchor(w, view_mode, sight, &dh.exec, &mut sensors)
            else {
                continue;
            };
            if self.clock_ms < dh.fire_at_ms {
                still_delayed.push_back(dh);
            } else {
                self.fire_anim_hook(dh.exec.hook_idx, anchor, &dh.exec, &mut spawns_left);
            }
        }
        self.delayed = still_delayed;

        // 7. Process this tick's simulation effects with strict §0.4 positive authorization.
        for (effect_idx, e) in effects.iter().enumerate() {
            match e {
                Effect::Killed {
                    id,
                    live_kind: Some(_),
                    ..
                } => {
                    let Some(kill) = kill_index.authorized_first_live_kill(w, *id, viewer, sight)
                    else {
                        continue;
                    };
                    let target_upper = Self::object_type_name(w, kill.kind, kill.type_index)
                        .map(|n| n.to_ascii_uppercase());
                    let hook = vfx
                        .find_hook(HookEvent::Destroyed, target_upper.as_deref())
                        .filter(|h| h.target.is_some() || kill.kind == SimKind::Vehicle);
                    if let Some(hook) = hook {
                        for &pid in &hook.particles {
                            self.spawn_particles_from_spec(
                                pid,
                                kill.pos,
                                ParticleProvenance::Free,
                                &mut spawns_left,
                            );
                        }
                        for &did in &hook.decals {
                            self.spawn_decal(
                                did,
                                DecalAnchor::Ground {
                                    pos: kill.pos,
                                    kill_hidden_from: Some(kill.hidden_from.clone()),
                                },
                            );
                        }
                    }
                }
                Effect::Hit {
                    id,
                    pos,
                    attacker,
                    warhead,
                    ..
                } => {
                    let live_ok = TickEffectIndex::live_body_authorized(w, view_mode, sight, *id);
                    let kill_opt = kill_index.authorized_first_live_kill(w, *id, viewer, sight);
                    if !(live_ok || kill_opt.is_some()) || !point_visible(w, viewer, sight, *pos) {
                        continue;
                    }
                    let Some(wh_rules) =
                        (*warhead).and_then(|wh| w.rules().combat.warheads.get(wh as usize))
                    else {
                        continue;
                    };
                    let wh_upper = wh_rules.name.to_ascii_uppercase();
                    let Some(hook) = vfx.find_hook(HookEvent::Warhead, Some(&wh_upper)) else {
                        continue;
                    };
                    for &pid in &hook.particles {
                        self.spawn_particles_from_spec(
                            pid,
                            *pos,
                            ParticleProvenance::Free,
                            &mut spawns_left,
                        );
                    }
                    let decal_anchor = if let Some(kill) = kill_opt {
                        DecalAnchor::Ground {
                            pos: *pos,
                            kill_hidden_from: Some(kill.hidden_from.clone()),
                        }
                    } else {
                        DecalAnchor::Ground {
                            pos: *pos,
                            kill_hidden_from: None,
                        }
                    };
                    for &did in &hook.decals {
                        self.spawn_decal(did, decal_anchor.clone());
                    }
                    if let Some(apply) = hook.apply_status {
                        let recipient = match apply.target {
                            StatusTarget::Victim | StatusTarget::SelfTarget => Some(*id),
                            StatusTarget::Attacker => *attacker,
                        };
                        if let Some(rec) = recipient {
                            self.apply_status_tag(
                                w,
                                view_mode,
                                sight,
                                rec,
                                apply.status,
                                apply.duration_ms,
                            );
                        }
                    }
                }
                Effect::Shot {
                    firer,
                    weapon,
                    from,
                    target,
                    ..
                } => {
                    if !TickEffectIndex::live_body_authorized(w, view_mode, sight, *firer)
                        || !point_visible(w, viewer, sight, *from)
                    {
                        continue;
                    }
                    let Some(wpn) = w.rules().combat.weapons.get(*weapon as usize) else {
                        continue;
                    };
                    let wpn_upper = wpn.name.to_ascii_uppercase();
                    let Some(hook) = vfx.find_hook(HookEvent::Weapon, Some(&wpn_upper)) else {
                        continue;
                    };

                    // Resolve target anchor and target authorization (L08, F06).
                    let resolved_target: Option<(Pos, EffectEndpoint, DecalAnchor)> = match *target
                    {
                        Target::Cell(c) => {
                            let p = Pos::centre(c, 0);
                            let tp = Pos::new(p.x, p.y, w.surface_at(p.x, p.y));
                            point_visible(w, viewer, sight, tp).then_some((
                                tp,
                                EffectEndpoint::Fixed(tp),
                                DecalAnchor::Ground {
                                    pos: tp,
                                    kill_hidden_from: None,
                                },
                            ))
                        }
                        Target::Object(tid) => {
                            if TickEffectIndex::live_body_authorized(w, view_mode, sight, tid) {
                                let tp = glasnost_sim::combat::range::target_point(
                                    w,
                                    Target::Object(tid),
                                );
                                point_visible(w, viewer, sight, tp).then_some((
                                    tp,
                                    EffectEndpoint::LiveObject { id: tid },
                                    DecalAnchor::ObjectTarget { target: tid },
                                ))
                            } else {
                                // Round 16 F06: authorized lethal shot immediately transitions
                                // target decal to fixed ground anchor with kill provenance!
                                kill_index
                                    .authorized_first_live_kill(w, tid, viewer, sight)
                                    .map(|kill| {
                                        (
                                            kill.pos,
                                            EffectEndpoint::AuthorizedKill { pos: kill.pos },
                                            DecalAnchor::Ground {
                                                pos: kill.pos,
                                                kill_hidden_from: Some(kill.hidden_from.clone()),
                                            },
                                        )
                                    })
                            }
                        }
                    };

                    // Both endpoints passed authorization above. Keep the shot's fire
                    // point relative to the moving firer (spec: S-0313 claims 1–8).
                    if !hook.beams.is_empty()
                        && let Some((_, to_ep, _)) = resolved_target.as_ref()
                        && let Some(host) = w.obj(*firer)
                    {
                        let from_ep = EffectEndpoint::Muzzle {
                            firer: *firer,
                            displacement: Pos::new(
                                from.x.saturating_sub(host.pos.x),
                                from.y.saturating_sub(host.pos.y),
                                from.z.saturating_sub(host.pos.z),
                            ),
                        };
                        for &bid in &hook.beams {
                            self.spawn_beam(bid, from_ep, *to_ep);
                        }
                    }

                    // Particles & decals follow `hook.anchor`.
                    match hook.anchor {
                        HookAnchor::Muzzle => {
                            for &pid in &hook.particles {
                                self.spawn_particles_from_spec(
                                    pid,
                                    *from,
                                    ParticleProvenance::Free,
                                    &mut spawns_left,
                                );
                            }
                            for &did in &hook.decals {
                                self.spawn_decal(
                                    did,
                                    DecalAnchor::Ground {
                                        pos: *from,
                                        kill_hidden_from: None,
                                    },
                                );
                            }
                        }
                        HookAnchor::Target => {
                            if let Some((tp, endpoint, decal_anchor)) = resolved_target {
                                for &pid in &hook.particles {
                                    self.spawn_particles_from_spec(
                                        pid,
                                        tp,
                                        ParticleProvenance::Target(endpoint),
                                        &mut spawns_left,
                                    );
                                }
                                for &did in &hook.decals {
                                    self.spawn_decal(did, decal_anchor.clone());
                                }
                            }
                        }
                    }

                    if let Some(apply) = hook.apply_status {
                        let recipient = match apply.target {
                            StatusTarget::Victim => match *target {
                                Target::Object(tid) => Some(tid),
                                Target::Cell(_) => None,
                            },
                            StatusTarget::Attacker | StatusTarget::SelfTarget => Some(*firer),
                        };
                        if let Some(rec) = recipient {
                            self.apply_status_tag(
                                w,
                                view_mode,
                                sight,
                                rec,
                                apply.status,
                                apply.duration_ms,
                            );
                        }
                    }
                }
                Effect::Detonation { pos, .. } => {
                    if !point_visible(w, viewer, sight, *pos) {
                        continue;
                    }
                    if let Some(hook) = vfx.find_hook(HookEvent::Detonation, None) {
                        for &pid in &hook.particles {
                            self.spawn_particles_from_spec(
                                pid,
                                *pos,
                                ParticleProvenance::Free,
                                &mut spawns_left,
                            );
                        }
                        for &did in &hook.decals {
                            self.spawn_decal(
                                did,
                                DecalAnchor::Ground {
                                    pos: *pos,
                                    kill_hidden_from: None,
                                },
                            );
                        }
                    }
                }
                Effect::ShotAnim {
                    name,
                    pos,
                    attached,
                    id,
                    ..
                } => {
                    let upper = name.to_ascii_uppercase();
                    let Some(&hook_idx) = vfx.hook_index.get(&(HookEvent::Anim, Some(upper)))
                    else {
                        continue;
                    };
                    if let Some((firer, disp)) = *attached {
                        // Strict 3-way attached ShotAnim capture gate (M07).
                        if !TickEffectIndex::live_body_authorized(w, view_mode, sight, firer) {
                            continue;
                        }
                        let Some(host) = w.obj(firer) else {
                            continue;
                        };
                        let current_anchor = offset_pos(host.pos, disp);
                        if !point_visible(w, viewer, sight, *pos)
                            || !point_visible(w, viewer, sight, current_anchor)
                        {
                            continue;
                        }
                        let wait_loop = id
                            .and_then(|aid| w.anims.anims.get(&aid))
                            .is_some_and(|s| s.player.loop_delay() > 0);
                        if id.is_some() && id.and_then(|aid| w.anims.anims.get(&aid)).is_none() {
                            continue;
                        }
                        let exec = HookExecution {
                            hook_idx,
                            pos: current_anchor,
                            attached: Some((firer, disp)),
                            source_vehicle: None,
                            sim_anim_id: *id,
                            maker_id: None,
                            is_warning: false,
                        };
                        self.schedule_anim_execution(
                            &vfx,
                            exec,
                            current_anchor,
                            wait_loop,
                            &mut spawns_left,
                        );
                    } else {
                        self.handle_unattached_anim_event(
                            w,
                            &vfx,
                            hook_idx,
                            name,
                            *pos,
                            *id,
                            deploy_sources
                                .get(effect_idx)
                                .copied()
                                .unwrap_or(DeployAnimSource::Unrelated),
                            view_mode,
                            sight,
                            &mut sensors,
                            &mut spawns_left,
                        );
                    }
                }
                Effect::Anim { name, pos, id, .. } => {
                    let upper = name.to_ascii_uppercase();
                    let Some(&hook_idx) = vfx.hook_index.get(&(HookEvent::Anim, Some(upper)))
                    else {
                        continue;
                    };
                    self.handle_unattached_anim_event(
                        w,
                        &vfx,
                        hook_idx,
                        name,
                        *pos,
                        *id,
                        deploy_sources
                            .get(effect_idx)
                            .copied()
                            .unwrap_or(DeployAnimSource::Unrelated),
                        view_mode,
                        sight,
                        &mut sensors,
                        &mut spawns_left,
                    );
                }
                Effect::Maker {
                    id,
                    pos,
                    owner,
                    event: MakerEvent::Made,
                    ..
                } => {
                    // Forward-deploy maker dispatch (R05): strictly MakerEvent::Made only!
                    if owner.is_some() {
                        continue;
                    }
                    let Some(m) = w.mutation.makers.get(id) else {
                        continue;
                    };
                    if m.conversion || m.owner.is_some() {
                        continue;
                    }
                    let canon = sim_player_anim_bytes(&m.player.name);
                    let upper = String::from_utf8_lossy(&canon).to_ascii_uppercase();
                    let Some(&hook_idx) = vfx.hook_index.get(&(HookEvent::Anim, Some(upper)))
                    else {
                        continue;
                    };
                    let deploy_src = deploy_sources
                        .get(effect_idx)
                        .copied()
                        .unwrap_or(DeployAnimSource::Unrelated);
                    let source_vehicle = match deploy_src {
                        DeployAnimSource::Owned(vid) => {
                            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, vid)
                                || !point_visible(w, viewer, sight, *pos)
                            {
                                continue;
                            }
                            Some(vid)
                        }
                        DeployAnimSource::Ambiguous => {
                            if view_mode.is_restricted() || !point_visible(w, viewer, sight, *pos) {
                                continue;
                            }
                            None
                        }
                        DeployAnimSource::Unrelated => {
                            if !point_visible(w, viewer, sight, *pos) {
                                continue;
                            }
                            None
                        }
                    };
                    let wait_loop = m.player.loop_delay() > 0;
                    let exec = HookExecution {
                        hook_idx,
                        pos: *pos,
                        attached: None,
                        source_vehicle,
                        sim_anim_id: None,
                        maker_id: Some(*id),
                        is_warning: false,
                    };
                    self.schedule_anim_execution(&vfx, exec, *pos, wait_loop, &mut spawns_left);
                }
                _ => {}
            }
        }

        // 8. Continuous trails (`move_trail`, `damaged_trail`) for authorized live objects.
        self.update_trails(w, &vfx, dt_ms, view_mode, sight, &mut spawns_left);
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_unattached_anim_event(
        &mut self,
        w: &World,
        vfx: &ModVfx,
        hook_idx: usize,
        name: &str,
        pos: Pos,
        id: Option<ObjectId>,
        deploy_src: DeployAnimSource,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        sensors: &mut Option<Vec<ObjectId>>,
        spawns_left: &mut usize,
    ) {
        let viewer = view_mode.house();
        // Step 1: Deploy-event gate FIRST (N01, O01, R01).
        match deploy_src {
            DeployAnimSource::Owned(vid) => {
                if !TickEffectIndex::live_body_authorized(w, view_mode, sight, vid)
                    || !point_visible(w, viewer, sight, pos)
                {
                    return;
                }
                let wait_loop = id
                    .and_then(|aid| w.anims.anims.get(&aid))
                    .is_some_and(|s| s.player.loop_delay() > 0);
                let exec = HookExecution {
                    hook_idx,
                    pos,
                    attached: None,
                    source_vehicle: Some(vid),
                    sim_anim_id: id,
                    maker_id: None,
                    is_warning: false,
                };
                self.schedule_anim_execution(vfx, exec, pos, wait_loop, spawns_left);
                return;
            }
            DeployAnimSource::Ambiguous => {
                if view_mode.is_restricted() || !point_visible(w, viewer, sight, pos) {
                    return;
                }
                let wait_loop = id
                    .and_then(|aid| w.anims.anims.get(&aid))
                    .is_some_and(|s| s.player.loop_delay() > 0);
                let exec = HookExecution {
                    hook_idx,
                    pos,
                    attached: None,
                    source_vehicle: None,
                    sim_anim_id: id,
                    maker_id: None,
                    is_warning: false,
                };
                self.schedule_anim_execution(vfx, exec, pos, wait_loop, spawns_left);
                return;
            }
            DeployAnimSource::Unrelated => {}
        }

        // Step 2: ID-carrying sim anims.
        if let Some(anim_id) = id {
            let Some(s) = w.anims.anims.get(&anim_id) else {
                return; // Unresolved ID-carrying sim anim -> fail closed.
            };
            let wait_loop = s.player.loop_delay() > 0;
            if let Some(warning) = s.warning {
                let at = s.pos.unwrap_or(pos);
                if !warning_marker_authorized(w, view_mode, warning, at, sensors)
                    || !point_visible(w, viewer, sight, at)
                {
                    return;
                }
                let exec = HookExecution {
                    hook_idx,
                    pos: at,
                    attached: None,
                    source_vehicle: None,
                    sim_anim_id: Some(anim_id),
                    maker_id: None,
                    is_warning: true,
                };
                self.schedule_anim_execution(vfx, exec, at, wait_loop, spawns_left);
                return;
            }
            if let Some((host, disp)) = s.owner {
                if !TickEffectIndex::live_body_authorized(w, view_mode, sight, host) {
                    return;
                }
                let Some(h) = w.obj(host) else {
                    return;
                };
                let current_anchor = offset_pos(h.pos, disp);
                if !point_visible(w, viewer, sight, pos)
                    || !point_visible(w, viewer, sight, current_anchor)
                {
                    return;
                }
                let exec = HookExecution {
                    hook_idx,
                    pos: current_anchor,
                    attached: Some((host, disp)),
                    source_vehicle: None,
                    sim_anim_id: Some(anim_id),
                    maker_id: None,
                    is_warning: false,
                };
                self.schedule_anim_execution(vfx, exec, current_anchor, wait_loop, spawns_left);
                return;
            }
            if !point_visible(w, viewer, sight, pos) {
                return;
            }
            let exec = HookExecution {
                hook_idx,
                pos,
                attached: None,
                source_vehicle: None,
                sim_anim_id: Some(anim_id),
                maker_id: None,
                is_warning: false,
            };
            self.schedule_anim_execution(vfx, exec, pos, wait_loop, spawns_left);
            return;
        }

        // Step 3: ID-less anims.
        if name.eq_ignore_ascii_case(glasnost_sim::superweapons::WARNING_MARKER) {
            return; // Fail closed.
        }
        if !point_visible(w, viewer, sight, pos) {
            return;
        }
        let exec = HookExecution {
            hook_idx,
            pos,
            attached: None,
            source_vehicle: None,
            sim_anim_id: None,
            maker_id: None,
            is_warning: false,
        };
        self.schedule_anim_execution(vfx, exec, pos, false, spawns_left);
    }

    fn schedule_anim_execution(
        &mut self,
        vfx: &ModVfx,
        exec: HookExecution,
        anchor: Pos,
        wait_loop_delay: bool,
        spawns_left: &mut usize,
    ) {
        let caps = VfxTierCaps::of(self.quality);
        if wait_loop_delay {
            if self.pending_start.len() >= caps.delayed {
                self.pending_start.pop_front();
            }
            self.pending_start.push_back(PendingStartHook { exec });
            return;
        }
        let delay_ms = vfx.hooks.get(exec.hook_idx).map_or(0, |h| h.delay_ms);
        if delay_ms > 0 {
            if self.delayed.len() >= caps.delayed {
                self.delayed.pop_front();
            }
            self.delayed.push_back(DelayedHook {
                exec,
                fire_at_ms: self.clock_ms.saturating_add(i64::from(delay_ms)),
            });
        } else {
            self.fire_anim_hook(exec.hook_idx, anchor, &exec, spawns_left);
        }
    }

    // Match ModelAnimState's horizontal teleport cutoff (#635). A first
    // sighting or a jump of more than two cells only establishes a baseline.
    fn trail_moved(pos: Pos, previous: Option<(i32, i32)>) -> bool {
        let Some((x, y)) = previous else {
            return false;
        };
        let dx = i64::from(pos.x) - i64::from(x);
        let dy = i64::from(pos.y) - i64::from(y);
        let dist2 = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
        (1..=512 * 512).contains(&dist2)
    }

    fn update_trails(
        &mut self,
        w: &World,
        vfx: &ModVfx,
        dt_ms: f32,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        spawns_left: &mut usize,
    ) {
        let has_move = vfx.hooks.iter().any(|h| h.on == HookEvent::MoveTrail);
        let has_dmg = vfx.hooks.iter().any(|h| h.on == HookEvent::DamagedTrail);
        if !has_move && !has_dmg {
            self.trail_positions.clear();
            self.trail_accum.clear();
            return;
        }
        let caps = VfxTierCaps::of(self.quality);
        let viewer = view_mode.house();
        let eligible_hooks = |o: &Object| {
            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, o.id)
                || !point_visible(w, viewer, sight, o.pos)
            {
                return [None; 2];
            }
            let Some(name) = Self::object_type_name(w, o.kind, o.type_index) else {
                return [None; 2];
            };
            let upper = name.to_ascii_uppercase();
            let index = |event| {
                let hook = vfx.find_hook(event, Some(&upper))?;
                vfx.hook_index.get(&(event, hook.target.clone())).copied()
            };
            let movement = if has_move && o.kind.is_mobile() {
                index(HookEvent::MoveTrail)
            } else {
                None
            };
            let damage = if has_dmg {
                index(HookEvent::DamagedTrail).filter(|&idx| {
                    let max_hp = match o.kind {
                        SimKind::Building => w
                            .rules()
                            .buildings
                            .get(o.type_index as usize)
                            .map_or(0, |b| b.strength),
                        _ => w
                            .rules()
                            .unit(o.kind, o.type_index)
                            .map_or(0, |u| u.strength),
                    };
                    max_hp > 0
                        && i64::from(o.health) * 100
                            < i64::from(max_hp) * i64::from(vfx.hooks[idx].health_below_pct)
                })
            } else {
                None
            };
            [movement, damage]
        };

        // Release inactive keys before the first admission, even when the new
        // mover precedes the stopped one in world order. Preserve the exact
        // accumulated fraction of every continuously eligible emitter.
        self.trail_accum.retain(|&(id, idx, emitter), _| {
            let Some(o) = w.obj(id) else {
                return false;
            };
            let [movement, damage] = eligible_hooks(o);
            (damage == Some(idx)
                || (movement == Some(idx)
                    && Self::trail_moved(o.pos, self.trail_positions.get(&id).copied())))
                && emitter < vfx.hooks[idx].particles.len()
        });
        // Drop despawned units. The pass below also forgets any object that
        // loses authorization, even for one tick, before it can emit again.
        self.trail_positions
            .retain(|&id, _| w.obj(id).is_some_and(|o| o.kind.is_mobile()));
        for o in w.objects.non_terrain_values() {
            let [movement, damage] = eligible_hooks(o);
            let movement = if let Some(idx) = movement {
                let previous = self.trail_positions.insert(o.id, (o.pos.x, o.pos.y));
                Self::trail_moved(o.pos, previous).then_some(idx)
            } else {
                self.trail_positions.remove(&o.id);
                None
            };
            for idx in [movement, damage].into_iter().flatten() {
                self.tick_trail_hook(o, idx, vfx, dt_ms, caps.trails, spawns_left);
            }
        }
    }

    fn tick_trail_hook(
        &mut self,
        o: &Object,
        hook_idx: usize,
        vfx: &ModVfx,
        dt_ms: f32,
        max_trails: usize,
        spawns_left: &mut usize,
    ) {
        for (ei, &pid) in vfx.hooks[hook_idx].particles.iter().enumerate() {
            let Some(spec) = vfx.particles.get(usize::from(pid.0)) else {
                continue;
            };
            let key = (o.id, hook_idx, ei);
            if !self.trail_accum.contains_key(&key) && self.trail_accum.len() >= max_trails {
                continue;
            }
            let acc = self.trail_accum.entry(key).or_insert(0.0);
            *acc += dt_ms;
            let interval = spec.trail_interval_ms.max(32) as f32;
            // Consume every elapsed interval, even if this tick's spawn
            // allowance runs out. Only the fractional interval carries over.
            let bursts = (*acc / interval) as usize;
            *acc %= interval;
            for _ in 0..bursts.min(*spawns_left) {
                if *spawns_left == 0 {
                    break;
                }
                self.spawn_particles_from_spec(pid, o.pos, ParticleProvenance::Free, spawns_left);
            }
        }
    }

    /// Unified visible decals collector for BOTH cell-pass rebuild and paint-only update
    /// (Section 2.3, F06). Returns `(items, snapshot, paints)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn collect_visible_decals(
        &mut self,
        w: &World,
        scene: &mut Scene,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        drawn_view: Option<[i64; 4]>,
        budget: &mut SpriteDrawBudget,
        mut shade_for_pos: impl FnMut(&mut Scene, Pos) -> Shade,
    ) -> (Vec<Item>, DecalSnapshot, DecalPaintState) {
        let Some(vfx) = self.vfx.clone() else {
            self.active_decal_image_ids.clear();
            return (Vec::new(), Vec::new(), Vec::new());
        };
        let max_scale = self.gpu_tier.max_scale();
        let mut items = Vec::new();
        let mut snapshot = Vec::new();
        let mut paints = Vec::new();
        let mut sensors: Option<Vec<ObjectId>> = None;
        self.active_decal_image_ids.clear();

        if scene.rows.is_empty() {
            scene.add_row([0; 256]);
        }

        let clock = self.clock_ms;
        // A paused redraw can lose authorization. Test it before view or
        // budget culling, which must keep the decal for a later frame.
        self.decals.retain(|d| {
            let Some(resolved_pos) = d.anchor.visible_pos(w, view_mode, sight, &mut sensors) else {
                return false;
            };
            let Some(spec) = vfx.decals.get(usize::from(d.spec_id.0)) else {
                return false;
            };
            let Some(sheet) = self.sheets.get(&spec.sheet.sheet_id) else {
                return false;
            };
            let Some((x, y)) = visible_sprite_origin(sheet, resolved_pos, drawn_view) else {
                return true;
            };

            // Compute opacity (0..=255) from lifetime & fade_ms.
            let age_ms = clock.saturating_sub(d.born_ms).max(0) as f32;
            let opacity: u8 = if spec.lifetime_ms == 0 {
                255
            } else {
                let life = spec.lifetime_ms as f32;
                if age_ms >= life {
                    return false;
                }
                let fade = spec.fade_ms as f32;
                if fade > 0.0 && age_ms > life - fade {
                    let frac = ((life - age_ms) / fade).clamp(0.0, 1.0);
                    (frac * 255.0).round() as u8
                } else {
                    255
                }
            };

            // Blend culling rules (§2.3): alpha culls below 32 (< 0.125); additive culls at 0.
            let shade = shade_for_pos(scene, resolved_pos);
            let paint = match spec.blend {
                BlendMode::Alpha => {
                    if opacity < 32 {
                        return true;
                    } else if opacity > 223 {
                        Paint::Lit(shade)
                    } else if opacity > 159 {
                        Paint::Translucent(shade, Translucency::Quarter)
                    } else if opacity > 95 {
                        Paint::Translucent(shade, Translucency::Half)
                    } else {
                        Paint::Translucent(shade, Translucency::ThreeQuarter)
                    }
                }
                BlendMode::Additive => {
                    if opacity == 0 {
                        return true;
                    }
                    Paint::Additive(shade, opacity)
                }
            };

            let count = spec.sheet.frame_count().max(1) as u32;
            let frame = match spec.frame_select {
                DecalFrameSelect::Random => d.frame_seed % count,
                DecalFrameSelect::Sequence => {
                    let raw = ((age_ms / 1000.0) * spec.fps).floor().max(0.0) as u32;
                    match spec.end_mode {
                        DecalEndMode::Hold => raw.min(count - 1),
                        DecalEndMode::Loop => raw % count,
                    }
                }
            };
            let Some(image) = budget.try_frame(&mut self.frames, scene, sheet, frame, max_scale)
            else {
                return true;
            };
            self.active_decal_image_ids.insert(image);
            let (lw, lh) = scene.logical_size(image);
            snapshot.push((d.uid, image, scene.image_gen(image), x, y, lw, lh));
            paints.push((d.uid, paint));
            items.push(Item {
                image,
                x,
                y,
                test: DepthTest::Ignore,
                depth: flat(),
                paint,
                group: Group::Effects,
                provisional: false,
                object: None,
                stack: None,
            });
            true
        });
        (items, snapshot, paints)
    }

    /// Compares new decal snapshot & paints against previous frame, updating
    /// `decal_paint_dirty` and returning `(geom_changed, paint_changed)`.
    pub(crate) fn commit_decal_state(
        &mut self,
        snapshot: DecalSnapshot,
        paints: DecalPaintState,
    ) -> (bool, bool) {
        let geom_changed = snapshot != self.last_decal_snapshot;
        let paint_changed = paints != self.last_decal_paints;
        if geom_changed {
            self.last_decal_snapshot = snapshot;
            self.last_decal_paints = paints;
            self.decal_paint_dirty = false;
        } else if paint_changed {
            self.last_decal_paints = paints;
            self.decal_paint_dirty = true;
        }
        (geom_changed, paint_changed)
    }

    /// Draws textured sprite particles into `scene.items` (inside `draw_effects`,
    /// BEFORE `effects_end`) and stores the remaining `SpriteDrawBudget` for `draw_status`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_textured_particles(
        &mut self,
        w: &World,
        scene: &mut Scene,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        drawn_view: Option<[i64; 4]>,
        mut budget: SpriteDrawBudget,
    ) {
        let Some(vfx) = self.vfx.clone() else {
            self.carried_budget = Some(budget);
            return;
        };
        let max_scale = self.gpu_tier.max_scale();
        let mut sensors: Option<Vec<ObjectId>> = None;
        if scene.rows.is_empty() {
            scene.add_row([0; 256]);
        }

        self.particles.retain(|p| {
            let Some(spec) = vfx.particles.get(usize::from(p.spec_id.0)) else {
                return false;
            };
            let Some(sp) = &spec.sprite else {
                return true;
            };
            let pos = p.position();
            if !Self::particle_authorized(w, view_mode, sight, pos, &p.provenance, &mut sensors) {
                return false;
            }
            if self.gpu_tier >= GpuDegradeTier::Tier2 {
                return true;
            }
            let Some(sheet) = self.sheets.get(&sp.sheet.sheet_id) else {
                return false;
            };
            let Some((x, y)) = visible_sprite_origin(sheet, pos, drawn_view) else {
                return true;
            };
            let frac = (p.age_ms / p.lifetime_ms).clamp(0.0, 1.0);
            let color = lerp_rgba(spec.color_start, spec.color_end, frac);
            let opacity = color[3];
            let tint = StatusTint {
                rgb: [color[0], color[1], color[2]],
                mode: TintMode::Multiply,
                intensity: 31,
            };
            let shade = Shade::new(0, 1, 1000).with_tint(tint);
            let paint = match spec.blend {
                BlendMode::Alpha => {
                    if opacity < 32 {
                        return true;
                    } else if opacity > 223 {
                        Paint::Lit(shade)
                    } else if opacity > 159 {
                        Paint::Translucent(shade, Translucency::Quarter)
                    } else if opacity > 95 {
                        Paint::Translucent(shade, Translucency::Half)
                    } else {
                        Paint::Translucent(shade, Translucency::ThreeQuarter)
                    }
                }
                BlendMode::Additive => {
                    if opacity == 0 {
                        return true;
                    }
                    Paint::Additive(shade, opacity)
                }
            };
            let count = sp.sheet.frame_count().max(1) as u32;
            let raw = ((p.age_ms / 1000.0) * sp.fps).floor().max(0.0) as u32;
            let frame = if sp.loop_frames {
                raw % count
            } else {
                raw.min(count - 1)
            };
            let Some(image) = budget.try_frame(&mut self.frames, scene, sheet, frame, max_scale)
            else {
                return true;
            };
            let lz = height_lift(pos.z);
            scene.items.push(Item {
                image,
                x,
                y,
                test: DepthTest::Reader,
                depth: ItemDepth::Profile {
                    profile: Profile::Flat,
                    bias: -15 - lz,
                    companion: None,
                },
                paint,
                group: Group::Effects,
                provisional: false,
                object: None,
                stack: None,
            });
            true
        });
        self.carried_budget = Some(budget);
    }

    fn particle_authorized(
        w: &World,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        pos: Pos,
        prov: &ParticleProvenance,
        sensors: &mut Option<Vec<ObjectId>>,
    ) -> bool {
        let viewer = view_mode.house();
        if !point_visible(w, viewer, sight, pos) {
            return false;
        }
        match prov {
            ParticleProvenance::Free => true,
            ParticleProvenance::Target(endpoint) => {
                endpoint.visible_pos(w, view_mode, sight).is_some()
            }
            ParticleProvenance::Attached { host, displacement } => {
                if !TickEffectIndex::live_body_authorized(w, view_mode, sight, *host) {
                    return false;
                }
                let Some(h) = w.obj(*host) else {
                    return false;
                };
                let anchor = offset_pos(h.pos, *displacement);
                point_visible(w, viewer, sight, anchor)
            }
            ParticleProvenance::SourceVehicle { vehicle, event_pos } => {
                TickEffectIndex::live_body_authorized(w, view_mode, sight, *vehicle)
                    && point_visible(w, viewer, sight, *event_pos)
            }
            ParticleProvenance::Warning(aid) => {
                let Some(s) = w.anims.anims.get(aid) else {
                    return false;
                };
                let Some(warning) = s.warning else {
                    return false;
                };
                let at = s.pos.unwrap_or(pos);
                warning_marker_authorized(w, view_mode, warning, at, sensors)
                    && point_visible(w, viewer, sight, at)
            }
        }
    }

    /// Emits procedural beams & procedural particle `SpotGroup`s right after `draw_lines`,
    /// BEFORE `watch_sight` clipping and `vehicle_effects.after_lines` (Section 2.3).
    /// NEVER emits `SpotKind::Opaque`!
    pub(crate) fn draw_spots(
        &mut self,
        w: &World,
        scene: &mut Scene,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        drawn_view: Option<[i64; 4]>,
    ) {
        let Some(vfx) = &self.vfx else {
            return;
        };
        let caps = VfxTierCaps::of(self.quality);
        let mut spots: Vec<Spot> = Vec::new();
        let mut tested = 0usize;
        let mut sensors: Option<Vec<ObjectId>> = None;

        // 1. Beams (viewport AABB clipped before pixel expansion; NEVER SpotKind::Opaque).
        self.beams.retain(|b| {
            let Some((from_p, to_p)) = b.visible_endpoints(w, view_mode, sight) else {
                return false;
            };
            if spots.len() >= caps.spots_acc || tested >= caps.spots_test {
                return true;
            }
            let Some(spec) = vfx.beams.get(usize::from(b.spec_id.0)) else {
                return false;
            };
            let (x0, y0) = project_lifted(from_p.x, from_p.y, from_p.z);
            let (x1, y1) = project_lifted(to_p.x, to_p.y, to_p.z);
            let bias = -30 - height_lift(from_p.z.max(to_p.z));
            let frac = (b.age_ms / b.duration_ms).clamp(0.0, 1.0);
            let fade_mult = if spec.fade { 1.0 - frac } else { 1.0 };

            // Build polyline vertices using spawn-time jitter.
            let segs = usize::from(spec.arc_segments.max(1));
            let mut pts = Vec::with_capacity(segs + 1);
            pts.push((x0, y0));
            for i in 1..segs {
                let t = (i as f32) / (segs as f32);
                let (jx, jy) = b.jitter.get(i - 1).copied().unwrap_or((0, 0));
                let px = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32 + i32::from(jx);
                let py = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32 + i32::from(jy);
                pts.push((px, py));
            }
            pts.push((x1, y1));
            // Rounded or jittered vertices can coincide. Keep one degenerate
            // segment when the entire beam projects to a single point.
            pts.dedup();
            if pts.len() == 1 {
                pts.push((x1, y1));
            }

            let outer_kind = beam_spot_kind(spec.blend, spec.color, fade_mult);
            let core_kind = spec
                .core_color
                .and_then(|c| beam_spot_kind(spec.blend, c, fade_mult));

            for (i, pair) in pts.windows(2).enumerate() {
                for (kind, width, bias) in
                    [(outer_kind, spec.width, bias), (core_kind, 1, bias - 1)]
                {
                    let Some(kind) = kind else { continue };
                    raster_line_spots(
                        pair[0],
                        pair[1],
                        i == 0,
                        width,
                        bias,
                        kind,
                        drawn_view,
                        &mut spots,
                        &mut tested,
                        caps.spots_acc,
                        caps.spots_test,
                    );
                }
            }
            true
        });

        // 2. Procedural (non-sprite) particles. Even when a beam uses the
        // last spot, every remaining anchor must still pass authorization.
        self.particles.retain(|p| {
            let Some(spec) = vfx.particles.get(usize::from(p.spec_id.0)) else {
                return false;
            };
            if spec.sprite.is_some() {
                return true;
            }
            let pos = p.position();
            if !Self::particle_authorized(w, view_mode, sight, pos, &p.provenance, &mut sensors) {
                return false;
            }
            if spots.len() >= caps.spots_acc || tested >= caps.spots_test {
                return true;
            }
            let (px, py) = project_lifted(pos.x, pos.y, pos.z);
            let sz = i32::from(spec.size.clamp(1, 6));
            let x0 = px - sz / 2;
            let y0 = py - sz / 2;
            if let Some([vl, vt, vr, vb]) = drawn_view
                && (i64::from(x0 + sz) <= vl
                    || i64::from(x0) >= vr
                    || i64::from(y0 + sz) <= vt
                    || i64::from(y0) >= vb)
            {
                return true;
            }
            let frac = (p.age_ms / p.lifetime_ms).clamp(0.0, 1.0);
            let color = lerp_rgba(spec.color_start, spec.color_end, frac);
            let alpha = color[3];
            if alpha == 0 {
                return true;
            }
            let kind = match spec.blend {
                BlendMode::Additive => {
                    let premul = [0, 1, 2]
                        .map(|c| ((u32::from(color[c]) * u32::from(alpha) + 127) / 255) as u8);
                    SpotKind::Additive { rgb: premul }
                }
                BlendMode::Alpha => SpotKind::AlphaBlend {
                    rgb: [color[0], color[1], color[2]],
                    alpha,
                },
            };
            let bias = -20 - height_lift(pos.z);
            for dy in 0..sz {
                for dx in 0..sz {
                    if spots.len() >= caps.spots_acc || tested >= caps.spots_test {
                        break;
                    }
                    tested += 1;
                    let sx = x0 + dx;
                    let sy = y0 + dy;
                    if let Some([vl, vt, vr, vb]) = drawn_view
                        && (i64::from(sx) < vl
                            || i64::from(sx) >= vr
                            || i64::from(sy) < vt
                            || i64::from(sy) >= vb)
                    {
                        continue;
                    }
                    spots.push(Spot {
                        x: sx,
                        y: sy,
                        bias,
                        kind,
                    });
                }
            }
            true
        });

        if !spots.is_empty() {
            scene.spots.push(SpotGroup {
                at: usize::MAX,
                group: Group::Effects,
                provisional: false,
                spots: Arc::new(spots),
            });
        }
    }

    /// Evaluates one built-in simulation status predicate on `o` using exact verified
    /// sim APIs and mode-aware `F64` arithmetic (Section 3.2).
    pub(crate) fn eval_builtin_state(
        w: &World,
        o: &Object,
        state: BuiltinSimState,
        shown_tick: i32,
    ) -> bool {
        let mode = w.rules().mode;
        let one = glasnost_sim::combat::data::one(mode);
        match state {
            BuiltinSimState::MindControlled => glasnost_sim::mind::mind_controlled(w, o.id),
            BuiltinSimState::Phased => glasnost_sim::teleport::phasing_in(w, o.id),
            BuiltinSimState::BeingErased => glasnost_sim::econ::power::being_erased(w, o.id),
            BuiltinSimState::Deactivated => o.econ.building.unit_disabled,
            BuiltinSimState::BeingDrained => glasnost_sim::econ::power::being_drained(w, o.id),
            BuiltinSimState::Smoking => o.combat.damage_smoke.is_some(),
            BuiltinSimState::Shielded => protection::Look::of(o, shown_tick).is_some(),
            BuiltinSimState::IronCurtain => matches!(
                protection::Look::of(o, shown_tick),
                Some(protection::Look {
                    kind: glasnost_sim::superweapons::ProtectKind::Curtain,
                    ..
                })
            ),
            BuiltinSimState::ForceShield => matches!(
                protection::Look::of(o, shown_tick),
                Some(protection::Look {
                    kind: glasnost_sim::superweapons::ProtectKind::ForceShield,
                    ..
                })
            ),
            BuiltinSimState::Cloaked => o.cloak.state != CloakState::Uncloaked,
            BuiltinSimState::Slowed => o.speed_bonus.lt(one),
            BuiltinSimState::Buffed => {
                o.combat.firepower_mult.gt(one)
                    || o.combat.armour_mult.gt(one)
                    || o.speed_bonus.gt(one)
            }
            BuiltinSimState::Berserk => o.combat.berserk.is_some(),
            BuiltinSimState::Veteran => rank_of(o.combat.experience) == Rank::Veteran,
            BuiltinSimState::Elite => rank_of(o.combat.experience) == Rank::Elite,
            BuiltinSimState::Damaged => {
                let max_hp = Self::max_health(w, o);
                max_hp > 0 && i64::from(o.health) * 2 <= i64::from(max_hp)
            }
        }
    }

    fn max_health(w: &World, o: &Object) -> i32 {
        match o.kind {
            SimKind::Building => w
                .rules()
                .buildings
                .get(o.type_index as usize)
                .map_or(0, |b| b.strength),
            _ => w
                .rules()
                .unit(o.kind, o.type_index)
                .map_or(0, |u| u.strength),
        }
    }

    fn matches_tag_rule(w: &World, o: &Object, rule: &ResolvedTagRule, shown_tick: i32) -> bool {
        if let Some(ref set) = rule.unit_types
            && !set.contains(&(o.kind, o.type_index))
        {
            return false;
        }
        if let Some(st) = rule.when.state
            && !Self::eval_builtin_state(w, o, st, shown_tick)
        {
            return false;
        }
        if let Some(pct) = rule.when.health_below_pct {
            let max_hp = Self::max_health(w, o);
            if max_hp <= 0 || i64::from(o.health) * 100 >= i64::from(max_hp) * i64::from(pct) {
                return false;
            }
        }
        let mode = w.rules().mode;
        let pct_f64 =
            |p: u16| F64::from_i64(i64::from(p), mode).div(F64::from_i64(100, mode), mode);
        if let Some(p) = rule.when.speed_below_pct
            && !o.speed_bonus.lt(pct_f64(p))
        {
            return false;
        }
        if let Some(p) = rule.when.speed_above_pct
            && !o.speed_bonus.gt(pct_f64(p))
        {
            return false;
        }
        if let Some(p) = rule.when.firepower_above_pct
            && !o.combat.firepower_mult.gt(pct_f64(p))
        {
            return false;
        }
        if let Some(p) = rule.when.armour_above_pct
            && !o.combat.armour_mult.gt(pct_f64(p))
        {
            return false;
        }
        true
    }

    /// Evaluates the winning custom status style for object `o` (Section 3.2).
    /// Strictly gated on `real_type_authorized` FIRST (suppressing disguised enemies).
    pub(crate) fn winning_status_style(
        &self,
        w: &World,
        o: &Object,
        shown_tick: i32,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
    ) -> Option<ResolvedStatusStyle> {
        let vfx = self.vfx.as_ref()?;
        if vfx.statuses.is_empty() {
            return None;
        }
        if !real_type_authorized(w, view_mode, sight, o) {
            return None;
        }
        let mut best: Option<(i32, StatusId, &StatusStyleSpec)> = None;
        let mut consider = |sid: StatusId| {
            let Some(spec) = vfx.statuses.get(usize::from(sid.0)) else {
                return;
            };
            let better = match best {
                None => true,
                Some((bp, bs, _)) => spec.priority > bp || (spec.priority == bp && sid < bs),
            };
            if better {
                best = Some((spec.priority, sid, spec));
            }
        };

        // (1) Direct built-in status keys declared in `statuses`.
        for &(builtin, sid) in &vfx.builtin_statuses {
            if Self::eval_builtin_state(w, o, builtin, shown_tick) {
                consider(sid);
            }
        }
        // (2) Compiled tag_rules.
        for rule in &self.tag_rules {
            if Self::matches_tag_rule(w, o, rule, shown_tick) {
                consider(rule.status);
            }
        }
        // (3) Active timed `unit_tags`.
        if let Some(tags) = self.unit_tags.get(&o.id) {
            for sid in tags.iter() {
                consider(sid);
            }
        }

        let (_, _, spec) = best?;
        let tint = spec.tint.as_ref().map(|t| {
            let eff_intensity = if t.pulse_hz > 0.0 {
                let min_i = t.pulse_min.unwrap_or(0.0);
                let phase = (self.clock_ms as f32 / 1000.0) * t.pulse_hz * std::f32::consts::TAU;
                let wave = 0.5 + 0.5 * phase.sin();
                min_i + (t.intensity - min_i) * wave
            } else {
                t.intensity
            };
            StatusTint {
                rgb: t.color,
                mode: to_render_tint_mode(t.mode),
                intensity: (eff_intensity * 31.0).round().clamp(0.0, 31.0) as u8,
            }
        });
        let translucency = spec
            .translucency
            .and_then(|code| Translucency::from_code(i32::from(code)));
        let (overlay_sheet_id, overlay_frame) = match &spec.overlay {
            Some(ov) => {
                let count = ov.sheet.frame_count().max(1) as u32;
                let frame =
                    (((self.clock_ms as f32 / 1000.0) * ov.fps).floor().max(0.0) as u32) % count;
                (Some(ov.sheet.sheet_id), frame)
            }
            None => (None, 0),
        };
        Some(ResolvedStatusStyle {
            tint,
            translucency,
            overlay_sheet_id,
            overlay_frame,
        })
    }

    /// The effects prefix is immutable across any number of status-only redraws.
    pub(crate) fn status_budget(&self, render_scale: u32) -> SpriteDrawBudget {
        self.carried_budget
            .unwrap_or_else(|| SpriteDrawBudget::for_quality(self.quality, render_scale))
    }

    /// Emits custom status overlay sprites in `draw_status` for actually drawn bodies,
    /// enforcing `GpuDegradeTier` (`Tier2+` trims optional overlays) and carried `SpriteDrawBudget`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_status_overlay_for(
        &mut self,
        scene: &mut Scene,
        anchor: (i32, i32),
        view: Option<[i64; 4]>,
        object_code: u32,
        style: &ResolvedStatusStyle,
        budget: &mut SpriteDrawBudget,
        out: &mut Vec<Item>,
    ) {
        if self.gpu_tier >= GpuDegradeTier::Tier2 {
            return;
        }
        let Some(sheet_id) = style.overlay_sheet_id else {
            return;
        };
        let Some(sheet) = self.sheets.get(&sheet_id) else {
            return;
        };
        let Some((x, y)) = visible_sprite_at(sheet, anchor, view) else {
            return;
        };
        let Some(image) = budget.try_frame(
            &mut self.frames,
            scene,
            sheet,
            style.overlay_frame,
            self.gpu_tier.max_scale(),
        ) else {
            return;
        };
        if scene.rows.is_empty() {
            scene.add_row([0; 256]);
        }
        out.push(Item {
            image,
            x,
            y,
            test: DepthTest::Ignore,
            depth: flat(),
            paint: Paint::Row(0),
            group: Group::Effects,
            provisional: false,
            object: Some(object_code),
            stack: None,
        });
    }
}

fn visible_sprite_origin(
    sheet: &Sheet,
    pos: Pos,
    drawn_view: Option<[i64; 4]>,
) -> Option<(i32, i32)> {
    visible_sprite_at(sheet, project_lifted(pos.x, pos.y, pos.z), drawn_view)
}

/// Half-open rectangle check for decals, particles and status overlays.
/// No shade, image slot or budget is needed to cull.
fn visible_sprite_at(
    sheet: &Sheet,
    (px, py): (i32, i32),
    drawn_view: Option<[i64; 4]>,
) -> Option<(i32, i32)> {
    let (width, height) = sheet.logical_size;
    let x = px + sheet.offset.0 - width / 2;
    let y = py + sheet.offset.1 - height / 2;
    if let Some([l, t, r, b]) = drawn_view
        && (i64::from(x) >= r
            || i64::from(y) >= b
            || i64::from(x) + i64::from(width) <= l
            || i64::from(y) + i64::from(height) <= t)
    {
        return None;
    }
    Some((x, y))
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    [0, 1, 2, 3].map(|c| {
        (f32::from(a[c]) + (f32::from(b[c]) - f32::from(a[c])) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    })
}

fn beam_spot_kind(blend: BeamBlend, color: [u8; 4], fade_mult: f32) -> Option<SpotKind> {
    let alpha = ((f32::from(color[3]) * fade_mult).round().clamp(0.0, 255.0)) as u8;
    if alpha == 0 {
        return None;
    }
    match blend {
        BeamBlend::Additive => {
            let premul =
                [0, 1, 2].map(|c| ((u32::from(color[c]) * u32::from(alpha) + 127) / 255) as u8);
            Some(SpotKind::Additive { rgb: premul })
        }
        BeamBlend::Alpha => Some(SpotKind::AlphaBlend {
            rgb: [color[0], color[1], color[2]],
            alpha,
        }),
        BeamBlend::Opaque => {
            // NEVER emit SpotKind::Opaque (which ignores light_alpha)!
            Some(SpotKind::Strike {
                rgb: [color[0], color[1], color[2]],
                alpha: 255,
            })
        }
    }
}

/// Intersect the original step indices with the half-open pixel bounds on
/// one axis. Along the direction of travel the distance is `floor(|d| * k / steps)`,
/// so the first step reaching each boundary is its inverse rounded *up*.
/// Reflecting a decreasing axis swaps the inclusive and exclusive ends.
fn clip_beam_axis(
    range: &mut std::ops::Range<i64>,
    steps: i64,
    origin: i32,
    delta: i32,
    low: i64,
    high: i64,
) {
    let origin = i64::from(origin);
    if delta == 0 {
        if !(low..high).contains(&origin) {
            range.end = 0;
        }
        return;
    }
    let (near, far) = if delta > 0 {
        (low.saturating_sub(origin), high.saturating_sub(origin))
    } else {
        (
            (origin + 1).saturating_sub(high),
            (origin + 1).saturating_sub(low),
        )
    };
    let span = i64::from(delta).abs();
    let first = |distance: i64| (distance.clamp(0, span + 1) * steps + span - 1) / span;
    range.start = range.start.max(first(near));
    range.end = range.end.min(first(far));
}

#[allow(clippy::too_many_arguments)]
fn raster_line_spots(
    a: (i32, i32),
    b: (i32, i32),
    include_start: bool,
    width: u8,
    bias: i32,
    kind: SpotKind,
    view: Option<[i64; 4]>,
    spots: &mut Vec<Spot>,
    tested: &mut usize,
    max_acc: usize,
    max_test: usize,
) {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let steps = i64::from(dx.abs().max(dy.abs()));
    let horiz = dx.abs() >= dy.abs();
    let width = i32::from(width);
    let half = width / 2;
    let offsets = -half..width - half;
    // The incoming segment owns each joint. Exclude only the original
    // start, never the first pixel that survives viewport clipping.
    let mut range = i64::from(!include_start)..steps + 1;
    if let Some([left, top, right, bottom]) = view {
        if left >= right || top >= bottom {
            return;
        }
        // Only the minor axis is widened. A centre can lie just outside
        // the view if the opposite edge of the asymmetric stroke reaches it.
        let expand = |lo: i64, hi: i64, wide: bool| {
            if wide {
                (
                    lo.saturating_sub(i64::from(offsets.end - 1)),
                    hi.saturating_sub(i64::from(offsets.start)),
                )
            } else {
                (lo, hi)
            }
        };
        let (xl, xr) = expand(left, right, !horiz);
        let (yt, yb) = expand(top, bottom, horiz);
        clip_beam_axis(&mut range, steps, a.0, dx, xl, xr);
        clip_beam_axis(&mut range, steps, a.1, dy, yt, yb);
    }
    for k in range {
        let x = a.0 + (i64::from(dx) * k / steps.max(1)) as i32;
        let y = a.1 + (i64::from(dy) * k / steps.max(1)) as i32;
        for w in offsets.clone() {
            if spots.len() >= max_acc || *tested >= max_test {
                return;
            }
            *tested += 1;
            let (sx, sy) = if horiz { (x, y + w) } else { (x + w, y) };
            if let Some([vl, vt, vr, vb]) = view
                && (i64::from(sx) < vl
                    || i64::from(sx) >= vr
                    || i64::from(sy) < vt
                    || i64::from(sy) >= vb)
            {
                continue;
            }
            spots.push(Spot {
                x: sx,
                y: sy,
                bias,
                kind,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::vehicle_effects::VehicleEffects;
    use super::*;
    use crate::game::mod_package::ProviderId;
    use crate::game::mod_vfx::{
        CompiledHook, DecalSpec, HookAnchor, HookEvent, ModVfx, VfxSpriteSheet,
    };
    use glasnost_sim::combat::damage;
    use glasnost_sim::econ::shroud;
    use glasnost_sim::testkit;
    use image::{Rgba, RgbaImage};

    // Load through the real package parser, including the omitted beam width.
    #[cfg(not(target_arch = "wasm32"))]
    fn low_vfx(width: Option<u8>, core: bool) -> ModVfxPlayer {
        use crate::game::mod_package::{ModPackage, layer_presentation_content};
        use serde_json::json;
        use std::io::{Cursor, Write};
        use zip::{ZipWriter, write::SimpleFileOptions};

        let mut beam = json!({"duration_ms": 100, "color": [255, 0, 0, 255]});
        if let Some(width) = width {
            beam["width"] = json!(width);
        }
        if core {
            beam["core_color"] = json!([0, 255, 0, 255]);
        }
        let manifest =
            json!({"schema": 1, "name": "Trails", "client_only": true, "vfx": "vfx.json"});
        let vfx = json!({
            "schema": 1,
            "beams": {"line": beam},
            "particles": {"pixel": {"count": 1, "size": 1, "speed": [0, 0],
                "lifetime_ms": [500, 500], "trail_interval_ms": 100}},
            "hooks": [
                {"on": "move_trail", "particles": ["pixel"]},
                {"on": "damaged_trail", "particles": ["pixel"]}
            ]
        });
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [("mod.json", manifest), ("vfx.json", vfx)] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data.to_string().as_bytes()).unwrap();
        }
        let package = ModPackage::parse(&zip.finish().unwrap().into_inner()).unwrap();
        let (content, warnings) = layer_presentation_content(
            None,
            &[Arc::new(package)],
            glasnost_mapgen::Pack::Free,
            VfxQuality::Low,
            false,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        ModVfxPlayer::new(content.vfx, VfxQuality::Low, None)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn draw_pixels(player: &mut ModVfxPlayer, w: &World, view: Option<[i64; 4]>) -> Vec<Spot> {
        let mut scene = Scene::default();
        player.draw_spots(w, &mut scene, ViewMode::Overview, None, view);
        scene
            .spots
            .iter()
            .flat_map(|group| group.spots.iter().copied())
            .collect()
    }

    /// spec: S-0101 F1. The endpoints project to (0,0) and (60,0) or (0,60).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn beam_widths_and_core_match_both_view_edges_in_each_direction() {
        let w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        for declared in [None, Some(1), Some(2), Some(3), Some(4), Some(5)] {
            let width = i32::from(declared.unwrap_or(2));
            let low = -(width / 2);
            let high = low + width;
            for core in [false, true] {
                let mut player = low_vfx(declared, core);
                for (horizontal, end) in [
                    (true, Pos::new(256, -256, 0)),
                    (false, Pos::new(512, 512, 0)),
                ] {
                    for (a, b) in [(Pos::default(), end), (end, Pos::default())] {
                        player.beams.clear();
                        player.spawn_beam(
                            BeamId(0),
                            EffectEndpoint::Fixed(a),
                            EffectEndpoint::Fixed(b),
                        );
                        let mut section = |lo: i32, hi: i32| {
                            let view = if horizontal {
                                [30, lo, 31, hi]
                            } else {
                                [lo, 30, hi, 31]
                            };
                            draw_pixels(&mut player, &w, Some(view.map(i64::from)))
                        };
                        let pixels = section(-4, 5);
                        let outer: BTreeSet<_> = pixels
                            .iter()
                            .filter(|s| s.bias == -30)
                            .map(|s| if horizontal { s.y } else { s.x })
                            .collect();
                        assert_eq!(outer, (low..high).collect());
                        let centres: Vec<_> = pixels
                            .iter()
                            .filter(|s| s.bias == -31)
                            .map(|s| if horizontal { s.y } else { s.x })
                            .collect();
                        assert_eq!(centres, if core { vec![0] } else { vec![] });
                        for offset in [low - 1, low, high - 1, high] {
                            let expected = usize::from((low..high).contains(&offset))
                                + usize::from(core && offset == 0);
                            assert_eq!(section(offset, offset + 1).len(), expected);
                        }
                    }
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn draw_test_beam(
        player: &mut ModVfxPlayer,
        w: &World,
        a: Pos,
        b: Pos,
        segments: u8,
    ) -> Vec<Spot> {
        player.beams.clear();
        Arc::make_mut(player.vfx.as_mut().unwrap()).beams[0].arc_segments = segments;
        player.spawn_beam(
            BeamId(0),
            EffectEndpoint::Fixed(a),
            EffectEndpoint::Fixed(b),
        );
        draw_pixels(player, w, None)
    }

    /// spec: S-0101 F1. Subdivision must not brighten a translucent stroke.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn beam_joints_blend_once_per_stroke_before_clipping() {
        let w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let start = Pos::default();
        let end = Pos::new(256, -256, 0);
        for core in [false, true] {
            let mut player = low_vfx(Some(1), core);
            let beam = &mut Arc::make_mut(player.vfx.as_mut().unwrap()).beams[0];
            beam.color = [255, 0, 0, 128];
            beam.blend = BeamBlend::Alpha;
            beam.fade = false;
            for (a, b) in [(start, end), (end, start)] {
                let reference = draw_test_beam(&mut player, &w, a, b, 1);
                let pixels = draw_test_beam(&mut player, &w, a, b, 2);
                let layers = 1 + usize::from(core);
                assert_eq!(pixels.len(), 61 * layers);
                if !core {
                    assert_eq!(pixels, reference);
                }
                // Include the first surviving step past the joint in either direction.
                for x in 29..=31 {
                    let view = [x, 0, x + 1, 1];
                    let expected: Vec<_> = reference
                        .iter()
                        .filter(|s| i64::from(s.x) == x)
                        .copied()
                        .collect();
                    assert_eq!(expected.len(), layers);
                    assert_eq!(draw_pixels(&mut player, &w, Some(view)), expected);
                }
                player.spawn_beam(
                    BeamId(0),
                    EffectEndpoint::Fixed(a),
                    EffectEndpoint::Fixed(b),
                );
                assert_eq!(
                    draw_pixels(&mut player, &w, Some([30, 0, 31, 1])).len(),
                    2 * layers
                );
            }
        }
    }

    /// spec: S-0101 F1. Many more subdivisions than pixels repeat the
    /// first, intermediate and last vertices of this short vertical beam.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn repeated_beam_vertices_preserve_stroke_width_and_zero_length_pixel() {
        let w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let origin = Pos::default();
        let end = Pos::new(18, 18, 0); // (0, 2)
        for (a, b, width, count) in [
            (origin, end, 3, 9),
            (end, origin, 3, 9),
            (origin, origin, 1, 1),
        ] {
            let mut player = low_vfx(Some(width), false);
            let reference = draw_test_beam(&mut player, &w, a, b, 1);
            assert_eq!(reference.len(), count);
            assert_eq!(draw_test_beam(&mut player, &w, a, b, 16), reference);
            assert_eq!(draw_pixels(&mut player, &w, Some([0, 0, 1, 1])).len(), 1);
        }
    }

    /// spec: S-0101 F1. The first beam spans -1100..=60 in logical pixels.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn clipped_crossing_leaves_low_budget_for_later_beam_and_particle() {
        let w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let left = Pos::new(-4694, 4694, 0);
        let right = Pos::new(256, -256, 0);
        let view = [0, -4, 48, 40];
        for (a, b) in [(left, right), (right, left)] {
            let mut player = low_vfx(Some(3), false);
            for (from, to) in [(a, b), (Pos::new(256, 256, 0), Pos::new(384, 128, 0))] {
                player.spawn_beam(
                    BeamId(0),
                    EffectEndpoint::Fixed(from),
                    EffectEndpoint::Fixed(to),
                );
            }
            let mut budget = VfxTierCaps::of(VfxQuality::Low).spawns_per_tick;
            player.spawn_particles_from_spec(
                ParticleId(0),
                Pos::new(192, 64, 0),
                ParticleProvenance::Free,
                &mut budget,
            );
            let pixels = draw_pixels(&mut player, &w, Some(view));
            player.set_quality(VfxQuality::High);
            let mut reference = draw_pixels(&mut player, &w, None);
            assert_eq!(reference.len(), (1161 + 31) * 3 + 1);
            reference.retain(|s| (0..48).contains(&s.x) && (-4..40).contains(&s.y));
            assert_eq!(pixels, reference);
            assert_eq!(pixels.len(), (48 + 31) * 3 + 1);
            assert_eq!(pixels.last().map(|s| (s.x, s.y)), Some((15, 15)));
        }
    }

    #[test]
    fn clipped_steps_preserve_oblique_rounding_and_skip_disjoint_strokes() {
        let kind = SpotKind::Additive { rgb: [255; 3] };
        let caps = VfxTierCaps::of(VfxQuality::Low);
        let view = [0, 0, 48, 40];
        for (from, to) in [
            ((-1100, 10), (60, 10)),
            ((-1100, -357), (60, 37)),
            ((-291, -1100), (33, 71)),
            ((-100, 10), (10, -100)), // bounding box crosses the view, stroke misses
            ((48, 4), (48, 4)),
        ] {
            for (a, b) in [(from, to), (to, from)] {
                let (mut reference, mut pixels) = (Vec::new(), Vec::new());
                let (mut full, mut tested) = (0, 0);
                raster_line_spots(
                    a,
                    b,
                    true,
                    3,
                    0,
                    kind,
                    None,
                    &mut reference,
                    &mut full,
                    usize::MAX,
                    usize::MAX,
                );
                reference.retain(|s| (0..48).contains(&s.x) && (0..40).contains(&s.y));
                raster_line_spots(
                    a,
                    b,
                    true,
                    3,
                    0,
                    kind,
                    Some(view),
                    &mut pixels,
                    &mut tested,
                    caps.spots_acc,
                    caps.spots_test,
                );
                assert_eq!(pixels, reference);
                assert!(tested <= 48 * 3);
                if reference.is_empty() {
                    assert_eq!(tested, 0);
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn add_cart_move_hook(player: &mut ModVfxPlayer) {
        let vfx = Arc::make_mut(player.vfx.as_mut().unwrap());
        let mut hook = vfx.find_hook(HookEvent::MoveTrail, None).unwrap().clone();
        hook.target = Some("CART".into());
        vfx.hook_index
            .insert((hook.on, hook.target.clone()), vfx.hooks.len());
        vfx.hooks.push(hook);
    }

    // design: #635. Watch fog uses active sight (spec: S-0409 claims 8, 19).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn exact_and_wildcard_trails_follow_visible_drive_hover_jumpjet_and_walk_displacement() {
        use glasnost_rules::sim::Locomotor;

        let house = HouseId(0);
        let mode = ViewMode::WatchedHouse { house, fog: true };
        for exact in [true, false] {
            for loco in [
                Locomotor::Drive,
                Locomotor::Hover,
                Locomotor::Jumpjet,
                Locomotor::Walk,
            ] {
                let mut rules = testkit::combat_ruleset();
                rules.sim.vehicles.get_mut("CART").unwrap().locomotor = Some(loco);
                let mut w = testkit::game_with(&rules, 40, 3);
                let cell = testkit::mid(40, 0, 0);
                let id = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, cell, 0);
                let pos = w.obj(id).unwrap().pos;
                shroud::area_reveal(&mut w, house, pos, 4);
                let full = watch_cells(&mut w, id, &[pos]);
                let hidden = watch_cells(&mut w, id, &[]);
                // An owned body remains known when its point drops out of sight.
                assert!(hidden.visible(&w, id));
                assert!(!point_visible(&w, Some(house), Some(&hidden), pos));
                if let Some(drive) = &mut w.obj_mut(id).unwrap().drive {
                    drive.step = 1; // Even a stopped driver can have nonzero progress.
                }
                let mut player = low_vfx(None, false);
                if exact {
                    add_cart_move_hook(&mut player);
                }
                let key = (HookEvent::MoveTrail, exact.then(|| "CART".to_owned()));
                let idx = player.vfx.as_ref().unwrap().hook_index[&key];
                let mut tick = |dx, sight: &WatchSight| {
                    w.obj_mut(id).unwrap().pos.x += dx;
                    player.take_effects(
                        &w,
                        &[],
                        &TickEffectIndex::build(&[]),
                        &[],
                        50.0,
                        mode,
                        Some(sight),
                    );
                    assert!(player.trail_accum.keys().all(|&k| k == (id, idx, 0)));
                    let count = player.particles.len();
                    player.particles.clear();
                    count
                };
                assert_eq!(tick(0, &full), 0);
                for _ in 0..3 {
                    assert_eq!(tick(1, &full), 0);
                    assert_eq!(tick(1, &full), 1);
                }
                assert_eq!(tick(1, &full), 0);
                assert_eq!(tick(0, &full), 0); // Stop discards the half interval.
                assert_eq!(tick(1, &full), 0);
                assert_eq!(tick(1, &hidden), 0);
                assert_eq!(tick(1, &full), 0); // Reacquiring sight only reseeds.
                assert_eq!(tick(1, &full), 0);
                assert_eq!(tick(1, &full), 1);
            }
        }
    }

    // design: #635. An enemy disguise hides its real type (spec: S-0516 claims 28, 29, 37).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn movement_trails_reseed_on_teleport_disguise_and_view_reset_without_gating_damage() {
        use glasnost_sim::cloak::disguise::{Disguise, DisguiseAs};

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let cell = testkit::mid(40, 0, 0);
        let id = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 1, cell, 0);
        let house = HouseId(0);
        shroud::area_reveal(&mut w, house, Pos::centre(cell, 0), 6);
        let mut player = low_vfx(None, false);
        let tick = |player: &mut ModVfxPlayer, w: &World| {
            player.particles.clear();
            player.take_effects(
                w,
                &[],
                &TickEffectIndex::build(&[]),
                &[],
                100.0,
                ViewMode::LocalPlayer(house),
                None,
            );
            player.particles.len()
        };
        w.obj_mut(id).unwrap().health = 1;
        assert_eq!(tick(&mut player, &w), 1); // Damage begins on first sight.
        w.obj_mut(id).unwrap().pos.z += 1;
        assert_eq!(tick(&mut player, &w), 1);
        w.obj_mut(id).unwrap().pos.y += 512;
        assert_eq!(tick(&mut player, &w), 2);
        let pos = &mut w.obj_mut(id).unwrap().pos;
        pos.y -= 512;
        pos.x += 1; // Just beyond the radial cutoff.
        assert_eq!(tick(&mut player, &w), 1);
        w.obj_mut(id).unwrap().pos.y -= 1;
        assert_eq!(tick(&mut player, &w), 2);

        w.obj_mut(id).unwrap().cloak.disguise = Some(Disguise {
            what: Some(DisguiseAs::Vehicle(0)),
            house: Some(house),
            since: 0,
        });
        w.obj_mut(id).unwrap().pos.x += 1;
        assert_eq!(tick(&mut player, &w), 0);
        assert!(player.trail_accum.is_empty());
        assert!(player.trail_positions.is_empty());
        w.obj_mut(id).unwrap().cloak.disguise = None;
        w.obj_mut(id).unwrap().pos.x += 1;
        assert_eq!(tick(&mut player, &w), 1);
        w.obj_mut(id).unwrap().pos.x += 1;
        assert_eq!(tick(&mut player, &w), 2);
        player.reset(Some(w.rules()));
        w.obj_mut(id).unwrap().pos.x += 1;
        assert_eq!(tick(&mut player, &w), 1);
        glasnost_sim::objects::remove(&mut w, id);
        assert_eq!(tick(&mut player, &w), 0);
        assert!(player.trail_positions.is_empty());
        assert!(player.trail_accum.is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn low_trails_reclaim_stopped_repaired_and_replaced_hooks_before_admission() {
        let caps = VfxTierCaps::of(VfxQuality::Low);
        let tick = |player: &mut ModVfxPlayer, w: &mut World, moving: &[ObjectId], dt| {
            for &id in moving {
                w.obj_mut(id).unwrap().pos.x += 1;
            }
            player.take_effects(
                w,
                &[],
                &TickEffectIndex::build(&[]),
                &[],
                dt,
                ViewMode::Overview,
                None,
            );
            assert!(player.trail_accum.len() <= caps.trails);
        };
        for (damaged, replace_hook) in [(false, false), (true, false), (false, true)] {
            let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
            let mut player = low_vfx(None, false);
            let ids: Vec<_> = (0..=caps.trails)
                .map(|i| {
                    let cell = testkit::mid(40, (i % 12) as i32 - 6, (i / 12) as i32 - 5);
                    testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, cell, 0)
                })
                .collect();
            let (new, control) = (ids[0], ids[1]);
            let healthy = w.obj(control).unwrap().health;
            tick(&mut player, &mut w, &[], 100.0);
            assert!(player.trail_accum.is_empty());
            // Fill the cap, leaving one control on the other hook. The
            // newcomer has the lowest id and must not wait for a later tick.
            for &id in &ids[1..] {
                if damaged != (id == control) {
                    w.obj_mut(id).unwrap().health = 1;
                }
            }
            let moving = if damaged { &ids[1..2] } else { &ids[2..] };
            tick(&mut player, &mut w, moving, 100.0);
            assert_eq!(player.trail_accum.len(), caps.trails);
            assert_eq!(player.particles.len(), caps.spawns_per_tick);
            // Panning away culls the pixels without changing the pool or the clocks.
            assert!(draw_pixels(&mut player, &w, Some([-100, -100, -90, -90])).is_empty());
            assert_eq!(
                draw_pixels(&mut player, &w, None).len(),
                caps.spawns_per_tick
            );
            player.particles.clear();
            tick(&mut player, &mut w, moving, 40.0);

            let moving = if replace_hook {
                // An exact hook supersedes the wildcard for every mover.
                add_cart_move_hook(&mut player);
                moving
            } else if damaged {
                for &id in &ids[2..] {
                    w.obj_mut(id).unwrap().health = healthy;
                }
                &ids[..2]
            } else {
                &ids[..1]
            };
            // Only the continuously eligible control keeps its first 40 ms.
            tick(&mut player, &mut w, moving, 60.0);
            assert_eq!(
                player.trail_accum.len(),
                if replace_hook { caps.trails } else { 2 }
            );
            let emitted = |p: &ActiveParticle, w: &World, id| {
                let at = w.obj(id).unwrap().pos;
                (p.x, p.y) == (at.x as f32, at.y as f32)
            };
            assert_eq!(player.particles.len(), 1);
            assert!(emitted(&player.particles[0], &w, control));
            player.particles.clear();
            tick(&mut player, &mut w, moving, 40.0);
            if replace_hook {
                assert_eq!(player.particles.len(), caps.spawns_per_tick);
                let vfx = player.vfx.as_ref().unwrap();
                let old = vfx.hook_index[&(HookEvent::MoveTrail, None)];
                assert!(player.trail_accum.keys().all(|&(_, idx, _)| idx != old));
            } else {
                assert_eq!(player.particles.len(), 1);
                assert!(emitted(&player.particles[0], &w, new));
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn slow_trail_ticks_consume_all_intervals_even_when_spawns_are_exhausted() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let id = testkit::spawn(
            &mut w,
            SimKind::Vehicle,
            "CART",
            0,
            testkit::mid(40, 0, 0),
            0,
        );
        let o = w.obj(id).unwrap();
        let caps = VfxTierCaps::of(VfxQuality::Low);
        for ticks in [&[100.0][..], &[25.0; 4][..]] {
            for saturated in [false, true] {
                let mut player = low_vfx(None, false);
                Arc::make_mut(player.vfx.as_mut().unwrap()).particles[0].trail_interval_ms = 32;
                let vfx = player.vfx.clone().unwrap();
                let idx = vfx.hook_index[&(HookEvent::MoveTrail, None)];
                let tick = |player: &mut ModVfxPlayer, dt, mut left| {
                    player.tick_trail_hook(o, idx, &vfx, dt, caps.trails, &mut left);
                };
                for &dt in ticks {
                    tick(
                        &mut player,
                        dt,
                        if saturated { 0 } else { caps.spawns_per_tick },
                    );
                }
                assert_eq!(player.particles.len(), if saturated { 0 } else { 3 });
                assert_eq!(player.trail_accum[&(id, idx, 0)], 4.0);
                player.particles.clear();
                for expected in [0, 1, 1, 2] {
                    tick(&mut player, 16.0, caps.spawns_per_tick);
                    assert_eq!(player.particles.len(), expected);
                }
                assert_eq!(player.trail_accum[&(id, idx, 0)], 4.0);
            }
        }
    }

    #[test]
    fn unit_tags_inline_refresh_expiry_and_shortest_remaining_eviction() {
        let mut tags = UnitTags::default();
        for i in 0..8u16 {
            tags.insert(StatusId(i), 1000 + i64::from(i) * 100);
        }
        assert_eq!(tags.len(), 8);
        // Refreshing existing tag extends expiry via max without evicting.
        tags.insert(StatusId(0), 5000);
        assert_eq!(tags.len(), 8);
        // 9th distinct tag evicts StatusId(1) (shortest remaining = 1100, since 0 is now 5000).
        tags.insert(StatusId(99), 2000);
        assert_eq!(tags.len(), 8);
        let ids: Vec<StatusId> = tags.iter().collect();
        assert!(!ids.contains(&StatusId(1)));
        assert!(ids.contains(&StatusId(0)));
        assert!(ids.contains(&StatusId(99)));
        // Prune at 1500 removes tags <= 1500.
        tags.prune(1500);
        let remaining: Vec<StatusId> = tags.iter().collect();
        assert!(!remaining.contains(&StatusId(2))); // 1200
        assert!(!remaining.contains(&StatusId(5))); // 1500
        assert!(remaining.contains(&StatusId(6))); // 1600
    }

    fn burst_vfx(w: &World) -> ModVfx {
        use crate::game::mod_vfx::{ParticleEmitterSpec, ParticleSpriteSpec};
        let weapon = w.rules().combat.weapons[0].name.to_ascii_uppercase();
        let emitter = ParticleEmitterSpec {
            count: 1,
            lifetime_ms: [1000; 2],
            speed: [0.0; 2],
            spread_deg: 0.0,
            gravity: 0.0,
            drag: 0.0,
            z_offset: 0,
            size: 2,
            color_start: [255; 4],
            color_end: [255; 4],
            blend: BlendMode::Alpha,
            trail_interval_ms: 0,
            sprite: None,
        };
        let sprite = ParticleSpriteSpec {
            sheet: VfxSpriteSheet {
                file: "burst.png".into(),
                image: Arc::new(RgbaImage::from_pixel(2, 2, Rgba([255; 4]))),
                sheet_id: 0,
                columns: 1,
                rows: 1,
                scale: 1,
                physical_size: (2, 2),
                logical_size: (2, 2),
                offset: [0; 2],
            },
            fps: 1.0,
            loop_frames: false,
        };
        let mut vfx = ModVfx::default();
        vfx.particles.push(ParticleEmitterSpec {
            sprite: Some(sprite),
            ..emitter.clone()
        });
        vfx.particles.push(emitter);
        vfx.hooks.push(CompiledHook {
            on: HookEvent::Weapon,
            target: Some(weapon.clone()),
            particles: vec![ParticleId(0), ParticleId(1)],
            beams: vec![],
            decals: vec![],
            anchor: HookAnchor::Target,
            apply_status: None,
            health_below_pct: 50,
            delay_ms: 0,
            provider: ProviderId::Loose,
        });
        vfx.hook_index.insert((HookEvent::Weapon, Some(weapon)), 0);
        // Delays are legal on animation hooks. An attached ShotAnim must
        // recheck the same host both at release and on every later draw.
        vfx.hooks.push(CompiledHook {
            on: HookEvent::Anim,
            target: Some("BURST".into()),
            delay_ms: 50,
            ..vfx.hooks[0].clone()
        });
        vfx.hook_index
            .insert((HookEvent::Anim, Some("BURST".into())), 1);
        vfx
    }

    fn add_burst_decal(vfx: &mut ModVfx) {
        let sheet = vfx.particles[0].sprite.as_ref().unwrap().sheet.clone();
        vfx.decals.push(DecalSpec {
            id: "mark".into(),
            sheet,
            frame_select: DecalFrameSelect::Random,
            fps: 1.0,
            end_mode: DecalEndMode::Hold,
            lifetime_ms: 0,
            fade_ms: 0,
            blend: BlendMode::Alpha,
            provider: ProviderId::Loose,
        });
    }

    #[test]
    fn failed_sprite_lookups_preserve_low_budget_for_cached_frames() {
        let w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        let mut vfx = burst_vfx(&w);
        let sprite = vfx.particles[0].sprite.as_mut().unwrap();
        sprite.fps = 2.0;
        sprite.sheet.image = Arc::new(RgbaImage::from_pixel(1024, 512, Rgba([255; 4])));
        sprite.sheet.columns = 2;
        sprite.sheet.logical_size = (512, 512);
        sprite.sheet.physical_size = (512, 512);
        add_burst_decal(&mut vfx);
        vfx.decals[0].frame_select = DecalFrameSelect::Sequence;
        let mut player = ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::Low, Some(w.rules()));
        let mut scene = Scene::default();
        const PIXELS: usize = 512 * 512;
        player.frames = Frames::with_cap(5 * PIXELS);
        let initial = SpriteDrawBudget::for_quality(VfxQuality::Low, 1);
        let mut overlays = Vec::new();
        let style = |overlay_frame| ResolvedStatusStyle {
            tint: None,
            translucency: None,
            overlay_sheet_id: Some(0),
            overlay_frame,
        };
        // A culled frame (touching the left edge) or an unaffordable frame
        // must not take the only cache slot.
        for (view, draws) in [
            (Some([256, 0, 512, 512]), initial.remaining_draws),
            (None, 0),
        ] {
            let mut budget = SpriteDrawBudget {
                remaining_draws: draws,
                ..initial
            };
            player.draw_status_overlay_for(
                &mut scene,
                (0, 0),
                view,
                1,
                &style(0),
                &mut budget,
                &mut overlays,
            );
            assert_eq!(budget.remaining_draws, draws);
            assert!(overlays.is_empty());
            assert_eq!(player.frames.len(), 0);
        }
        let hot = player
            .frames
            .try_get(&mut scene, &player.sheets[&0], 1)
            .unwrap();
        let check = |items: &[Item], remaining: SpriteDrawBudget| {
            assert_eq!(items.len(), 1);
            assert_eq!(items[0].image, hot);
            assert_eq!(remaining.remaining_draws, initial.remaining_draws - 1);
            assert_eq!(
                remaining.remaining_sampled_px,
                initial.remaining_sampled_px - PIXELS
            );
            assert_eq!(
                remaining.remaining_screen_px,
                initial.remaining_screen_px - PIXELS
            );
        };
        let mode = ViewMode::Overview;
        let mut left = 2;
        for _ in 0..2 {
            player.spawn_particles_from_spec(
                ParticleId(0),
                pos,
                ParticleProvenance::Free,
                &mut left,
            );
        }
        player.particles[1].age_ms = 500.0; // cell 0 is cold, cell 1 is cached
        player.draw_textured_particles(&w, &mut scene, mode, None, None, initial);
        check(&scene.items, player.status_budget(1));

        scene.items.clear();
        player.particles.pop_front();
        player.spawn_decal(
            DecalId(0),
            DecalAnchor::Ground {
                pos,
                kill_hidden_from: None,
            },
        );
        let mut budget = initial;
        let (decals, _, _) =
            player.collect_visible_decals(&w, &mut scene, mode, None, None, &mut budget, |_, _| {
                Shade::new(0, 1, 1000)
            });
        assert!(decals.is_empty());
        player.draw_textured_particles(&w, &mut scene, mode, None, None, budget);
        check(&scene.items, player.status_budget(1));

        let mut budget = initial;
        for frame in [0, 1] {
            player.draw_status_overlay_for(
                &mut scene,
                (0, 0),
                None,
                1,
                &style(frame),
                &mut budget,
                &mut overlays,
            );
        }
        check(&overlays, budget);
    }

    fn watch_cells(w: &mut World, host: ObjectId, points: &[Pos]) -> WatchSight {
        let house = HouseId(0);
        let cells = points
            .iter()
            .map(|p| w.cells.idx(p.cell()).unwrap() as u32)
            .collect();
        w.obj_mut(host).unwrap().econ.sight.sight = Some(shroud::Applied {
            owner: Some(house),
            houses: vec![house],
            cells,
        });
        WatchSight::new(w, house, true)
    }

    fn deploy_events(w: &mut World, pos: Pos, loop_delay: i32) -> [Effect; 2] {
        deploy_events_with_id(w, pos, loop_delay, ObjectId(9001))
    }

    fn deploy_events_with_id(
        w: &mut World,
        pos: Pos,
        loop_delay: i32,
        id: ObjectId,
    ) -> [Effect; 2] {
        use glasnost_sim::anim_clock::{AnimQuirks, Env, Playback, Player};
        struct Fixed;
        impl Env for Fixed {
            fn follow_up(&mut self, _: &[u8]) -> Playback {
                Playback::missing()
            }
            fn draw(&mut self, lo: i32, _: i32) -> i32 {
                lo
            }
            fn speed(&self) -> u8 {
                3
            }
            fn normalise(&self) -> bool {
                false
            }
        }
        w.mutation.makers.insert(
            id,
            glasnost_sim::mutation::Maker {
                anim: None,
                player: Player::create(
                    b"BURST",
                    Playback::missing(),
                    w.tick,
                    None,
                    glasnost_sim::anim_clock::Creation {
                        loop_delay,
                        ..Default::default()
                    },
                    &mut Fixed,
                    &AnimQuirks::default(),
                ),
                pos,
                layer: glasnost_sim::world::Layer::Ground,
                owner: None,
                spot: (pos.cell(), 0),
                conversion: false,
            },
        );
        [
            Effect::Maker {
                id,
                name: "BURST".into(),
                pos,
                owner: None,
                frame: 0,
                event: MakerEvent::Made,
            },
            Effect::Anim {
                name: "BURST".into(),
                pos,
                delay: None,
                reverse: false,
                z_adjust: None,
                id: None,
            },
        ]
    }

    /// spec: S-0409 claims 2 and 8. Only the original event cell loses sight.
    #[test]
    fn immediate_and_delayed_maker_and_anim_particles_require_the_deploy_cell() {
        let house = HouseId(0);
        let mode = ViewMode::WatchedHouse { house, fog: true };
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        let next = offset_pos(pos, Pos::new(256, 0, 0));
        let vehicle = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, pos.cell(), 0);
        shroud::area_reveal(&mut w, house, pos, 4);
        let full = watch_cells(&mut w, vehicle, &[pos, next]);
        let partial = watch_cells(&mut w, vehicle, &[next]);
        let events = deploy_events(&mut w, pos, 0);
        for event in &events {
            for delay in [0, 50] {
                w.obj_mut(vehicle).unwrap().pos = pos;
                let mut vfx = burst_vfx(&w);
                vfx.hooks[1].delay_ms = delay;
                let mut player =
                    ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::High, Some(w.rules()));
                let batch = std::slice::from_ref(event);
                player.take_effects(
                    &w,
                    batch,
                    &TickEffectIndex::build(batch),
                    &[DeployAnimSource::Owned(vehicle)],
                    50.0,
                    mode,
                    Some(&full),
                );
                if delay > 0 {
                    assert!(player.particles.is_empty());
                    player.take_effects(
                        &w,
                        &[],
                        &TickEffectIndex::build(&[]),
                        &[],
                        50.0,
                        mode,
                        Some(&full),
                    );
                }
                assert_eq!(player.particles.len(), 2);
                w.obj_mut(vehicle).unwrap().pos = next;
                for particle in &mut player.particles {
                    particle.vx = 320.0;
                }
                for _ in 0..8 {
                    player.take_effects(
                        &w,
                        &[],
                        &TickEffectIndex::build(&[]),
                        &[],
                        100.0,
                        mode,
                        Some(&full),
                    );
                }
                assert!(player.particles.iter().all(|p| p.position() == next));
                assert!(TickEffectIndex::live_body_authorized(
                    &w,
                    mode,
                    Some(&partial),
                    vehicle
                ));
                assert!(point_visible(&w, Some(house), Some(&partial), next));
                assert!(!point_visible(&w, Some(house), Some(&partial), pos));
                let mut scene = Scene::default();
                for (sight, expected) in [(&full, 1), (&partial, 0), (&full, 0)] {
                    scene.items.clear();
                    scene.spots.clear();
                    player.draw_textured_particles(
                        &w,
                        &mut scene,
                        mode,
                        Some(sight),
                        None,
                        SpriteDrawBudget::for_quality(VfxQuality::High, 1),
                    );
                    player.draw_spots(&w, &mut scene, mode, Some(sight), None);
                    assert_eq!(scene.items.len(), expected);
                    assert_eq!(scene.spots.len(), expected);
                }
                assert!(player.particles.is_empty());
            }
        }
    }

    struct BurstPlayers {
        vfx: ModVfxPlayer,
        legacy: VehicleEffects,
        mode: ViewMode,
    }

    impl BurstPlayers {
        fn new(w: &World, mode: ViewMode) -> Self {
            let mut vfx = burst_vfx(w);
            add_burst_decal(&mut vfx);
            vfx.hooks[1].delay_ms = 150;
            vfx.hooks[1].decals.push(DecalId(0));
            let sheet = crate::art::EffectGrid::new("burst.png".into(), 8, 1, [0; 2], 1)
                .with_decoded(Arc::new(RgbaImage::from_pixel(16, 2, Rgba([255; 4]))), 0)
                .unwrap();
            let effects = crate::game::mod_package::ModEffects {
                anims: BTreeMap::from([("BURST".into(), sheet)]),
                ..Default::default()
            };
            Self {
                vfx: ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::Low, Some(w.rules())),
                legacy: VehicleEffects::from_mod_effects(effects, false),
                mode,
            }
        }

        fn tick(&mut self, w: &World, sight: Option<&WatchSight>, sources: &[DeployAnimSource]) {
            let index = TickEffectIndex::build(&w.effects);
            self.vfx
                .take_effects(w, &w.effects, &index, sources, 50.0, self.mode, sight);
            self.legacy
                .tick_with_context(w, self.mode, sight, &index, sources);
        }

        fn check(&mut self, w: &World, sight: Option<&WatchSight>, bursts: usize) {
            assert!(self.vfx.pending_start.is_empty());
            assert!(self.vfx.delayed.is_empty());
            assert_eq!(self.vfx.particles.len(), 2 * bursts);
            assert_eq!(self.vfx.decals.len(), bursts);
            let mut scene = Scene::default();
            self.legacy.draw_with_mode(&mut scene, w, self.mode, sight);
            assert_eq!(scene.items.len(), bursts);
        }
    }

    /// spec: S-0409 claims 2 and 8, S-0517 claim 4, S-0611 claim 8.
    /// Both restricted consumers must capture just the visible burst, whether
    /// the hidden enemy deploy is absent, earlier or later in the batch.
    #[test]
    fn distant_hidden_deploy_preserves_local_and_watched_anim_and_maker_bursts() {
        use super::super::model_anim::{attribute_deploy_events, snapshot_vehicle_states};
        use glasnost_sim::econ::inplace::Form;

        let house = HouseId(0);
        for maker in [false, true] {
            let mut rules = testkit::combat_ruleset();
            rules.sim.vehicles.get_mut("CART").unwrap().deploying_anim = Some("BURST".into());
            rules
                .registries
                .entry("animations".into())
                .or_default()
                .push("BURST".into());
            rules.sim.animations.insert(
                "BURST".into(),
                glasnost_rules::sim::AnimationType {
                    make_infantry: maker.then_some(0),
                    ..Default::default()
                },
            );
            let mut w = testkit::game_with(&rules, 40, 3);
            let host = testkit::spawn(
                &mut w,
                SimKind::Vehicle,
                "CART",
                0,
                testkit::mid(40, 0, 0),
                0,
            );
            let enemy = testkit::spawn(
                &mut w,
                SimKind::Vehicle,
                "CART",
                1,
                testkit::mid(40, 12, 0),
                0,
            );
            let p = w.obj(host).unwrap().pos;
            let q = w.obj(enemy).unwrap().pos;
            shroud::area_reveal(&mut w, house, p, 4);
            let watch = watch_cells(&mut w, host, &[p]);
            let prev = snapshot_vehicle_states(&w);
            let event = |w: &mut World, pos, id| {
                let [made, anim] = deploy_events_with_id(w, pos, 0, id);
                if maker { made } else { anim }
            };
            let visible = event(&mut w, p, ObjectId(9001));
            let hidden = event(&mut w, q, ObjectId(9002));

            for (batch, expected) in [
                (vec![visible.clone()], vec![DeployAnimSource::Unrelated]),
                (
                    vec![visible.clone(), hidden.clone()],
                    vec![DeployAnimSource::Unrelated, DeployAnimSource::Owned(enemy)],
                ),
                (
                    vec![hidden, visible],
                    vec![DeployAnimSource::Owned(enemy), DeployAnimSource::Unrelated],
                ),
            ] {
                if batch.len() > 1 {
                    w.obj_mut(enemy).unwrap().econ.deploy.form = Form::Deploying { since: w.tick };
                }
                w.effects = batch;
                let index = TickEffectIndex::build(&w.effects);
                let sources = attribute_deploy_events(&w, &w.effects, &index, &prev);
                assert_eq!(sources, expected);
                for (mode, sight) in [
                    (ViewMode::LocalPlayer(house), None),
                    (ViewMode::WatchedHouse { house, fog: true }, Some(&watch)),
                ] {
                    assert!(point_visible(&w, Some(house), sight, p));
                    assert!(!point_visible(&w, Some(house), sight, q));
                    let mut players = BurstPlayers::new(&w, mode);
                    Arc::make_mut(players.vfx.vfx.as_mut().unwrap()).hooks[1].delay_ms = 0;
                    players.tick(&w, sight, &sources);
                    assert!(players.legacy.playing_positions().eq([p]));
                    players.check(&w, sight, 1);
                    assert!(
                        players
                            .vfx
                            .particles
                            .iter()
                            .all(|particle| particle.position() == p)
                    );
                }
            }
        }
    }

    /// spec: S-0409 claims 2 and 8, S-0109 claim 11. Lose the original cell
    /// for one tick during both a maker loop delay and an animation hook delay.
    #[test]
    fn temporary_deploy_cell_loss_cancels_both_waiting_queues_and_legacy_maker() {
        let house = HouseId(0);
        let mode = ViewMode::WatchedHouse { house, fog: true };
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        let next = offset_pos(pos, Pos::new(256, 0, 0));
        let vehicle = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, pos.cell(), 0);
        shroud::area_reveal(&mut w, house, pos, 4);
        let full = watch_cells(&mut w, vehicle, &[pos, next]);
        let partial = watch_cells(&mut w, vehicle, &[next]);
        let mut players = BurstPlayers::new(&w, mode);
        let sources = [DeployAnimSource::Owned(vehicle); 2];
        w.effects = deploy_events(&mut w, pos, 3).into();
        players.tick(&w, Some(&full), &sources);
        assert_eq!(players.vfx.pending_start.len(), 1);
        assert_eq!(players.vfx.delayed.len(), 1);
        w.effects.clear();
        w.obj_mut(vehicle).unwrap().pos = next;
        players.tick(&w, Some(&partial), &[]);
        assert!(players.vfx.pending_start.is_empty());
        assert!(players.vfx.delayed.is_empty());
        // Restore the ready maker and full sight without sending another event.
        let fresh = deploy_events(&mut w, pos, 0);
        for _ in 0..3 {
            players.tick(&w, Some(&full), &[]);
        }
        players.check(&w, Some(&full), 0);
        w.effects = fresh.into();
        players.tick(&w, Some(&full), &sources);
        w.effects.clear();
        for _ in 0..3 {
            players.tick(&w, Some(&full), &[]);
        }
        players.check(&w, Some(&full), 2);
    }

    /// spec: S-0513 claim 11, S-0610 claims 9 and 10. Recovery before the
    /// next redraw must not resurrect a waiting or playing warning.
    #[test]
    fn one_tick_without_sensor_cancels_delayed_and_playing_warnings() {
        use glasnost_sim::anims::{Spawn, WarningMarker};
        let mut rules = testkit::combat_ruleset();
        rules
            .sim
            .buildings
            .get_mut("TOWER")
            .unwrap()
            .econ
            .psychic_detection_radius = Some(4);
        rules
            .registries
            .entry("animations".into())
            .or_default()
            .push("BURST".into());
        rules.sim.animations.insert(
            "BURST".into(),
            glasnost_rules::sim::AnimationType {
                frame_count: Some(8),
                ..Default::default()
            },
        );
        let mut w = testkit::game_with(&rules, 40, 3);
        w.game_speed = 3;
        let sensor = testkit::spawn(
            &mut w,
            SimKind::Building,
            "TOWER",
            0,
            testkit::mid(40, 1, 0),
            0,
        );
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        shroud::area_reveal(&mut w, HouseId(0), pos, 4);
        let mut players = BurstPlayers::new(&w, ViewMode::LocalPlayer(HouseId(0)));
        for lose_while_waiting in [true, false] {
            let id = glasnost_sim::anims::spawn(
                &mut w,
                "BURST",
                Some(pos),
                Spawn {
                    warning: Some(WarningMarker {
                        missile: ObjectId(9002),
                        house: Some(HouseId(1)),
                    }),
                    ..Default::default()
                },
            )
            .id
            .unwrap();
            w.effects = vec![Effect::Anim {
                name: "BURST".into(),
                pos,
                delay: Some(3),
                reverse: false,
                z_adjust: None,
                id: Some(id),
            }];
            players.tick(&w, None, &[]);
            assert_eq!(players.vfx.delayed.len(), 1);
            w.effects.clear();
            if !lose_while_waiting {
                for _ in 0..3 {
                    players.tick(&w, None, &[]);
                }
                players.check(&w, None, 1);
            }
            w.obj_mut(sensor).unwrap().econ.building.switched_off = true;
            players.tick(&w, None, &[]);
            w.obj_mut(sensor).unwrap().econ.building.switched_off = false;
            for _ in 0..2 {
                players.tick(&w, None, &[]);
            }
            players.check(&w, None, 0);
        }
    }

    fn add_burst_beam(vfx: &mut ModVfx, width: u8) {
        vfx.beams.push(crate::game::mod_vfx::BeamSpec {
            id: "beam".into(),
            duration_ms: 500,
            width,
            color: [255; 4],
            core_color: None,
            blend: BeamBlend::Additive,
            arc_segments: 1,
            arc_jitter: 0,
            fade: false,
            provider: ProviderId::Loose,
        });
    }

    /// spec: S-0313 claims 1–8, S-0101 F1, S-0409 claims 2 and 8.
    #[test]
    fn weapon_beam_tracks_the_shot_muzzle_and_rechecks_sight_on_tick_and_redraw() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let house = HouseId(0);
        let mode = ViewMode::WatchedHouse { house, fog: true };
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        let from = offset_pos(pos, Pos::new(256, 0, 0));
        let end = offset_pos(pos, Pos::new(3 * 256, 0, 0));
        let firer = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, pos.cell(), 0);
        let target = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, end.cell(), 0);
        shroud::area_reveal(&mut w, house, pos, 5);
        w.obj_mut(target).unwrap().econ.sight.sight = None;
        let full = watch_cells(&mut w, firer, &[pos, from, end]);
        let hidden = watch_cells(&mut w, firer, &[pos, end]);
        for id in [firer, target] {
            assert!(TickEffectIndex::live_body_authorized(
                &w,
                mode,
                Some(&hidden),
                id
            ));
        }
        assert!(!point_visible(&w, Some(house), Some(&hidden), from));

        let mut vfx = burst_vfx(&w);
        add_burst_beam(&mut vfx, 1);
        vfx.hooks[0].beams.push(BeamId(0));
        vfx.hooks[0].anchor = HookAnchor::Muzzle;
        vfx.hooks[0].particles = vec![ParticleId(1)];
        vfx.particles[1].size = 1;
        let vfx = Arc::new(vfx);
        let shot = [Effect::Shot {
            firer,
            weapon: 0,
            from,
            report: 0,
            gattling: false,
            target: Target::Object(target),
        }];
        let fire = |w: &World| {
            let mut player = ModVfxPlayer::new(Some(vfx.clone()), VfxQuality::Low, Some(w.rules()));
            player.take_effects(
                w,
                &shot,
                &TickEffectIndex::build(&shot),
                &[DeployAnimSource::Unrelated],
                50.0,
                mode,
                Some(&full),
            );
            player
        };
        let draw = |player: &mut ModVfxPlayer, w: &World, sight: &WatchSight| {
            let mut scene = Scene::default();
            player.draw_spots(w, &mut scene, mode, Some(sight), None);
            scene
                .spots
                .iter()
                .flat_map(|group| group.spots.iter())
                .map(|s| (s.x, s.y))
                .collect::<Vec<_>>()
        };
        let (x, y) = project_lifted(pos.x, pos.y, pos.z);
        for on_tick in [false, true] {
            let mut player = fire(&w);
            let pixels = draw(&mut player, &w, &full);
            assert_eq!(pixels.len(), 62); // 61 beam samples and one stationary burst
            assert_eq!(pixels[0], (x + 30, y + 15));
            assert_eq!(pixels[60], (x + 90, y + 45));
            assert_eq!(pixels[61], pixels[0]);
            if on_tick {
                player.take_effects(
                    &w,
                    &[],
                    &TickEffectIndex::build(&[]),
                    &[],
                    50.0,
                    mode,
                    Some(&hidden),
                );
            } else {
                assert!(draw(&mut player, &w, &hidden).is_empty());
            }
            assert!(player.beams.is_empty());
            assert!(draw(&mut player, &w, &full).is_empty());
        }

        let mut player = fire(&w);
        let step = Pos::new(0, 256, 0);
        let moved = offset_pos(pos, step);
        let muzzle = offset_pos(from, step);
        w.obj_mut(firer).unwrap().pos = moved;
        // The owned body is still authorized without sight of its reference
        // cell. The beam must query sight at the displaced muzzle instead.
        let sight = watch_cells(&mut w, firer, &[muzzle, from, end]);
        assert!(!point_visible(&w, Some(house), Some(&sight), moved));
        let pixels = draw(&mut player, &w, &sight);
        assert_eq!(pixels[0], (x, y + 30));
        assert_eq!(pixels.last(), Some(&(x + 30, y + 15)));
        w.obj_mut(firer).unwrap().combat.killed = true;
        assert_eq!(draw(&mut player, &w, &sight), [(x + 30, y + 15)]);
        assert!(player.beams.is_empty());
    }

    /// spec: S-0409 claims 2 and 8, S-0516 claim 28. An authorized host
    /// does not grant sight of a displaced anchor or another object's aim point.
    #[test]
    fn hidden_anchors_discard_attached_effects_and_beams_on_tick_or_budget_exhausted_redraw() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let house = HouseId(0);
        let mode = ViewMode::WatchedHouse { house, fog: true };
        let pos = Pos::centre(testkit::mid(40, 0, 0), 0);
        let end = offset_pos(pos, Pos::new(12 * 256, 0, 0));
        let displacement = Pos::new(0, 256, 0);
        let anchor = offset_pos(pos, displacement);
        let host = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, pos.cell(), 0);
        let target = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, anchor.cell(), 0);
        shroud::area_reveal(&mut w, house, pos, 4);
        shroud::area_reveal(&mut w, house, end, 2);
        w.obj_mut(target).unwrap().econ.sight.sight = None;
        let full = watch_cells(&mut w, host, &[pos, anchor, end]);
        let partial = watch_cells(&mut w, host, &[pos, end]);
        assert!(TickEffectIndex::live_body_authorized(
            &w,
            mode,
            Some(&partial),
            host
        ));
        assert!(!point_visible(&w, Some(house), Some(&partial), anchor));
        let mut vfx = burst_vfx(&w);
        add_burst_decal(&mut vfx);
        add_burst_beam(&mut vfx, 5);
        let vfx = Arc::new(vfx);
        for on_tick in [false, true] {
            let mut player = ModVfxPlayer::new(Some(vfx.clone()), VfxQuality::Low, Some(w.rules()));
            player.spawn_decal(DecalId(0), DecalAnchor::Attached { host, displacement });
            player.spawn_decal(DecalId(0), DecalAnchor::ObjectTarget { target });
            let mut left = 2;
            for pid in [ParticleId(0), ParticleId(1)] {
                player.spawn_particles_from_spec(
                    pid,
                    pos,
                    ParticleProvenance::Attached { host, displacement },
                    &mut left,
                );
            }
            // The first beam exhausts Low's spot cap before the second is considered.
            player.spawn_beam(
                BeamId(0),
                EffectEndpoint::Fixed(pos),
                EffectEndpoint::Fixed(end),
            );
            player.spawn_beam(
                BeamId(0),
                EffectEndpoint::Muzzle {
                    firer: host,
                    displacement: Pos::default(),
                },
                EffectEndpoint::LiveObject { id: target },
            );
            let mut scene = Scene::default();
            let draw = |player: &mut ModVfxPlayer, scene: &mut Scene, sight: &WatchSight, draws| {
                scene.spots.clear();
                scene.items.clear();
                let mut budget = SpriteDrawBudget::for_quality(VfxQuality::Low, 1);
                budget.remaining_draws = draws;
                let (items, _, _) = player.collect_visible_decals(
                    &w,
                    scene,
                    mode,
                    Some(sight),
                    None,
                    &mut budget,
                    |_, _| Shade::new(0, 1, 1000),
                );
                player.draw_textured_particles(&w, scene, mode, Some(sight), None, budget);
                player.draw_spots(&w, scene, mode, Some(sight), None);
                assert_eq!(
                    scene.spots[0].spots.len(),
                    VfxTierCaps::of(VfxQuality::Low).spots_acc
                );
                (items.len(), scene.items.len())
            };
            assert_eq!(draw(&mut player, &mut scene, &full, 24), (2, 1));
            assert_eq!(player.beams.len(), 2);
            if on_tick {
                player.take_effects(
                    &w,
                    &[],
                    &TickEffectIndex::build(&[]),
                    &[],
                    50.0,
                    mode,
                    Some(&partial),
                );
            } else {
                assert_eq!(draw(&mut player, &mut scene, &partial, 0), (0, 0));
            }
            assert!(player.decals.is_empty());
            assert!(player.particles.is_empty());
            assert_eq!(player.beams.len(), 1);
            assert_eq!(draw(&mut player, &mut scene, &full, 24), (0, 0));
        }
    }

    /// spec: S-0516 claims 28, 29 and 37, S-0110 claim 8.
    #[test]
    fn lingering_target_bursts_recheck_body_reference_and_particle_sight() {
        use glasnost_sim::cloak::disguise::{Disguise, DisguiseAs};
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let house = HouseId(0);
        let mode = ViewMode::LocalPlayer(house);
        let c = testkit::mid(40, 0, 0);
        let from = Pos::centre(c, 0);
        let firer = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, c, 0);
        let victim = testkit::spawn(
            &mut w,
            SimKind::Vehicle,
            "CART",
            1,
            testkit::mid(40, 2, 0),
            0,
        );
        shroud::area_reveal(&mut w, house, from, 5);
        let vfx = burst_vfx(&w);
        let mut player = ModVfxPlayer::new(Some(Arc::new(vfx)), VfxQuality::High, Some(w.rules()));
        let shot = |target| Effect::Shot {
            firer,
            weapon: 0,
            from,
            report: 0,
            gattling: false,
            target,
        };
        let dead = ObjectId(999);
        let attached = Effect::ShotAnim {
            name: "BURST".into(),
            pos: w.obj(victim).unwrap().pos,
            delay: None,
            attached: Some((victim, Pos::default())),
            z_adjust: None,
            id: None,
        };
        let effects = [
            attached,
            shot(Target::Object(victim)),
            shot(Target::Cell(c)),
            shot(Target::Object(dead)),
            Effect::Killed {
                id: dead,
                pos: from,
                live_kind: Some(SimKind::Vehicle),
                type_index: Some(0),
                hidden_from: Vec::new(),
            },
        ];
        player.take_effects(
            &w,
            &effects,
            &TickEffectIndex::build(&effects),
            &[DeployAnimSource::Unrelated; 5],
            50.0,
            mode,
            None,
        );
        assert_eq!(player.delayed.len(), 1);
        player.take_effects(&w, &[], &TickEffectIndex::build(&[]), &[], 50.0, mode, None);
        assert!(player.delayed.is_empty());
        let mut scene = Scene::default();
        let mut check = |player: &mut ModVfxPlayer, w: &World, count: usize| {
            scene.items.clear();
            scene.spots.clear();
            player.draw_textured_particles(
                w,
                &mut scene,
                mode,
                None,
                None,
                SpriteDrawBudget::for_quality(VfxQuality::High, 1),
            );
            player.draw_spots(w, &mut scene, mode, None, None);
            assert_eq!(scene.items.len(), count);
            assert_eq!(scene.spots[0].spots.len(), 4 * count);
        };
        check(&mut player, &w, 4);
        w.obj_mut(victim).unwrap().cloak.disguise = Some(Disguise {
            what: Some(DisguiseAs::Vehicle(0)),
            house: Some(house),
            since: 0,
        });
        check(&mut player, &w, 2);
        w.obj_mut(victim).unwrap().cloak.disguise = None;
        w.obj_mut(victim).unwrap().cloak.state = CloakState::Cloaked;
        check(&mut player, &w, 2);
        let target = w.obj_mut(victim).unwrap();
        target.cloak.state = CloakState::Uncloaked;
        target.owner = Some(house);
        target.pos = Pos::centre(testkit::mid(40, 16, 0), 0);
        assert!(TickEffectIndex::live_body_authorized(
            &w, mode, None, victim
        ));
        assert!(!point_visible(
            &w,
            Some(house),
            None,
            w.reference_point(victim)
        ));
        check(&mut player, &w, 2);
        w.obj_mut(victim).unwrap().pos = from;
        check(&mut player, &w, 2);
        // Only a new event may restore the discarded target and host bursts.
        let fresh = &effects[..2];
        player.take_effects(
            &w,
            fresh,
            &TickEffectIndex::build(fresh),
            &[],
            50.0,
            mode,
            None,
        );
        player.take_effects(&w, &[], &TickEffectIndex::build(&[]), &[], 50.0, mode, None);
        check(&mut player, &w, 4);
        for p in player.particles.iter_mut().filter(|p| {
            matches!(
                p.provenance,
                ParticleProvenance::Attached { .. }
                    | ParticleProvenance::Target(EffectEndpoint::LiveObject { .. })
            )
        }) {
            p.x = Pos::centre(testkit::mid(40, 16, 0), 0).x as f32;
        }
        check(&mut player, &w, 2);
    }

    #[test]
    fn f06_persistent_target_decal_survives_lethal_shot_and_blocks_denied_kill() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let h0 = HouseId(0);
        let c0 = testkit::mid(40, 0, 0);
        let c1 = testkit::mid(40, 2, 0);
        let firer = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, c0, 0);
        let victim = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 1, c1, 0);
        shroud::area_reveal(&mut w, h0, Pos::centre(c0, 0), 8);
        let from_pos = w.obj(firer).unwrap().pos;
        let victim_pos = w.obj(victim).unwrap().pos;
        let wpn_name = w.rules().combat.weapons[0].name.to_ascii_uppercase();

        let img = Arc::new(RgbaImage::from_pixel(4, 4, Rgba([255, 100, 50, 255])));
        let sheet = VfxSpriteSheet {
            file: "crater.png".into(),
            image: img,
            sheet_id: 0,
            columns: 1,
            rows: 1,
            scale: 1,
            physical_size: (4, 4),
            logical_size: (4, 4),
            offset: [0, 0],
        };
        let mod_vfx = Arc::new({
            let mut v = ModVfx::default();
            v.decals.push(DecalSpec {
                id: "crater".into(),
                sheet,
                frame_select: DecalFrameSelect::Random,
                fps: 10.0,
                end_mode: DecalEndMode::Hold,
                lifetime_ms: 0, // persistent!
                fade_ms: 0,
                blend: BlendMode::Alpha,
                provider: ProviderId::Package(0),
            });
            v.hooks.push(CompiledHook {
                on: HookEvent::Weapon,
                target: Some(wpn_name.clone()),
                particles: Vec::new(),
                beams: Vec::new(),
                decals: vec![DecalId(0)],
                anchor: HookAnchor::Target,
                apply_status: None,
                health_below_pct: 50,
                delay_ms: 0,
                provider: ProviderId::Package(0),
            });
            v.hook_index.insert((HookEvent::Weapon, Some(wpn_name)), 0);
            v
        });

        let mut player =
            ModVfxPlayer::new(Some(mod_vfx.clone()), VfxQuality::High, Some(w.rules()));
        let mode = ViewMode::LocalPlayer(h0);

        // A pre-existing live attachment must convert before pruning,
        // alongside the new decal produced by the lethal shot itself.
        player.spawn_decal(DecalId(0), DecalAnchor::ObjectTarget { target: victim });
        // Lethal shot + authorized kill in the same tick!
        damage::apply(
            &mut w,
            victim,
            damage::Hit {
                amount: 100_000,
                warhead: None,
                distance: 0,
                attacker: Some(firer),
                house: Some(h0),
                ignore_defences: true,
                no_escape: true,
            },
        );
        w.effects.push(Effect::Shot {
            firer,
            weapon: 0,
            from: from_pos,
            report: 0,
            gattling: false,
            target: Target::Object(victim),
        });
        let effects = std::mem::take(&mut w.effects);
        let kills = TickEffectIndex::build(&effects);
        let deploy = vec![DeployAnimSource::Unrelated; effects.len()];
        player.take_effects(&w, &effects, &kills, &deploy, 50.0, mode, None);
        assert_eq!(player.decals.len(), 2);

        assert!(
            player
                .decals
                .iter()
                .all(|d| matches!(d.anchor, DecalAnchor::Ground { .. }))
        );

        // Empty next tick: the victim is gone and the batch has no kill.
        let empty_kills = TickEffectIndex::build(&[]);
        player.take_effects(&w, &[], &empty_kills, &[], 50.0, mode, None);
        assert_eq!(player.decals.len(), 2);

        let mut scene = Scene::default();
        let mut budget = SpriteDrawBudget::for_quality(VfxQuality::High, 1);
        let (items, _, _) =
            player.collect_visible_decals(&w, &mut scene, mode, None, None, &mut budget, |_, _| {
                Shade::new(0, 1, 1000)
            });
        assert_eq!(
            items.len(),
            2,
            "both persistent target decals must draw after lethal shot"
        );

        // Under fog hiding the impact point, decal is hidden.
        let fog = WatchSight::new(&w, h0, true);
        let mut budget2 = SpriteDrawBudget::for_quality(VfxQuality::High, 1);
        let (items_fog, _, _) = player.collect_visible_decals(
            &w,
            &mut scene,
            ViewMode::WatchedHouse {
                house: h0,
                fog: true,
            },
            Some(&fog),
            None,
            &mut budget2,
            |_, _| Shade::new(0, 1, 1000),
        );
        assert!(items_fog.is_empty());
        assert!(player.decals.is_empty());

        // Denied kill MUST NEVER create a retained anchor!
        let mut denied_player = ModVfxPlayer::new(Some(mod_vfx), VfxQuality::High, Some(w.rules()));
        let denied_effects = vec![
            Effect::Killed {
                id: ObjectId(777),
                pos: victim_pos,
                live_kind: Some(SimKind::Vehicle),
                type_index: Some(0),
                hidden_from: vec![h0],
            },
            Effect::Shot {
                firer,
                weapon: 0,
                from: from_pos,
                report: 0,
                gattling: false,
                target: Target::Object(ObjectId(777)),
            },
        ];
        let denied_kills = TickEffectIndex::build(&denied_effects);
        let deploy2 = vec![DeployAnimSource::Unrelated; denied_effects.len()];
        denied_player.take_effects(
            &w,
            &denied_effects,
            &denied_kills,
            &deploy2,
            50.0,
            mode,
            None,
        );
        assert!(
            denied_player.decals.is_empty(),
            "denied kill must never create a retained decal anchor"
        );
    }
}
