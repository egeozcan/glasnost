//! Pillar 1 runtime & shared visibility / deploy attribution helpers.
//!
//! Strictly presentation-only: never mutates simulation state, `World::rng`,
//! layout hashes, or multiplayer content hashes.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};

use glasnost_convert::Import;
use glasnost_convert::kinds::Kind;
use glasnost_map::CellXY;
use glasnost_render::voxel;
use glasnost_sim::anims::{Role, WarningMarker};
use glasnost_sim::cloak::view;
use glasnost_sim::combat::effects::{DiscEvent, Effect};
use glasnost_sim::econ::inplace::Form;
use glasnost_sim::econ::shroud;
use glasnost_sim::mutation::MakerEvent;
use glasnost_sim::rules::{AnimRules, Kind as SimKind, SimRules};
use glasnost_sim::world::{HouseId, Object, ObjectId, Pos, World};

use super::build::{building_orientation, find_type, model_heading};
use super::live::{MobileArtSettings, attitude, import_kind, mobile_angles, name_bytes, type_name};
use super::watch::Sight as WatchSight;
use super::{FastHashMap, FastHashSet};
use crate::art::{AnimState, ClipBinding, Model, ResolvedClip};

/// Maximum queued/active death ghosts per match (bounded oldest-evict).
pub(crate) const MAX_DEATH_GHOSTS: usize = 64;
/// Maximum wall-clock lifetime of any one-shot animation in milliseconds (10 s).
pub(crate) const MAX_ONESHOT_WALL_MS: f32 = 10_000.0;

/// Explicit 3-way viewpoint policy shared across `VehicleEffects`,
/// `ModVfxPlayer`, and `ModelAnimState` (Section 0.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewMode {
    LocalPlayer(HouseId),
    WatchedHouse { house: HouseId, fog: bool },
    Overview,
}

impl ViewMode {
    /// Whether this view mode restricts visibility relative to full overview.
    #[inline]
    pub(crate) fn is_restricted(self) -> bool {
        !matches!(self, Self::Overview)
    }

    /// The viewing house, if any (`None` in `Overview`).
    #[inline]
    pub(crate) fn house(self) -> Option<HouseId> {
        match self {
            Self::LocalPlayer(h) | Self::WatchedHouse { house: h, .. } => Some(h),
            Self::Overview => None,
        }
    }
}

/// Component-wise saturating position offset (Section 0.4, zero edits to `sim::Pos`).
#[inline]
pub(crate) fn offset_pos(base: Pos, displacement: Pos) -> Pos {
    Pos::new(
        base.x.saturating_add(displacement.x),
        base.y.saturating_add(displacement.y),
        base.z.saturating_add(displacement.z),
    )
}

/// World-point visibility predicate matching `vehicle_effects.rs:96` and Section 0.4.
#[inline]
pub(crate) fn point_visible(
    w: &World,
    viewer: Option<HouseId>,
    sight: Option<&WatchSight>,
    pos: Pos,
) -> bool {
    viewer.is_none_or(|h| shroud::explored(w, h, pos.cell()) && !shroud::point_shrouded(w, h, pos))
        && sight.is_none_or(|s| s.active_cell(w, pos.cell()))
}

fn any_cell_explored(w: &World, house: HouseId, o: &Object) -> bool {
    let c = o.pos.cell();
    if shroud::explored(w, house, c) {
        return true;
    }
    if o.kind != SimKind::Building {
        return false;
    }
    let Some(b) = w.rules().buildings.get(o.type_index as usize) else {
        return false;
    };
    let (width, height) = b.foundation;
    let refinery = b.raw.foundation_refinery.unwrap_or(false);
    (0..height).any(|dy| {
        (0..width).any(|dx| {
            (dx, dy) != (0, 0)
                && !(refinery && (dx, dy) == (2, 1))
                && shroud::explored(w, house, CellXY::new(c.x + dx, c.y + dy))
        })
    })
}

/// Positive real-type & object authorization predicate (Section 0.4, L01).
///
/// Must pass BEFORE any custom model lookup/dispatch, custom shadow or pinned
/// `1×` rest fallback, custom deploy ownership/suppression, custom animated pose
/// admission/history tracking, or custom status styling.
pub(crate) fn real_type_authorized(
    w: &World,
    view_mode: ViewMode,
    watch_sight: Option<&WatchSight>,
    o: &Object,
) -> bool {
    match view_mode {
        ViewMode::Overview => o.on_map,
        ViewMode::WatchedHouse { .. } => watch_sight.is_some_and(|s| s.body(w, o)),
        ViewMode::LocalPlayer(h) => {
            if !o.on_map {
                return false;
            }
            let own_or_allied = o.owner.is_some_and(|oh| {
                oh == h
                    || w.houses
                        .get(usize::from(h.0))
                        .is_some_and(|hh| hh.allied_with(oh))
            });
            let known = own_or_allied
                || (any_cell_explored(w, h, o)
                    && !glasnost_sim::cloak::hidden_from(w, o.id, Some(h)));
            known
                && view::look(w, o.id, Some(h)) != view::Look::Hidden
                && (o.owner == Some(h) || view::shown_disguise(w, o.id, Some(h)).is_none())
        }
    }
}

/// Draw, clock and snapshot identity for an already authorized object.
/// spec: S-0517 claim 12 (the alternate changes appearance only). A stock
/// alternate cannot displace an explicit held deploy pose on the base model.
pub(super) fn authorized_art_index(
    w: &World,
    o: &Object,
    types: &FastHashMap<(SimKind, u32), Option<usize>>,
    models: &BTreeMap<(Kind, usize), Model>,
) -> Option<usize> {
    let lookup = |ty| types.get(&(o.kind, ty)).copied().flatten();
    let base = lookup(o.type_index);
    if o.kind != SimKind::Vehicle || o.econ.deploy.form != Form::Deployed {
        return base;
    }
    let Some(alt) = glasnost_sim::econ::inplace::deployed_image(w, o.id) else {
        return base;
    };
    let alternate = lookup(alt);
    if alternate.is_some_and(|idx| models.contains_key(&(Kind::Vehicles, idx))) {
        return alternate;
    }
    if base
        .and_then(|idx| models.get(&(Kind::Vehicles, idx)))
        .is_some_and(|model| model.animations.deploy.is_some())
    {
        return base;
    }
    alternate
}

/// Shared nuclear/psychic warning-marker authorization predicate (Section 0.4).
///
/// `Overview` always returns `false`; `LocalPlayer`/`WatchedHouse` requires a
/// non-allied enemy strike covered by an operating psychic sensor of the viewing house.
pub(crate) fn warning_marker_authorized(
    w: &World,
    view_mode: ViewMode,
    warning: WarningMarker,
    at: Pos,
    sensors: &mut Option<Vec<ObjectId>>,
) -> bool {
    let v = match view_mode {
        ViewMode::LocalPlayer(h) | ViewMode::WatchedHouse { house: h, .. } => h,
        ViewMode::Overview => return false,
    };
    if warning.house == Some(v) || w.allied(Some(v), warning.house) {
        return false;
    }
    let list = sensors.get_or_insert_with(|| glasnost_sim::psychic::sensors(w, v));
    list.iter()
        .any(|&b| glasnost_sim::psychic::within_reach(w, b, at))
}

/// First live kill record indexed from a tick's `World::effects` batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedKill {
    pub id: ObjectId,
    pub pos: Pos,
    pub kind: SimKind,
    pub type_index: u32,
    pub hidden_from: Vec<HouseId>,
}

/// Whole-batch index over `World::effects` constructed once per tick before
/// consuming effects across `VehicleEffects`, `ModVfxPlayer`, and `ModelAnimState`.
#[derive(Clone, Debug, Default)]
pub(crate) struct TickEffectIndex {
    pub first_live_kills: FastHashMap<ObjectId, IndexedKill>,
}

impl TickEffectIndex {
    /// Scan `effects` once, recording ONLY the first `Effect::Killed` per
    /// `ObjectId` where `live_kind.is_some()` and `type_index.is_some()`.
    pub(crate) fn build(effects: &[Effect]) -> Self {
        let mut first_live_kills = FastHashMap::default();
        for e in effects {
            if let Effect::Killed {
                id,
                pos,
                live_kind: Some(kind),
                type_index: Some(type_index),
                hidden_from,
            } = e
            {
                first_live_kills.entry(*id).or_insert_with(|| IndexedKill {
                    id: *id,
                    pos: *pos,
                    kind: *kind,
                    type_index: *type_index,
                    hidden_from: hidden_from.clone(),
                });
            }
        }
        Self { first_live_kills }
    }

    /// Returns the indexed first live kill for `id` iff authorized for `(viewer, sight)`.
    pub(crate) fn authorized_first_live_kill(
        &self,
        w: &World,
        id: ObjectId,
        viewer: Option<HouseId>,
        sight: Option<&WatchSight>,
    ) -> Option<&IndexedKill> {
        let kill = self.first_live_kills.get(&id)?;
        let allowed = viewer.is_none_or(|h| !kill.hidden_from.contains(&h))
            && point_visible(w, viewer, sight, kill.pos);
        allowed.then_some(kill)
    }

    /// Positive live-body authorization: object exists, `!o.combat.killed`, and
    /// passes `real_type_authorized`. Sinking/crashing wrecks NEVER qualify.
    pub(crate) fn live_body_authorized(
        w: &World,
        view_mode: ViewMode,
        sight: Option<&WatchSight>,
        id: ObjectId,
    ) -> bool {
        w.obj(id)
            .is_some_and(|o| !o.combat.killed && real_type_authorized(w, view_mode, sight, o))
    }
}

/// Unified wall-clock one-shot timer shared across `attack`, `PendingDeathGhost`,
/// and resolved `DeathGhost` (Section 1.3, J06).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OneShotClock {
    pub prev_wall_ms: f32,
    pub cur_wall_ms: f32,
    pub ticks_elapsed: u32,
}

impl OneShotClock {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            prev_wall_ms: 0.0,
            cur_wall_ms: 0.0,
            ticks_elapsed: 0,
        }
    }

    #[inline]
    pub(crate) fn advance(&mut self, dt_ms: f32) {
        self.prev_wall_ms = self.cur_wall_ms;
        self.cur_wall_ms += dt_ms;
        self.ticks_elapsed = self.ticks_elapsed.saturating_add(1);
    }

    /// Evaluates the quantized step `0..steps` or returns `None` once expired.
    /// Guarantees identical behavior across immediate and deferred resolution.
    pub(crate) fn sample_and_expire(&self, duration_ms: f32, speed: f32, steps: u8) -> Option<u8> {
        let steps = steps.max(1);
        if duration_ms <= 0.0 || speed <= 0.0 {
            return (self.ticks_elapsed == 0 && self.cur_wall_ms == 0.0).then_some(0);
        }
        let wall_life_ms = (duration_ms / speed).min(MAX_ONESHOT_WALL_MS);
        let max_step = steps - 1;
        if self.ticks_elapsed == 0 {
            return Some(0);
        }
        if self.cur_wall_ms < wall_life_ms {
            let u = ((self.cur_wall_ms * speed) / duration_ms).clamp(0.0, 1.0);
            let step = (u * f32::from(max_step))
                .round()
                .clamp(0.0, f32::from(max_step)) as u8;
            return Some(step);
        }
        let prev_showed_endpoint = self.prev_wall_ms >= wall_life_ms
            || (self.ticks_elapsed > 1 && {
                let prev_u = ((self.prev_wall_ms * speed) / duration_ms).clamp(0.0, 1.0);
                let prev_step = (prev_u * f32::from(max_step))
                    .round()
                    .clamp(0.0, f32::from(max_step)) as u8;
                prev_step >= max_step
            });
        if !prev_showed_endpoint {
            Some(max_step)
        } else {
            None
        }
    }
}

/// Reproduces `sim/econ/inplace.rs:128-146` `(stage_delay, end_field)` using
/// public `AnimRules` fields and `glasnost_sim::rules::anim_delay`.
pub(crate) fn deploy_stage_params(w: &World, a: &AnimRules) -> (i32, i32) {
    let q = &w.rules().quirks;
    let d = match a.rate {
        None => 1,
        Some(r) => glasnost_sim::rules::anim_delay(r, q.anim_fast_rate_freezes),
    };
    let e = match a.end {
        Some(end) if end != -1 => end,
        _ => a.frames.map_or(0, |n| if a.shadow { n / 2 } else { n }),
    };
    (d, e)
}

/// Exact stage-first deploy progress equation reproducing `inplace.rs:150-166`
/// with widened `u64`/`i64` presentation arithmetic (Section 1.4, J16, K10).
pub(crate) fn deploy_progress_step(
    w: &World,
    a: &AnimRules,
    since: i32,
    shown_tick: i32,
    is_undeploying: bool,
    speed: f32,
    steps: u8,
) -> u8 {
    let steps = steps.max(1);
    let max_step = steps - 1;
    let (d, end_field) = deploy_stage_params(w, a);
    let less = if is_undeploying { 2 } else { 1 };
    let stages = i64::from(end_field) - i64::from(less);
    // 1. Nonpositive stages FIRST (`stages <= 0`), BEFORE zero-delay stall quirk!
    let p: f32 = if stages <= 0 {
        1.0
    // 2. Positive stages with zero delay SECOND.
    } else if d == 0 {
        if w.rules().quirks.deploy_stall_zero_delay {
            0.0
        } else {
            1.0
        }
    // 3. Normal multi-tick THIRD with widened u64/i64 arithmetic.
    } else {
        let total_ticks: u64 = (stages as u64)
            .saturating_mul(d.max(0) as u64)
            .saturating_add(1);
        let elapsed: u64 = i64::from(shown_tick)
            .saturating_sub(i64::from(since))
            .max(0) as u64;
        ((elapsed as f64 * f64::from(speed)) / (total_ticks as f64)).clamp(0.0, 1.0) as f32
    };
    let u = if is_undeploying { 1.0 - p } else { p };
    (u * f32::from(max_step))
        .round()
        .clamp(0.0, f32::from(max_step)) as u8
}

/// Source-aware canonicalizer for simulation-spelled `Player::name` bytes
/// (which carry rules-format UTF-8 with `U+F780..=U+F7FF`, Q10).
pub(crate) fn sim_player_anim_bytes(raw: &[u8]) -> Cow<'_, [u8]> {
    match std::str::from_utf8(raw) {
        Ok(s) => Cow::Owned(name_bytes(s)),
        Err(_) => Cow::Borrowed(raw),
    }
}

/// Strict source-aware animation byte canonicalization (Q10): NEVER tests both
/// raw and UTF-8 bytes on the same player (preventing `[0x80]` vs `[0xEF, 0x9E, 0x80]` aliasing).
#[inline]
pub(crate) fn canonical_anim_bytes<'a>(raw: &'a [u8], is_sim_or_maker: bool) -> Cow<'a, [u8]> {
    if is_sim_or_maker {
        sim_player_anim_bytes(raw)
    } else {
        Cow::Borrowed(raw)
    }
}

/// Source-aware ASCII-case-insensitive animation byte equality (Q10).
#[inline]
pub(crate) fn anim_bytes_eq(raw: &[u8], is_sim_or_maker: bool, orig_anim_bytes: &[u8]) -> bool {
    canonical_anim_bytes(raw, is_sim_or_maker).eq_ignore_ascii_case(orig_anim_bytes)
}

/// Viewer-independent per-vehicle previous-tick state for creation-time deploy
/// correspondence & same-tick removal/retype attribution (O01, Q01).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PrevVehicleState {
    pub kind: SimKind,
    pub type_index: u32,
    pub form: Form,
    pub pos: Pos,
    pub on_map: bool,
}

/// Unique playback handle identifying an active `LiveAnim` across `Sim`, `Maker`, and `Serial`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PlaybackHandle {
    Sim(ObjectId),
    Maker(ObjectId),
    Serial(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DeployDir {
    Deploying,
    Undeploying,
}

impl DeployDir {
    pub(crate) fn of_form(form: Form) -> Option<(Self, i32)> {
        match form {
            Form::Deploying { since } => Some((Self::Deploying, since)),
            Form::Undeploying { since } => Some((Self::Undeploying, since)),
            Form::Mobile | Form::Deployed => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeployProvenance {
    /// Provably 1-to-1 matched at creation tick; ONLY variant allowed to suppress a `LiveAnim`.
    Linked(PlaybackHandle),
    /// Fresh transition with no unique creation-tick bind (or bound handle exited/switched).
    FreshUnmatched,
    /// Transition already in progress at `Live::resume` (no creation-tick provenance).
    Resumed,
}

/// Viewer-independent active deploy link retained across `ViewMode` switches (N02).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveDeployLink {
    pub dir: DeployDir,
    pub transition_tick: i32,
    pub orig_kind: SimKind,
    pub orig_type_index: u32,
    pub orig_anim_bytes: Vec<u8>,
    pub uses_maker_route: bool,
    pub expected_reverse: bool,
    pub provenance: DeployProvenance,
}

impl ActiveDeployLink {
    pub(super) fn new(
        w: &World,
        o: &Object,
        dir: DeployDir,
        transition_tick: i32,
        provenance: DeployProvenance,
    ) -> Option<Self> {
        let name = w
            .rules()
            .unit(o.kind, o.type_index)?
            .deploying_anim
            .as_deref()?;
        Some(Self {
            dir,
            transition_tick,
            orig_kind: o.kind,
            orig_type_index: o.type_index,
            orig_anim_bytes: name_bytes(name),
            uses_maker_route: uses_maker_route(w, name, dir),
            expected_reverse: expected_reverse(w.rules(), name, dir),
            provenance,
        })
    }

    pub(super) fn competition_key(&self) -> DeployKey {
        DeployKey::competition(
            self.orig_anim_bytes.to_ascii_uppercase(),
            self.uses_maker_route,
            self.expected_reverse,
        )
    }
}

// spec: S-0517 claims 4 and 6, S-0109 claim 8. Either request can reverse playback.
fn expected_reverse(rules: &SimRules, name: &str, dir: DeployDir) -> bool {
    dir == DeployDir::Undeploying || rules.animation(name).is_some_and(|a| a.reverse)
}

/// Viewer-independent classification of each `Effect::Anim` / forward `Effect::Maker` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeployAnimSource {
    Owned(ObjectId),
    Ambiguous,
    Unrelated,
}

/// Whether `anim_name` in direction `dir` routes through `glasnost_sim::mutation::start`
/// (`Effect::Maker { event: Made }`) rather than `Effect::Anim` (Section 0.4, P02).
pub(crate) fn uses_maker_route(w: &World, anim_name: &str, dir: DeployDir) -> bool {
    if dir != DeployDir::Deploying {
        return false;
    }
    let Some(idx) = w.rules().anim_index(anim_name.as_bytes()) else {
        return false;
    };
    let bouncing = w
        .rules()
        .animations
        .get(idx as usize)
        .is_some_and(|a| a.bouncing);
    !bouncing && glasnost_sim::mutation::makes_infantry(w, idx)
}

/// Captures viewer-independent `PrevVehicleState` snapshot for all vehicles in `w`.
pub(crate) fn snapshot_vehicle_states(w: &World) -> FastHashMap<ObjectId, PrevVehicleState> {
    let mut out = FastHashMap::default();
    for o in w.objects.non_terrain_values() {
        if o.kind == SimKind::Vehicle {
            out.insert(
                o.id,
                PrevVehicleState {
                    kind: o.kind,
                    type_index: o.type_index,
                    form: o.econ.deploy.form,
                    pos: o.pos,
                    on_map: o.on_map,
                },
            );
        }
    }
    out
}

/// Maximum plausible deploy travel speed in leptons/tick for draw-time spatial reach.
pub(crate) fn max_deploy_travel_speed(rules: &SimRules, o: &Object) -> i64 {
    let Some(u) = rules.unit(o.kind, o.type_index) else {
        return 0;
    };
    if u.locomotor == glasnost_sim::rules::Locomotor::None {
        return 0;
    }
    i64::from(u.speed.max(0))
}

#[derive(Hash, PartialEq, Eq)]
pub(super) struct DeployKey {
    anim_upper: Vec<u8>,
    maker_route: bool,
    reverse: bool,
}

impl DeployKey {
    /// Makers are a distinct forward creation route. Only ordinary players
    /// must match the effective direction at draw time.
    pub(super) fn competition(anim_upper: Vec<u8>, maker_route: bool, reverse: bool) -> Self {
        Self {
            anim_upper,
            maker_route,
            reverse: !maker_route && reverse,
        }
    }
}

#[derive(Default)]
struct DeployLevel {
    events: Vec<usize>,
    ambiguous_through: Option<i32>,
}

#[derive(Default)]
struct DeployGroup {
    columns: FastHashMap<(i32, i32), BTreeMap<i32, DeployLevel>>,
    transitions: usize,
}

/// A transition can emit anywhere between the surface and its hover height
/// at either endpoint (Section 1.4, N03, Q01). Count a shared XY only once.
fn deploy_spans(w: &World, pre: Pos, cur: Pos) -> impl Iterator<Item = (Pos, i32)> {
    let high = pre.z.max(cur.z);
    let low = pre.z.min(cur.z);
    std::iter::once(pre)
        .chain(((pre.x, pre.y) != (cur.x, cur.y)).then_some(cur))
        .map(move |p| (Pos::new(p.x, p.y, low.min(w.surface_at(p.x, p.y))), high))
}

impl DeployGroup {
    fn add_event(&mut self, pos: Pos, idx: usize) {
        self.columns
            .entry((pos.x, pos.y))
            .or_default()
            .entry(pos.z)
            .or_default()
            .events
            .push(idx);
    }

    // Mark an entire interval with one update. Even a crowd of vehicles
    // overlapping a stack of events never materializes a list of pairs.
    fn block(&mut self, low: Pos, high: i32) {
        if let Some(column) = self.columns.get_mut(&(low.x, low.y))
            && let Some((_, level)) = column.range_mut(low.z..=high).next()
        {
            level.ambiguous_through = level.ambiguous_through.max(Some(high));
        }
    }

    fn claim(
        &mut self,
        w: &World,
        id: ObjectId,
        pre: Pos,
        cur: Pos,
        sources: &mut [DeployAnimSource],
    ) {
        self.transitions += 1;
        // Two hits already disprove uniqueness. Height lookups are bounded
        // by the distinct i32 heights at this XY, independent of stack size.
        let pair = {
            let columns = &self.columns;
            let mut hits = deploy_spans(w, pre, cur).flat_map(|(low, high)| {
                columns
                    .get(&(low.x, low.y))
                    .into_iter()
                    .flat_map(move |column| column.range(low.z..=high))
                    .flat_map(|(_, level)| level.events.iter().copied())
            });
            (hits.next(), hits.next())
        };
        match pair {
            (Some(idx), None) => {
                sources[idx] = match sources[idx] {
                    DeployAnimSource::Unrelated => DeployAnimSource::Owned(id),
                    _ => DeployAnimSource::Ambiguous,
                };
            }
            (_, Some(_)) => {
                for (low, high) in deploy_spans(w, pre, cur) {
                    self.block(low, high);
                }
            }
            (None, None) => {}
        }
    }

    fn resolve(self, sources: &mut [DeployAnimSource]) {
        let mut paired = 0;
        for column in self.columns.values() {
            let mut blocked = None;
            for (&z, level) in column {
                blocked = blocked.max(level.ambiguous_through);
                for &idx in &level.events {
                    if blocked.is_some_and(|end| z <= end) {
                        sources[idx] = DeployAnimSource::Ambiguous;
                    } else if matches!(sources[idx], DeployAnimSource::Owned(_)) {
                        paired += 1;
                    }
                }
            }
        }
        // Only a transition still missing a unique pair can cast doubt on an
        // otherwise unrelated same-key event elsewhere in this tick.
        if paired < self.transitions {
            for level in self.columns.values().flat_map(|column| column.values()) {
                for &idx in &level.events {
                    if sources[idx] == DeployAnimSource::Unrelated {
                        sources[idx] = DeployAnimSource::Ambiguous;
                    }
                }
            }
        }
    }
}

/// Viewer-independent deploy-event attribution pass over `&w.effects` (Section 0.4,
/// N01, O01, P02, P07, Q01, R01, R05).
///
/// Runs BEFORE `VehicleEffects::tick`, `ModVfxPlayer::take_effects`, and `LiveAnim`
/// creation. Never consults `ViewMode`, `WatchSight`, or `assets.modern.models`.
pub(crate) fn attribute_deploy_events(
    w: &World,
    effects: &[Effect],
    kill_index: &TickEffectIndex,
    prev_vehicle_state: &FastHashMap<ObjectId, PrevVehicleState>,
) -> Vec<DeployAnimSource> {
    let mut sources = vec![DeployAnimSource::Unrelated; effects.len()];
    let rules = w.rules();

    // Precompute set of all vehicle deploying_anim byte names (ASCII uppercase).
    let deploy_anim_set: FastHashSet<Vec<u8>> = rules
        .vehicles
        .iter()
        .filter_map(|u| u.deploying_anim.as_deref())
        .map(|s| name_bytes(s).to_ascii_uppercase())
        .collect();
    if deploy_anim_set.is_empty() {
        return sources;
    }

    let type_reverse =
        |anim_name: &str| -> bool { rules.animation(anim_name).is_some_and(|a| a.reverse) };

    // Step 0: Exclude provably foreign simulation events BEFORE counting any matches (R01).
    let mut groups: FastHashMap<DeployKey, DeployGroup> = FastHashMap::default();
    for (idx, e) in effects.iter().enumerate() {
        match e {
            Effect::Anim {
                name,
                pos,
                reverse,
                id,
                ..
            } => {
                if let Some(anim_id) = id
                    && let Some(s) = w.anims.anims.get(anim_id)
                    && (s.warning.is_some() || s.owner.is_some() || s.role != Role::Ordinary)
                {
                    // Provably foreign (warning marker, attached, or non-ordinary role).
                    sources[idx] = DeployAnimSource::Unrelated;
                    continue;
                }
                let anim_upper = name_bytes(name).to_ascii_uppercase();
                if !deploy_anim_set.contains(&anim_upper) {
                    continue;
                }
                let eff_reverse = *reverse || type_reverse(name);
                groups
                    .entry(DeployKey {
                        anim_upper,
                        maker_route: false,
                        reverse: eff_reverse,
                    })
                    .or_default()
                    .add_event(*pos, idx);
            }
            Effect::Maker {
                id,
                name,
                pos,
                owner,
                event,
                ..
            } => {
                if !matches!(event, MakerEvent::Made) {
                    sources[idx] = DeployAnimSource::Unrelated;
                    continue;
                }
                if owner.is_some() {
                    sources[idx] = DeployAnimSource::Unrelated;
                    continue;
                }
                if let Some(m) = w.mutation.makers.get(id)
                    && (m.conversion || m.owner.is_some())
                {
                    sources[idx] = DeployAnimSource::Unrelated;
                    continue;
                }
                let anim_upper = name_bytes(name).to_ascii_uppercase();
                if !deploy_anim_set.contains(&anim_upper) {
                    continue;
                }
                // Forward-deploy maker route is always Deploying (`!reverse`).
                let eff_reverse = type_reverse(name);
                groups
                    .entry(DeployKey {
                        anim_upper,
                        maker_route: true,
                        reverse: eff_reverse,
                    })
                    .or_default()
                    .add_event(*pos, idx);
            }
            _ => {}
        }
    }
    if groups.is_empty() {
        return sources;
    }

    let transition_key = |name: &str, dir: DeployDir| DeployKey {
        anim_upper: name_bytes(name).to_ascii_uppercase(),
        maker_route: uses_maker_route(w, name, dir),
        reverse: expected_reverse(rules, name, dir),
    };

    // (a) Record positional claims by freshly transitioning vehicles.
    for o in w.objects.non_terrain_values() {
        if o.kind != SimKind::Vehicle || !o.on_map {
            continue;
        }
        let Some((dir, since)) = DeployDir::of_form(o.econ.deploy.form) else {
            continue;
        };
        let was_same_transition = prev_vehicle_state.get(&o.id).is_some_and(|prev| {
            prev.kind == o.kind
                && prev.type_index == o.type_index
                && DeployDir::of_form(prev.form) == Some((dir, since))
        });
        if was_same_transition {
            continue;
        }
        let Some(anim_name) = rules
            .unit(o.kind, o.type_index)
            .and_then(|u| u.deploying_anim.as_deref())
        else {
            continue;
        };
        let pre_pos = prev_vehicle_state.get(&o.id).map_or(o.pos, |p| p.pos);
        if let Some(group) = groups.get_mut(&transition_key(anim_name, dir)) {
            group.claim(w, o.id, pre_pos, o.pos, &mut sources);
        }
    }

    // (b) Block positional matches for disappeared / removed / retyped vehicles (O01, Q01).
    for (&vid, prev) in prev_vehicle_state {
        if !prev.on_map {
            continue;
        }
        let cur_obj = w.obj(vid);
        let vanished_or_retyped = match cur_obj {
            None => true,
            Some(cur) => !cur.on_map || (cur.kind, cur.type_index) != (prev.kind, prev.type_index),
        };
        if !vanished_or_retyped {
            continue;
        }
        let eligible_dir = match prev.form {
            Form::Mobile => Some(DeployDir::Deploying),
            Form::Deployed => Some(DeployDir::Undeploying),
            Form::Deploying { .. } | Form::Undeploying { .. } => None,
        };
        let Some(dir) = eligible_dir else {
            continue;
        };
        let Some(anim_name) = rules
            .unit(prev.kind, prev.type_index)
            .and_then(|u| u.deploying_anim.as_deref())
        else {
            continue;
        };
        let Some(group) = groups.get_mut(&transition_key(anim_name, dir)) else {
            continue;
        };
        let kill_pos = kill_index.first_live_kills.get(&vid).map(|k| k.pos);
        for pos in std::iter::once(prev.pos).chain(kill_pos) {
            let surface = w.surface_at(pos.x, pos.y);
            group.block(
                Pos::new(pos.x, pos.y, pos.z.min(surface)),
                pos.z.max(surface),
            );
        }
        if let Some(cur) = cur_obj {
            for (low, high) in deploy_spans(w, prev.pos, cur.pos) {
                group.block(low, high);
            }
        }
    }

    for group in groups.into_values() {
        group.resolve(&mut sources);
    }

    sources
}

/// Snapshot of an authorized object's last visible pose for death ghosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnitSnapshot {
    pub kind: SimKind,
    pub type_index: u32,
    pub art_idx: Option<usize>,
    pub facing: u16,
    pub turret: u16,
    pub elevation: u16,
    pub owner: Option<HouseId>,
}

impl UnitSnapshot {
    fn capture(
        w: &World,
        o: &Object,
        art_idx: Option<usize>,
        mobile_meta: &MobileArtSettings,
    ) -> Self {
        let (facing, turret, elevation) = if o.kind == SimKind::Building {
            building_orientation(o.turret.value(w.tick))
        } else {
            // Use the rendered type, including a deployed alternate. The view's
            // rocking and jumpjet tilts never change the flight heading class.
            let fire_angle = import_kind(o.kind)
                .zip(art_idx)
                .and_then(|key| mobile_meta.get(&key))
                .map_or(voxel::DEFAULT_FIRE_ANGLE, |&(angle, _)| angle);
            let (body, turret, elevation) = mobile_angles(w, o, fire_angle);
            (
                model_heading(attitude(w, o), body, turret),
                turret,
                elevation,
            )
        };
        Self {
            kind: o.kind,
            type_index: o.type_index,
            art_idx,
            facing,
            turret,
            elevation,
            owner: o.owner,
        }
    }
}

/// Unresolved death ghost frozen at kill time before `Live::redraw` resolves art.
#[derive(Clone, Debug)]
pub(crate) struct PendingDeathGhost {
    pub kill: IndexedKill,
    pub snapshot: UnitSnapshot,
    pub birth_tick: i32,
    pub clock: OneShotClock,
}

/// Resolved death ghost participating in the unified animated pose queue.
#[derive(Clone, Debug)]
pub(crate) struct DeathGhost {
    pub kill: IndexedKill,
    pub snapshot: UnitSnapshot,
    pub art_kind: Kind,
    pub art_idx: usize,
    pub binding: ClipBinding,
    pub clock: OneShotClock,
}

/// Animated pose directive carried on `Mobile` / `LiveBuilding` into `Builder::model_items`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnimPoseDraw {
    /// Sample resolved clip `clip_idx` at discrete `frame_step / steps` (duration stored as f32 bits).
    Clip {
        clip_idx: u8,
        frame_step: u8,
        steps: u8,
        duration_bits: u32,
    },
    /// Explicitly missing clip binding: draw pinned `1×` rest pose directly (never substituting `idle`).
    PinnedRest,
}

impl AnimPoseDraw {
    #[inline]
    pub(crate) fn from_clip(clip: ResolvedClip, frame_step: u8) -> Self {
        Self::Clip {
            clip_idx: clip.clip_idx,
            frame_step,
            steps: clip.steps,
            duration_bits: clip.duration_sec.to_bits(),
        }
    }

    #[inline]
    pub(crate) fn duration_sec(duration_bits: u32) -> f32 {
        f32::from_bits(duration_bits)
    }
}

/// Per-match presentation-only animation state machine for Pillar 1.
#[derive(Default)]
pub(crate) struct ModelAnimState {
    /// Per-object continuous clip time accumulator `(last_state, clip_time_ms)`.
    clip_times: FastHashMap<ObjectId, (AnimState, f32)>,
    /// Per-object active one-shot attack clocks.
    attack_clocks: FastHashMap<ObjectId, OneShotClock>,
    /// Cutoff tick set on `Live::resume` and `ViewMode` switches so `Overview`
    /// `last_fired == shown_tick` fallback cannot replay pre-switch shots (J13).
    pub(crate) attack_cutoff_tick: Option<i32>,
    /// Per-tick positive shot authorizations (populated from `Effect::Shot` & `Effect::Disc`).
    shot_authorized: FastHashSet<ObjectId>,
    /// Per-tick denied shots (NEVER fall back to `last_fired == shown_tick`, K01).
    shot_denied: FastHashSet<ObjectId>,
    /// Previous observable positions for movement detection (teleport-safe).
    prev_pos: FastHashMap<ObjectId, Pos>,
    /// Last tick on which each authorized unit had nonzero horizontal displacement.
    moved_tick: FastHashMap<ObjectId, i32>,
    /// Previous observable turret heading and last tick it changed.
    prev_turret: FastHashMap<ObjectId, (u16, i32)>,
    /// Last authorized visible snapshot per object (for death ghosts).
    last_seen: FastHashMap<ObjectId, UnitSnapshot>,
    /// Set of objects authorized on the previous tick (resets pose history on
    /// individual visibility or disguise-authorization change without `ViewMode` change).
    prev_authorized: FastHashSet<ObjectId>,
    /// Frozen pending death ghosts awaiting resolution at the start of `Live::redraw`.
    pending_ghosts: VecDeque<PendingDeathGhost>,
    /// Resolved active death ghosts.
    death_ghosts: VecDeque<DeathGhost>,
}

impl ModelAnimState {
    /// Clears all viewer-dependent animation state and sets `attack_cutoff_tick`.
    pub(crate) fn reset(&mut self, cutoff_tick: Option<i32>) {
        self.clip_times.clear();
        self.attack_clocks.clear();
        self.attack_cutoff_tick = cutoff_tick;
        self.shot_authorized.clear();
        self.shot_denied.clear();
        self.prev_pos.clear();
        self.moved_tick.clear();
        self.prev_turret.clear();
        self.last_seen.clear();
        self.prev_authorized.clear();
        self.pending_ghosts.clear();
        self.death_ghosts.clear();
    }

    /// Reseeds observable pose history from the canonical world after a
    /// `ViewMode` switch or `Live::resume`, setting `attack_cutoff_tick = Some(shown_tick)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reseed_from_world(
        &mut self,
        w: &World,
        view_mode: ViewMode,
        watch_sight: Option<&WatchSight>,
        types: &FastHashMap<(SimKind, u32), Option<usize>>,
        models: &BTreeMap<(Kind, usize), Model>,
        mobile_meta: &MobileArtSettings,
        shown_tick: i32,
    ) {
        self.reset(Some(shown_tick));
        for o in w.objects.non_terrain_values() {
            if !real_type_authorized(w, view_mode, watch_sight, o) {
                continue;
            }
            self.prev_authorized.insert(o.id);
            self.prev_pos.insert(o.id, o.pos);
            let t_ang = o.turret.value(if o.kind == SimKind::Building {
                w.tick
            } else {
                shown_tick
            });
            self.prev_turret
                .insert(o.id, (t_ang, shown_tick.saturating_sub(1)));
            let art_idx = authorized_art_index(w, o, types, models);
            self.last_seen
                .insert(o.id, UnitSnapshot::capture(w, o, art_idx, mobile_meta));
            // The reseed frame already shows step zero of any resolved idle
            // (or radar) binding. Its next uninterrupted tick may advance.
            if let Some(key) = import_kind(o.kind).zip(art_idx)
                && let Some(model) = models.get(&key)
                && let Some((state, ClipBinding::Resolved(_))) =
                    self.select_continuous_state(w, o, model, shown_tick)
            {
                self.clip_times.insert(o.id, (state, 0.0));
            }
        }
    }

    /// Captures per-tick shot authorizations/denials and freezes `PendingDeathGhost`s
    /// immediately from `effects` BEFORE `last_seen` is pruned for removed objects.
    pub(crate) fn capture_tick_events(
        &mut self,
        w: &World,
        effects: &[Effect],
        kill_index: &TickEffectIndex,
        view_mode: ViewMode,
        watch_sight: Option<&WatchSight>,
    ) {
        self.shot_authorized.clear();
        self.shot_denied.clear();
        let viewer = view_mode.house();

        for e in effects {
            match e {
                Effect::Shot { firer, from, .. } => {
                    if TickEffectIndex::live_body_authorized(w, view_mode, watch_sight, *firer)
                        && point_visible(w, viewer, watch_sight, *from)
                    {
                        self.shot_authorized.insert(*firer);
                    } else {
                        self.shot_denied.insert(*firer);
                    }
                }
                Effect::Disc {
                    firer,
                    event: DiscEvent::Shot,
                    pos,
                    ..
                } => {
                    if TickEffectIndex::live_body_authorized(w, view_mode, watch_sight, *firer)
                        && point_visible(w, viewer, watch_sight, *pos)
                    {
                        self.shot_authorized.insert(*firer);
                    } else {
                        self.shot_denied.insert(*firer);
                    }
                }
                _ => {}
            }
        }

        // Freeze PendingDeathGhost for every authorized non-hidden first live kill
        // (skipping objects staying on_map as sim sinking/crashing wrecks).
        let mut kill_ids: Vec<ObjectId> = kill_index.first_live_kills.keys().copied().collect();
        kill_ids.sort_unstable();
        for id in kill_ids {
            let Some(kill) = kill_index.authorized_first_live_kill(w, id, viewer, watch_sight)
            else {
                continue;
            };
            // Skip sinking/crashing wrecks that remain on_map.
            if w.obj(id).is_some_and(|o| o.on_map) {
                continue;
            }
            let snapshot = self
                .last_seen
                .get(&id)
                .copied()
                .filter(|s| s.kind == kill.kind && s.type_index == kill.type_index)
                .unwrap_or(UnitSnapshot {
                    kind: kill.kind,
                    type_index: kill.type_index,
                    art_idx: None,
                    facing: 0,
                    turret: 0,
                    elevation: voxel::ELEVATION_LEVEL,
                    owner: None, // Neutral fallback palette, NEVER HouseId(0)!
                });
            if self.pending_ghosts.len() >= MAX_DEATH_GHOSTS {
                self.pending_ghosts.pop_front();
            }
            self.pending_ghosts.push_back(PendingDeathGhost {
                kill: kill.clone(),
                snapshot,
                birth_tick: w.tick,
                clock: OneShotClock::new(),
            });
        }
    }

    fn clear_object_history(&mut self, id: ObjectId) {
        self.clip_times.remove(&id);
        self.attack_clocks.remove(&id);
        self.prev_pos.remove(&id);
        self.moved_tick.remove(&id);
        self.prev_turret.remove(&id);
        self.last_seen.remove(&id);
    }

    /// Advances all per-object clocks, attack clocks, movement/turret deltas,
    /// `last_seen`, and active/pending death ghosts ONCE per tick in `after_tick()`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn advance_tick(
        &mut self,
        w: &World,
        dt_ms: f32,
        shown_tick: i32,
        view_mode: ViewMode,
        watch_sight: Option<&WatchSight>,
        types: &FastHashMap<(SimKind, u32), Option<usize>>,
        models: &BTreeMap<(Kind, usize), Model>,
        mobile_meta: &MobileArtSettings,
    ) {
        // 1. Advance existing pending & resolved death ghosts (including deferred ticks).
        self.pending_ghosts.retain_mut(|pg| {
            if pg.birth_tick < w.tick {
                pg.clock.advance(dt_ms);
            }
            pg.clock.prev_wall_ms < MAX_ONESHOT_WALL_MS
        });
        self.death_ghosts.retain_mut(|g| {
            g.clock.advance(dt_ms);
            match g.binding {
                ClipBinding::Resolved(c) => g
                    .clock
                    .sample_and_expire(c.duration_ms, c.speed, c.steps)
                    .is_some(),
                ClipBinding::Missing => g.clock.sample_and_expire(0.0, 1.0, 1).is_some(),
            }
        });

        // 2. Advance existing attack clocks.
        for clock in self.attack_clocks.values_mut() {
            clock.advance(dt_ms);
        }

        // 3. Track current authorized objects and clear history on individual loss.
        let mut cur_authorized = FastHashSet::default();
        for o in w.objects.non_terrain_values() {
            if !real_type_authorized(w, view_mode, watch_sight, o) {
                continue;
            }
            cur_authorized.insert(o.id);
        }

        // Clear history for any previously authorized object that is no longer
        // authorized or has been removed from the world.
        let lost: Vec<ObjectId> = self
            .prev_authorized
            .iter()
            .copied()
            .filter(|id| !cur_authorized.contains(id))
            .collect();
        for id in lost {
            self.clear_object_history(id);
        }
        // Also immediately drop attack clocks for any object failing live_body_authorized
        // (e.g., killed wreck staying on_map or sight loss, K01).
        self.attack_clocks
            .retain(|&id, _| TickEffectIndex::live_body_authorized(w, view_mode, watch_sight, id));

        // 4. Update observable state, triggers, and continuous clip times for authorized objects.
        for o in w.objects.non_terrain_values() {
            if !cur_authorized.contains(&o.id) {
                continue;
            }
            let newly_authorized = !self.prev_authorized.contains(&o.id);

            // Movement tracking (reseed cleanly on newly authorized or teleport).
            let mut horizontal_disp_leptons = 0.0f32;
            if newly_authorized {
                self.prev_pos.insert(o.id, o.pos);
            } else if let Some(&prev) = self.prev_pos.get(&o.id) {
                let dx = i64::from(o.pos.x) - i64::from(prev.x);
                let dy = i64::from(o.pos.y) - i64::from(prev.y);
                let dist2 = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
                // Teleport jump (> 512 leptons in a single tick) resets without synthesizing move.
                if dist2 > 0 && dist2 <= 512 * 512 {
                    self.moved_tick.insert(o.id, shown_tick);
                    horizontal_disp_leptons = (dist2 as f64).sqrt() as f32;
                }
                self.prev_pos.insert(o.id, o.pos);
            } else {
                self.prev_pos.insert(o.id, o.pos);
            }

            // Turret rotation tracking (world.tick for buildings, shown_tick for mobiles).
            let cur_turret = o.turret.value(if o.kind == SimKind::Building {
                w.tick
            } else {
                shown_tick
            });
            if newly_authorized {
                self.prev_turret
                    .insert(o.id, (cur_turret, shown_tick.saturating_sub(1)));
            } else if let Some(&(prev_t, _)) = self.prev_turret.get(&o.id) {
                if cur_turret != prev_t {
                    self.prev_turret.insert(o.id, (cur_turret, shown_tick));
                }
            } else {
                self.prev_turret
                    .insert(o.id, (cur_turret, shown_tick.saturating_sub(1)));
            }

            let art_idx = authorized_art_index(w, o, types, models);
            if self
                .last_seen
                .get(&o.id)
                .is_some_and(|prev| prev.kind != o.kind || prev.art_idx != art_idx)
            {
                // Invalidate before processing this tick's shot: it may be the
                // first shot of the new form and must start on its own binding.
                self.clip_times.remove(&o.id);
                self.attack_clocks.remove(&o.id);
            }

            // Strict K01 attack start gate:
            let start_attack = if self.shot_authorized.contains(&o.id) {
                true
            } else if self.shot_denied.contains(&o.id) {
                false
            } else if view_mode.is_restricted() {
                // Restricted views suppress raw `o.last_fired == shown_tick` fallback!
                false
            } else {
                o.last_fired == shown_tick
                    && self
                        .attack_cutoff_tick
                        .is_none_or(|cutoff| shown_tick > cutoff)
            };
            if start_attack
                && TickEffectIndex::live_body_authorized(w, view_mode, watch_sight, o.id)
            {
                self.attack_clocks.insert(o.id, OneShotClock::new());
            }

            // Update `last_seen` snapshot for potential death ghosts.
            self.last_seen
                .insert(o.id, UnitSnapshot::capture(w, o, art_idx, mobile_meta));

            // Advance model-specific attack expiry & continuous clip_time accumulators.
            let Some(model) = import_kind(o.kind)
                .zip(art_idx)
                .and_then(|key| models.get(&key))
                .filter(|model| model.is_animated())
            else {
                self.clip_times.remove(&o.id);
                continue;
            };

            // Expire attack clock against this model's attack binding if expired.
            if let Some(clock) = self.attack_clocks.get(&o.id) {
                let alive = match model.animations.attack {
                    Some(ClipBinding::Resolved(c)) => clock
                        .sample_and_expire(c.duration_ms, c.speed, c.steps)
                        .is_some(),
                    Some(ClipBinding::Missing) => clock.sample_and_expire(0.0, 1.0, 1).is_some(),
                    None => false,
                };
                if !alive {
                    self.attack_clocks.remove(&o.id);
                }
            }

            // A missing binding ends the previous state. Only a clock
            // already active on the preceding tick accrues elapsed time.
            let Some((state, ClipBinding::Resolved(clip))) =
                self.select_continuous_state(w, o, model, shown_tick)
            else {
                self.clip_times.remove(&o.id);
                continue;
            };
            if let Some((active, elapsed)) = self.clip_times.get_mut(&o.id)
                && *active == state
            {
                let move_mult = if state == AnimState::Move && clip.scale_with_speed {
                    let speed_lpt = if horizontal_disp_leptons > 0.0 {
                        horizontal_disp_leptons
                    } else if o.kind == SimKind::Infantry {
                        glasnost_sim::walk::walking_speed(w, o.id).max(0) as f32
                    } else {
                        glasnost_sim::drive::speed_estimate(w, o.id).max(0) as f32
                    };
                    (speed_lpt / clip.reference_speed.max(0.1)).clamp(0.25, 4.0)
                } else {
                    1.0
                };
                *elapsed += dt_ms * clip.speed * move_mult;
            } else {
                self.clip_times.insert(o.id, (state, 0.0));
            }
        }

        self.prev_authorized = cur_authorized;
    }

    /// Resolves all `pending_ghosts` into `death_ghosts` AT THE START OF `Live::redraw`,
    /// BEFORE animated pose admission (Section 1.4, J06, K11).
    pub(crate) fn resolve_pending_ghosts(
        &mut self,
        rules: &SimRules,
        import: &Import,
        models: &BTreeMap<(Kind, usize), Model>,
    ) {
        while let Some(pg) = self.pending_ghosts.pop_front() {
            let Some(art_kind) = import_kind(pg.kill.kind) else {
                continue;
            };
            let art_idx = pg.snapshot.art_idx.or_else(|| {
                let name = type_name(rules, pg.kill.kind, pg.kill.type_index);
                find_type(import, art_kind, &name_bytes(&name))
            });
            let Some(art_idx) = art_idx else {
                continue;
            };
            let Some(model) = models.get(&(art_kind, art_idx)) else {
                continue;
            };
            let Some(binding) = model.animations.death else {
                // Omitted `death` binding -> spawn NO DeathGhost (never substitute `idle`).
                continue;
            };
            let unexpired = match binding {
                ClipBinding::Resolved(c) => pg
                    .clock
                    .sample_and_expire(c.duration_ms, c.speed, c.steps)
                    .is_some(),
                ClipBinding::Missing => pg.clock.sample_and_expire(0.0, 1.0, 1).is_some(),
            };
            if !unexpired {
                continue;
            }
            if self.death_ghosts.len() >= MAX_DEATH_GHOSTS {
                self.death_ghosts.pop_front();
            }
            self.death_ghosts.push_back(DeathGhost {
                kill: pg.kill,
                snapshot: pg.snapshot,
                art_kind,
                art_idx,
                binding,
                clock: pg.clock,
            });
        }
    }

    /// Read-only access to active resolved death ghosts.
    pub(crate) fn death_ghosts(&self) -> &VecDeque<DeathGhost> {
        &self.death_ghosts
    }

    /// Evaluates the current animation pose directive for a death ghost,
    /// returning `None` if expired.
    pub(crate) fn evaluate_ghost(ghost: &DeathGhost) -> Option<AnimPoseDraw> {
        match ghost.binding {
            ClipBinding::Resolved(clip) => {
                let step =
                    ghost
                        .clock
                        .sample_and_expire(clip.duration_ms, clip.speed, clip.steps)?;
                Some(AnimPoseDraw::from_clip(clip, step))
            }
            ClipBinding::Missing => {
                let _ = ghost.clock.sample_and_expire(0.0, 1.0, 1)?;
                Some(AnimPoseDraw::PinnedRest)
            }
        }
    }

    fn is_moving(&self, o: &Object, shown_tick: i32) -> bool {
        self.moved_tick.get(&o.id) == Some(&shown_tick)
    }

    fn is_turret_rotating(&self, o: &Object, shown_tick: i32) -> bool {
        self.prev_turret
            .get(&o.id)
            .is_some_and(|&(_, tick)| tick == shown_tick)
    }

    fn is_radar_spinning(&self, w: &World, o: &Object) -> bool {
        if o.kind == SimKind::Building {
            glasnost_sim::econ::power::in_operation(w, o.id)
        } else {
            !o.econ.building.unit_disabled && o.health > 0 && !o.combat.killed
        }
    }

    /// Selects the highest-priority continuous state (`move`, `turret_rotate`,
    /// `radar_spin`, `idle`) and its resolved/missing binding (with fallback to `idle`).
    fn select_continuous_state(
        &self,
        w: &World,
        o: &Object,
        model: &Model,
        shown_tick: i32,
    ) -> Option<(AnimState, ClipBinding)> {
        let try_state = |state: AnimState| -> Option<(AnimState, ClipBinding)> {
            match model.animations.get(state) {
                Some(b) => Some((state, b)),
                None => model.animations.idle.map(|b| (AnimState::Idle, b)),
            }
        };
        if self.is_moving(o, shown_tick) {
            return try_state(AnimState::Move);
        }
        if self.is_turret_rotating(o, shown_tick) {
            return try_state(AnimState::TurretRotate);
        }
        if self.is_radar_spinning(w, o) && model.animations.radar_spin.is_some() {
            return try_state(AnimState::RadarSpin);
        }
        model.animations.idle.map(|b| (AnimState::Idle, b))
    }

    /// Evaluates the active `AnimPoseDraw` for an authorized object `o` with
    /// custom model `model`, obeying exact Section 1.4 state precedence:
    /// (2) `deploy` active transition, (3) `attack`, (4) `deploy` held end-pose,
    /// (5) `move`, (6) `turret_rotate`, (7) `radar_spin`, (8) `idle`.
    /// Returns `None` if `model` has no applicable animation binding (static rest).
    pub(crate) fn evaluate_object(
        &self,
        w: &World,
        o: &Object,
        model: &Model,
        shown_tick: i32,
    ) -> Option<AnimPoseDraw> {
        if !model.is_animated() {
            return None;
        }
        // (2) Active deploy / undeploy transition.
        if let Some((dir, since)) = DeployDir::of_form(o.econ.deploy.form)
            && let Some(binding) = model.animations.deploy
        {
            return Some(match binding {
                ClipBinding::Resolved(clip) => {
                    let is_undeploying = dir == DeployDir::Undeploying;
                    let step = w
                        .rules()
                        .unit(o.kind, o.type_index)
                        .and_then(|u| u.deploying_anim.as_deref())
                        .and_then(|name| w.rules().animation(name))
                        .map_or_else(
                            || if is_undeploying { 0 } else { clip.steps - 1 },
                            |anim| {
                                deploy_progress_step(
                                    w,
                                    anim,
                                    since,
                                    shown_tick,
                                    is_undeploying,
                                    clip.speed,
                                    clip.steps,
                                )
                            },
                        );
                    AnimPoseDraw::from_clip(clip, step)
                }
                ClipBinding::Missing => AnimPoseDraw::PinnedRest,
            });
        }

        // (3) Attack one-shot.
        if let Some(clock) = self.attack_clocks.get(&o.id)
            && let Some(binding) = model.animations.attack
        {
            match binding {
                ClipBinding::Resolved(clip) => {
                    if let Some(step) =
                        clock.sample_and_expire(clip.duration_ms, clip.speed, clip.steps)
                    {
                        return Some(AnimPoseDraw::from_clip(clip, step));
                    }
                }
                ClipBinding::Missing => {
                    if clock.sample_and_expire(0.0, 1.0, 1).is_some() {
                        return Some(AnimPoseDraw::PinnedRest);
                    }
                }
            }
        }

        // (4) Deployed held end-pose (`Form::Deployed`).
        if o.econ.deploy.form == Form::Deployed
            && let Some(binding) = model.animations.deploy
        {
            return Some(match binding {
                ClipBinding::Resolved(clip) => {
                    AnimPoseDraw::from_clip(clip, clip.steps.saturating_sub(1))
                }
                ClipBinding::Missing => AnimPoseDraw::PinnedRest,
            });
        }

        // (5)-(8) Continuous states: move > turret_rotate > radar_spin > idle.
        let (state, binding) = self.select_continuous_state(w, o, model, shown_tick)?;
        match binding {
            ClipBinding::Missing => Some(AnimPoseDraw::PinnedRest),
            ClipBinding::Resolved(clip) => {
                let time_ms = self
                    .clip_times
                    .get(&o.id)
                    .filter(|&&(st, _)| st == state)
                    .map_or(0.0, |&(_, t)| t);
                let steps = clip.steps.max(1);
                let u = if clip.duration_ms <= 0.0 {
                    0.0
                } else {
                    time_ms / clip.duration_ms
                };
                let step = if clip.looping {
                    ((u.rem_euclid(1.0) * f32::from(steps)).floor() as u8).min(steps - 1)
                } else {
                    (u.clamp(0.0, 1.0) * f32::from(steps - 1))
                        .round()
                        .clamp(0.0, f32::from(steps - 1)) as u8
                };
                Some(AnimPoseDraw::from_clip(clip, step))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::cloak::disguise::{Disguise, DisguiseAs};
    use glasnost_sim::econ::shroud;
    use glasnost_sim::testkit;

    #[test]
    fn oneshot_clock_matches_exact_50ms_network_ticks_and_20s_cap() {
        // 1s 2x clip => wall_life_ms = 500ms, 12 steps:
        // 450ms -> 10, 500ms (prev 450) -> 11, 550ms (prev 500) -> None.
        let mut c = OneShotClock::new();
        assert_eq!(c.sample_and_expire(1000.0, 2.0, 12), Some(0));
        for _ in 0..9 {
            c.advance(50.0);
        }
        assert_eq!(c.cur_wall_ms, 450.0);
        assert_eq!(c.sample_and_expire(1000.0, 2.0, 12), Some(10));
        c.advance(50.0);
        assert_eq!(c.cur_wall_ms, 500.0);
        assert_eq!(c.sample_and_expire(1000.0, 2.0, 12), Some(11));
        c.advance(50.0);
        assert_eq!(c.cur_wall_ms, 550.0);
        assert_eq!(c.sample_and_expire(1000.0, 2.0, 12), None);

        // 20s 1x capped clip => wall_life_ms = 10_000ms, 12 steps:
        // 9_950ms -> round(0.4975 * 11) = 5, 10_000ms -> 11, 10_050ms -> None.
        let mut c20 = OneShotClock::new();
        for _ in 0..199 {
            c20.advance(50.0);
        }
        assert_eq!(c20.cur_wall_ms, 9950.0);
        assert_eq!(c20.sample_and_expire(20_000.0, 1.0, 12), Some(5));
        c20.advance(50.0);
        assert_eq!(c20.cur_wall_ms, 10_000.0);
        assert_eq!(c20.sample_and_expire(20_000.0, 1.0, 12), Some(11));
        c20.advance(50.0);
        assert_eq!(c20.cur_wall_ms, 10_050.0);
        assert_eq!(c20.sample_and_expire(20_000.0, 1.0, 12), None);

        // Constant 0-duration clip: tick 0 -> Some(0), tick 1 -> None.
        let mut c0 = OneShotClock::new();
        assert_eq!(c0.sample_and_expire(0.0, 1.0, 12), Some(0));
        c0.advance(50.0);
        assert_eq!(c0.sample_and_expire(0.0, 1.0, 12), None);
    }

    #[test]
    fn deploy_progress_stage_first_precedence_and_widened_arithmetic() {
        let mut rules = testkit::combat_ruleset();
        rules.globals.quirks.deploy_stall_zero_delay = true;
        let w = testkit::game_with(&rules, 24, 3);
        let mut a = AnimRules {
            // d = 0 (rate = 0 => anim_delay = 0) with deploy_stall_zero_delay = true:
            rate: Some(0),
            // end_field = 1, Deploying => stages = 0 <= 0 => completes in 1 tick (step = 11) BEFORE stall!
            end: Some(1),
            ..Default::default()
        };
        assert_eq!(deploy_progress_step(&w, &a, 10, 10, false, 1.0, 12), 11);
        // end_field = 2, Undeploying => stages = 0 <= 0 => completes in 1 tick (step = 0) BEFORE stall!
        a.end = Some(2);
        assert_eq!(deploy_progress_step(&w, &a, 10, 10, true, 1.0, 12), 0);
        // end_field = 3 => stages > 0 && d == 0 => stalls at starting endpoint!
        a.end = Some(3);
        assert_eq!(deploy_progress_step(&w, &a, 10, 50, false, 1.0, 12), 0);
        assert_eq!(deploy_progress_step(&w, &a, 10, 50, true, 1.0, 12), 11);

        // Widened arithmetic safety when stages * d overflows i32:
        a.rate = Some(1); // d = 900
        a.end = Some(i32::MAX / 2);
        let step = deploy_progress_step(&w, &a, 0, 100, false, 1.0, 12);
        assert_eq!(step, 0);
    }

    #[test]
    fn canonical_anim_bytes_distinguishes_raw_0x80_from_literal_ef_9e_80() {
        // Rules UTF-8 encoding of single raw byte 0x80 is U+F780 = [0xEF, 0x9E, 0x80].
        let utf8_u_f780 = "\u{F780}".as_bytes();
        assert_eq!(utf8_u_f780, &[0xEF, 0x9E, 0x80]);

        // For a simulation/maker player, [0xEF, 0x9E, 0x80] decodes to raw [0x80] ONLY.
        assert!(anim_bytes_eq(utf8_u_f780, true, &[0x80]));
        assert!(!anim_bytes_eq(utf8_u_f780, true, &[0xEF, 0x9E, 0x80]));

        // For a local serial player, raw bytes [0xEF, 0x9E, 0x80] stay [0xEF, 0x9E, 0x80] ONLY.
        assert!(anim_bytes_eq(utf8_u_f780, false, &[0xEF, 0x9E, 0x80]));
        assert!(!anim_bytes_eq(utf8_u_f780, false, &[0x80]));
    }

    /// spec: S-0517 claims 4 and 6. Only a unique creation-tick match
    /// releases the conservative fallback for the same route and direction.
    #[test]
    fn deploy_attribution_keeps_unresolved_competing_and_disappeared_matches_ambiguous() {
        use DeployAnimSource::{Ambiguous, Owned, Unrelated};
        let mut rules = testkit::combat_ruleset();
        rules.sim.vehicles.get_mut("CART").unwrap().deploying_anim = Some("DEPLOYX".into());
        let mut w = testkit::game_with(&rules, 24, 3);
        let a = testkit::spawn(
            &mut w,
            SimKind::Vehicle,
            "CART",
            1,
            testkit::mid(24, 0, 0),
            0,
        );
        let b = testkit::spawn(
            &mut w,
            SimKind::Vehicle,
            "CART",
            1,
            testkit::mid(24, 3, 0),
            0,
        );
        let p = w.obj(a).unwrap().pos;
        let q = w.obj(b).unwrap().pos;
        let far = Pos::centre(testkit::mid(24, -4, 0), 0);
        let prev = snapshot_vehicle_states(&w);
        let deploying = Form::Deploying { since: w.tick };
        w.obj_mut(a).unwrap().econ.deploy.form = deploying;
        let classify = |w: &World, points: &[Pos]| {
            let effects: Vec<_> = points
                .iter()
                .map(|&pos| Effect::Anim {
                    name: "deployx".into(),
                    pos,
                    delay: None,
                    reverse: false,
                    z_adjust: None,
                    id: None,
                })
                .collect();
            attribute_deploy_events(w, &effects, &TickEffectIndex::build(&effects), &prev)
        };
        assert_eq!(classify(&w, &[far]), [Ambiguous]);
        assert_eq!(classify(&w, &[far, p, p]), [Ambiguous; 3]);
        w.obj_mut(b).unwrap().econ.deploy.form = deploying;
        assert_eq!(classify(&w, &[far, p]), [Ambiguous, Owned(a)]);
        assert_eq!(classify(&w, &[far, p, q]), [Unrelated, Owned(a), Owned(b)]);

        // A hover span covers both endpoints. A second claim on p must
        // invalidate a's otherwise unique match, including when b vanishes.
        w.obj_mut(b).unwrap().pos = Pos::new(p.x, p.y, 20);
        let hover = Pos::new(p.x, p.y, 10);
        assert_eq!(classify(&w, &[far, hover]), [Ambiguous, Owned(b)]);
        assert_eq!(classify(&w, &[far, p]), [Ambiguous; 2]);
        assert_eq!(classify(&w, &[far, p, hover, q]), [Ambiguous; 4]);
        w.obj_mut(b).unwrap().on_map = false;
        assert_eq!(classify(&w, &[far, p, hover, q]), [Ambiguous; 4]);
        w.obj_mut(a).unwrap().econ.deploy.form = Form::Mobile;
        let above = Pos::new(p.x, p.y, 21);
        assert_eq!(
            classify(&w, &[above, p, hover, q, far]),
            [Unrelated, Ambiguous, Ambiguous, Ambiguous, Unrelated]
        );
        w.obj_mut(a).unwrap().econ.deploy.form = deploying;
        w.obj_mut(b).unwrap().pos = q;
        assert_eq!(classify(&w, &[far, p, q]), [Unrelated, Owned(a), Ambiguous]);
    }

    #[test]
    fn step0_excludes_foreign_warning_anim_before_counting_deploy_matches() {
        use glasnost_sim::anim_clock::{AnimQuirks, Playback, Player};
        use glasnost_sim::anims::{Anim, Role, WarningMarker};

        let mut rules = testkit::combat_ruleset();
        rules.sim.vehicles.get_mut("CART").unwrap().deploying_anim = Some("DEPLOYX".into());
        let mut w = testkit::game_with(&rules, 24, 3);
        let cell = testkit::mid(24, 0, 0);
        let v = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 0, cell, 0);
        let pos = w.obj(v).unwrap().pos;
        let prev = snapshot_vehicle_states(&w);

        // Transition v into Form::Deploying at pos.
        w.obj_mut(v).unwrap().econ.deploy.form = Form::Deploying { since: w.tick };

        // Insert a foreign warning-marker sim anim with the SAME name & pos!
        let warn_id = ObjectId(9001);
        let mut env = DummyEnv;
        let player = Player::new(
            b"DEPLOYX",
            Playback::missing(),
            w.tick,
            None,
            &mut env,
            &AnimQuirks::default(),
        );
        w.anims.anims.insert(
            warn_id,
            Anim {
                anim: None,
                player,
                pos: Some(pos),
                owner: None,
                acc: glasnost_num::F64::ZERO,
                role: Role::Ordinary,
                flight: None,
                looped: false,
                making: None,
                warning: Some(WarningMarker {
                    missile: ObjectId(9002),
                    house: Some(HouseId(1)),
                }),
            },
        );

        let effects = vec![
            Effect::Anim {
                name: "DEPLOYX".into(),
                pos,
                delay: None,
                reverse: false,
                z_adjust: None,
                id: Some(warn_id),
            },
            Effect::Anim {
                name: "DEPLOYX".into(),
                pos,
                delay: None,
                reverse: false,
                z_adjust: None,
                id: None,
            },
        ];
        let kills = TickEffectIndex::build(&effects);
        let sources = attribute_deploy_events(&w, &effects, &kills, &prev);
        assert_eq!(sources[0], DeployAnimSource::Unrelated);
        assert_eq!(sources[1], DeployAnimSource::Owned(v));
    }

    struct DummyEnv;
    impl glasnost_sim::anim_clock::Env for DummyEnv {
        fn follow_up(&mut self, _: &[u8]) -> glasnost_sim::anim_clock::Playback {
            glasnost_sim::anim_clock::Playback::missing()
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

    #[test]
    fn local_player_real_type_authorized_blocks_disguised_enemy_and_clears_history() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 24, 3);
        let h0 = HouseId(0);
        let c = testkit::mid(24, 0, 0);
        let enemy = testkit::spawn(&mut w, SimKind::Vehicle, "CART", 1, c, 0);
        shroud::area_reveal(&mut w, h0, Pos::centre(c, 0), 4);

        let mode = ViewMode::LocalPlayer(h0);
        assert!(real_type_authorized(&w, mode, None, w.obj(enemy).unwrap()));

        let mut anim = ModelAnimState::default();
        let meta = MobileArtSettings::default();
        let types = FastHashMap::default();
        let models = BTreeMap::new();
        anim.reseed_from_world(&w, mode, None, &types, &models, &meta, 0);
        anim.attack_clocks.insert(enemy, OneShotClock::new());
        assert!(anim.prev_pos.contains_key(&enemy));

        // Disguise the enemy without changing ViewMode -> authorization becomes false
        // and advance_tick immediately clears pose history & attack clock!
        w.obj_mut(enemy).unwrap().cloak.disguise = Some(Disguise {
            what: Some(DisguiseAs::Vehicle(0)),
            house: Some(h0),
            since: 0,
        });
        assert!(!real_type_authorized(&w, mode, None, w.obj(enemy).unwrap()));

        anim.advance_tick(&w, 50.0, 1, mode, None, &types, &models, &meta);
        assert!(!anim.prev_pos.contains_key(&enemy));
        assert!(!anim.attack_clocks.contains_key(&enemy));
    }
}

#[cfg(test)]
mod alternate_model_tests {
    use super::*;
    use glasnost_sim::testkit;

    fn animated(id: usize, speed: f32) -> Model {
        let mut model = Model::test_triangle(id);
        let clip = |clip_idx, looping| {
            ClipBinding::Resolved(ResolvedClip {
                clip_idx,
                duration_ms: 400.0,
                duration_sec: 0.4,
                steps: 8,
                speed,
                looping,
                reference_speed: 1.0,
                scale_with_speed: false,
            })
        };
        model.animations.idle = Some(clip(0, true));
        model.animations.attack = Some(clip(1, false));
        model
    }

    #[test]
    fn non_looping_move_restarts_after_absent_or_missing_idle() {
        for idle in [None, Some(ClipBinding::Missing)] {
            let mut w = testkit::game_with(&testkit::combat_ruleset(), 24, 3);
            let id = testkit::spawn(
                &mut w,
                SimKind::Vehicle,
                "CART",
                0,
                testkit::mid(24, 0, 0),
                0,
            );
            let types = FastHashMap::from_iter([(
                (SimKind::Vehicle, w.obj(id).unwrap().type_index),
                Some(0),
            )]);
            let mut model = animated(0, 1.0);
            model.animations.r#move = model.animations.attack.take();
            model.animations.idle = idle;
            let models = BTreeMap::from([((Kind::Vehicles, 0), model)]);
            let model = &models[&(Kind::Vehicles, 0)];
            let Some(ClipBinding::Resolved(clip)) = model.animations.r#move else {
                unreachable!()
            };
            let mut anim = ModelAnimState::default();
            let mode = ViewMode::Overview;
            let meta = MobileArtSettings::default();
            anim.reseed_from_world(&w, mode, None, &types, &models, &meta, 0);
            let mut tick = |moving| {
                w.tick += 1;
                if moving {
                    w.obj_mut(id).unwrap().pos.x += 8;
                }
                anim.advance_tick(&w, 100.0, w.tick, mode, None, &types, &models, &meta);
                anim.evaluate_object(&w, w.obj(id).unwrap(), model, w.tick)
            };
            for step in [0, 2, 4, 5, 7, 7, 7] {
                assert_eq!(tick(true), Some(AnimPoseDraw::from_clip(clip, step)));
            }
            assert_eq!(tick(false), idle.map(|_| AnimPoseDraw::PinnedRest));
            assert_eq!(tick(true), Some(AnimPoseDraw::from_clip(clip, 0)));
            assert_eq!(tick(true), Some(AnimPoseDraw::from_clip(clip, 2)));
        }
    }

    /// spec: S-0517 claim 12. The alternate has its own speed and attack expiry.
    #[test]
    fn deployed_alternate_rebinds_idle_attack_and_death_snapshot() {
        let mut rules = testkit::combat_ruleset();
        let cart = rules.sim.vehicles.get_mut("CART").unwrap();
        cart.unloading_class = Some("BUGGY".into());
        cart.is_simple_deployer = Some(true);
        for animated_base in [false, true] {
            let mut w = testkit::game_with(&rules, 24, 3);
            let id = testkit::spawn(
                &mut w,
                SimKind::Vehicle,
                "CART",
                0,
                testkit::mid(24, 0, 0),
                0,
            );
            let base = w.obj(id).unwrap().type_index;
            let alt = w.rules().index_of(SimKind::Vehicle, "BUGGY").unwrap();
            let types = FastHashMap::from_iter([
                ((SimKind::Vehicle, base), Some(0)),
                ((SimKind::Vehicle, alt), Some(1)),
            ]);
            let mut models = BTreeMap::from([((Kind::Vehicles, 1), animated(1, 2.0))]);
            if animated_base {
                models.insert((Kind::Vehicles, 0), animated(0, 1.0));
            }
            let mut anim = ModelAnimState::default();
            let meta = MobileArtSettings::default();
            let mode = ViewMode::Overview;
            anim.reseed_from_world(&w, mode, None, &types, &models, &meta, 0);
            let advance = |anim: &mut ModelAnimState, w: &mut World, shot: bool| {
                w.tick += 1;
                let effects: Vec<_> = shot
                    .then(|| Effect::Shot {
                        firer: id,
                        weapon: 0,
                        from: w.obj(id).unwrap().pos,
                        report: 0,
                        gattling: false,
                        target: glasnost_sim::world::Target::Cell(testkit::mid(24, 1, 0)),
                    })
                    .into_iter()
                    .collect();
                anim.capture_tick_events(
                    w,
                    &effects,
                    &TickEffectIndex::build(&effects),
                    mode,
                    None,
                );
                anim.advance_tick(w, 50.0, w.tick, mode, None, &types, &models, &meta);
                let idx = anim.last_seen[&id].art_idx.unwrap();
                let model = models.get(&(Kind::Vehicles, idx))?;
                let pose = anim.evaluate_object(w, w.obj(id).unwrap(), model, w.tick)?;
                match pose {
                    AnimPoseDraw::Clip {
                        clip_idx,
                        frame_step,
                        ..
                    } => Some((idx, clip_idx, frame_step)),
                    AnimPoseDraw::PinnedRest => None,
                }
            };
            let _ = advance(&mut anim, &mut w, true);
            w.obj_mut(id).unwrap().econ.deploy.form = Form::Deployed;
            for step in [0, 2, 4] {
                assert_eq!(advance(&mut anim, &mut w, false), Some((1, 0, step)));
            }
            assert_eq!(anim.last_seen[&id].type_index, base);
            assert_eq!(advance(&mut anim, &mut w, true), Some((1, 1, 0)));
            for step in [2, 4, 5, 7] {
                assert_eq!(advance(&mut anim, &mut w, false), Some((1, 1, step)));
            }
            assert_eq!(advance(&mut anim, &mut w, false), Some((1, 0, 0)));
            assert!(!anim.attack_clocks.contains_key(&id));
            let _ = advance(&mut anim, &mut w, true);
            w.obj_mut(id).unwrap().econ.deploy.form = Form::Mobile;
            for step in [0, 1] {
                assert_eq!(
                    advance(&mut anim, &mut w, false),
                    animated_base.then_some((0, 0, step))
                );
            }
            assert!(!anim.attack_clocks.contains_key(&id));
            w.obj_mut(id).unwrap().econ.deploy.form = Form::Deployed;
            anim.reseed_from_world(&w, mode, None, &types, &models, &meta, w.tick);
            assert_eq!(anim.last_seen[&id].art_idx, Some(1));
            let mut held = animated(0, 1.0);
            held.animations.deploy = held.animations.idle;
            let held_models = BTreeMap::from([((Kind::Vehicles, 0), held)]);
            let obj = w.obj(id).unwrap();
            assert_eq!(authorized_art_index(&w, obj, &types, &held_models), Some(0));
            assert!(matches!(
                anim.evaluate_object(&w, obj, &held_models[&(Kind::Vehicles, 0)], w.tick),
                Some(AnimPoseDraw::Clip { frame_step: 7, .. })
            ));
        }
    }
}
