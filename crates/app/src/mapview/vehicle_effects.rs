//! Optional, presentation-only mod art triggered by unit/building destruction
//! or named animations.

use std::collections::{BTreeMap, HashSet, VecDeque};

use glasnost_render::compose::{DepthTest, Paint};
use glasnost_render::scene::{Group, Item, Scene};
use glasnost_sim::combat::effects::Effect;
use glasnost_sim::mutation::MakerEvent;
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId, Pos, World};

use super::combat::flat;
use super::live::name_bytes;
use super::model_anim::{
    DeployAnimSource, TickEffectIndex, ViewMode, offset_pos, point_visible, real_type_authorized,
    sim_player_anim_bytes, warning_marker_authorized,
};
use super::watch::Sight;
use crate::art::{Frames, GpuDegradeTier, Sheet};
use crate::game::mod_package::ModEffects;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlayingEffect {
    sheet_idx: usize,
    pos: Pos,
    start_age: i64,
    attached: Option<(ObjectId, Pos)>,
    source_vehicle: Option<ObjectId>,
    sim_anim_id: Option<ObjectId>,
    maker_id: Option<ObjectId>,
    is_warning: bool,
}

impl PlayingEffect {
    fn is_bound(&self) -> bool {
        self.attached.is_some() || self.source_vehicle.is_some() || self.is_warning
    }
}

/// Optional mod effect sheets per match. Instances carry their own sheet index,
/// clock and world position, sharing scene images per `(sheet.id, cell)`.
pub(super) struct VehicleEffects {
    sheets: Vec<Sheet>,
    vehicle_destroyed: Option<usize>,
    destroyed_by_type: BTreeMap<String, usize>,
    /// Keyed by canonical uppercased `name_bytes` (Round 16 F07 / Q10) so both
    /// legacy `Effect::Anim`/`ShotAnim` and forward `Effect::Maker` lookups match
    /// consistently without UTF-8 vs raw-byte aliasing.
    anims: BTreeMap<Vec<u8>, usize>,
    frames: Frames,
    gpu_tier: GpuDegradeTier,
    network: bool,
    playing: VecDeque<PlayingEffect>,
    first_line: usize,
}

// design: mod art. Advance by the paced duration of each tick,
// never by redraw count, so pausing or moving the camera can't age a burst.
const FRAME_MS: i64 = 48;
/// Upper bound on concurrently playing mod VFX instances so busy battles stay bounded.
const MAX_PLAYING: usize = 512;

fn upper_bytes(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.make_ascii_uppercase();
    bytes
}

fn view_mode_from_legacy(viewer: Option<HouseId>, sight: Option<&Sight>) -> ViewMode {
    match (viewer, sight) {
        (Some(h), Some(s)) => ViewMode::WatchedHouse {
            house: h,
            fog: s.fog(),
        },
        (Some(h), None) => ViewMode::LocalPlayer(h),
        (None, _) => ViewMode::Overview,
    }
}

impl VehicleEffects {
    pub(super) fn new(mut sheet: Sheet, network: bool) -> Self {
        sheet.set_id(0);
        Self {
            sheets: vec![sheet],
            vehicle_destroyed: Some(0),
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::new(),
            frames: Default::default(),
            gpu_tier: GpuDegradeTier::Normal,
            network,
            playing: VecDeque::new(),
            first_line: 0,
        }
    }

    pub(super) fn from_mod_effects(effects: ModEffects, network: bool) -> Self {
        let mut sheets = Vec::new();
        let mut push_sheet = |mut sheet: Sheet| {
            let idx = sheets.len();
            sheet.set_id(idx);
            sheets.push(sheet);
            idx
        };
        let vehicle_destroyed = effects.vehicle_destroyed.map(&mut push_sheet);
        let destroyed_by_type = effects
            .destroyed_by_type
            .into_iter()
            .map(|(k, s)| (k, push_sheet(s)))
            .collect();
        let anims = effects
            .anims
            .into_iter()
            .map(|(k, s)| (upper_bytes(name_bytes(&k)), push_sheet(s)))
            .collect();
        Self {
            sheets,
            vehicle_destroyed,
            destroyed_by_type,
            anims,
            frames: Default::default(),
            gpu_tier: GpuDegradeTier::Normal,
            network,
            playing: VecDeque::new(),
            first_line: 0,
        }
    }

    pub(super) fn is_hd(&self) -> bool {
        self.sheets.iter().any(Sheet::is_hd)
    }

    #[cfg(test)]
    pub(super) fn playing_positions(&self) -> impl Iterator<Item = Pos> {
        self.playing.iter().map(|entry| entry.pos)
    }

    pub(super) fn clear(&mut self) {
        self.playing.clear();
    }

    /// Apply GPU degradation tier: in-place density downgrade for `Tier1+`, and
    /// Tier 2/3 eviction of unused optional frame slots (Round 16 F03).
    pub(super) fn apply_gpu_degrade_tier(
        &mut self,
        scene: &mut Scene,
        tier: GpuDegradeTier,
        protected: &HashSet<u32>,
    ) {
        self.gpu_tier = tier;
        let max_scale = tier.max_scale();
        if max_scale < 4 {
            let sheets = &self.sheets;
            let report = self
                .frames
                .downgrade_in_place_for_tier(scene, max_scale, |id| sheets.get(id));
            self.frames
                .release_redundant_slots(scene, &report.redundant_hd_ids);
        }
        if matches!(tier, GpuDegradeTier::Tier2 | GpuDegradeTier::Tier3) {
            self.frames
                .evict_unused_optional_for_tier2(scene, protected);
        }
    }

    fn push_playing(&mut self, entry: PlayingEffect) {
        if self.playing.len() >= MAX_PLAYING {
            self.playing.pop_front();
        }
        self.playing.push_back(entry);
    }

    fn type_name(w: &World, kind: Kind, index: u32) -> Option<&str> {
        match kind {
            Kind::Building => w
                .rules()
                .buildings
                .get(index as usize)
                .map(|b| b.name.as_str()),
            _ => w.rules().unit(kind, index).map(|u| u.name.as_str()),
        }
    }

    fn playing_entry_authorized(
        w: &World,
        view_mode: ViewMode,
        sight: Option<&Sight>,
        entry: &PlayingEffect,
        sensors: &mut Option<Vec<ObjectId>>,
    ) -> Option<Pos> {
        let viewer = view_mode.house();
        // 1. Source vehicle authorization (deploy-attributed Event -> Owned(vid)):
        // requires live_body_authorized (Section 0.4 N01/O01).
        if let Some(vid) = entry.source_vehicle
            && !TickEffectIndex::live_body_authorized(w, view_mode, sight, vid)
        {
            return None;
        }
        // 2. Warning marker re-check (M07).
        if entry.is_warning {
            let anim_id = entry.sim_anim_id?;
            let sim_anim = w.anims.anims.get(&anim_id)?;
            let warning = sim_anim.warning?;
            let at = sim_anim.pos.unwrap_or(entry.pos);
            if !warning_marker_authorized(w, view_mode, warning, at, sensors)
                || !point_visible(w, viewer, sight, at)
            {
                return None;
            }
            return Some(at);
        }
        // 3. Attached emitter (ShotAnim or owner-attached Anim): recompute
        // offset_pos(host.pos, displacement) FIRST and require BOTH
        // live_body_authorized(host) AND point_visible(anchor) (M07/L08).
        if let Some((host_id, displacement)) = entry.attached {
            let host = w.obj(host_id)?;
            if host.combat.killed || !real_type_authorized(w, view_mode, sight, host) {
                return None;
            }
            let anchor = offset_pos(host.pos, displacement);
            if !point_visible(w, viewer, sight, anchor) {
                return None;
            }
            return Some(anchor);
        }
        // 4. Plain world-anchored entry.
        if !point_visible(w, viewer, sight, entry.pos) {
            return None;
        }
        Some(entry.pos)
    }

    /// Legacy entrypoint preserved for existing unit tests; derives `ViewMode`,
    /// builds a single-batch `TickEffectIndex`, and delegates to `tick_with_context`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn tick(&mut self, w: &World, viewer: Option<HouseId>, sight: Option<&Sight>) {
        let view_mode = view_mode_from_legacy(viewer, sight);
        let kill_index = TickEffectIndex::build(&w.effects);
        self.tick_with_context(w, view_mode, sight, &kill_index, &[]);
    }

    pub(super) fn tick_with_context(
        &mut self,
        w: &World,
        view_mode: ViewMode,
        sight: Option<&Sight>,
        kill_index: &TickEffectIndex,
        deploy_sources: &[DeployAnimSource],
    ) {
        use glasnost_ui::setup::{net_period_ms, period_ms};

        let period = if self.network {
            net_period_ms
        } else {
            period_ms
        };
        // spec: S-0201 claims 2, 5 and 17 (paced duration).
        let elapsed = period(w.game_speed);
        let viewer = view_mode.house();
        let mut sensors: Option<Vec<ObjectId>> = None;

        self.playing.retain_mut(|entry| {
            let was_delayed = entry.start_age < 0;
            entry.start_age += elapsed;
            if entry.start_age < 0
                && let Some(mid) = entry.maker_id
                && !w.mutation.makers.contains_key(&mid)
            {
                return false;
            }
            // Bound entries lose authorization permanently, even while
            // waiting or between draws. Plain ground effects gate on release.
            let releasing = was_delayed && entry.start_age >= 0;
            if (entry.is_bound() || releasing)
                && Self::playing_entry_authorized(w, view_mode, sight, entry, &mut sensors)
                    .is_none()
            {
                return false;
            }
            if entry.start_age < 0 {
                return true;
            }
            self.sheets[entry.sheet_idx]
                .cell((entry.start_age / FRAME_MS) as usize)
                .is_some()
        });

        for (event_idx, event) in w.effects.iter().enumerate() {
            match event {
                Effect::Killed {
                    live_kind: Some(kind),
                    type_index,
                    pos,
                    hidden_from,
                    ..
                } => {
                    if !viewer.is_none_or(|h| !hidden_from.contains(&h))
                        || !point_visible(w, viewer, sight, *pos)
                    {
                        continue;
                    }
                    let specific = (!self.destroyed_by_type.is_empty())
                        .then(|| {
                            let ti = (*type_index)?;
                            let name = Self::type_name(w, *kind, ti)?;
                            self.destroyed_by_type
                                .get(&name.to_ascii_uppercase())
                                .copied()
                        })
                        .flatten();
                    let sheet_idx = specific.or_else(|| {
                        (*kind == Kind::Vehicle)
                            .then_some(self.vehicle_destroyed)
                            .flatten()
                    });
                    if let Some(idx) = sheet_idx {
                        self.push_playing(PlayingEffect {
                            sheet_idx: idx,
                            pos: *pos,
                            start_age: 0,
                            attached: None,
                            source_vehicle: None,
                            sim_anim_id: None,
                            maker_id: None,
                            is_warning: false,
                        });
                    }
                }
                Effect::Anim {
                    name,
                    pos,
                    delay,
                    id,
                    ..
                } => {
                    if self.anims.is_empty() {
                        continue;
                    }
                    let key = upper_bytes(name_bytes(name));
                    let Some(&sheet_idx) = self.anims.get(&key) else {
                        continue;
                    };
                    let deploy_src = deploy_sources
                        .get(event_idx)
                        .copied()
                        .unwrap_or(DeployAnimSource::Unrelated);

                    let mut source_vehicle = None;
                    let mut attached = None;
                    let mut sim_anim_id = *id;
                    let mut is_warning = false;
                    let mut anchor_pos = *pos;

                    match deploy_src {
                        DeployAnimSource::Owned(vid) => {
                            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, vid)
                                || !point_visible(w, viewer, sight, *pos)
                            {
                                continue;
                            }
                            source_vehicle = Some(vid);
                        }
                        DeployAnimSource::Ambiguous => {
                            if view_mode.is_restricted() {
                                continue;
                            }
                            if !point_visible(w, viewer, sight, *pos) {
                                continue;
                            }
                        }
                        DeployAnimSource::Unrelated => {
                            if let Some(anim_id) = *id {
                                let Some(sim_anim) = w.anims.anims.get(&anim_id) else {
                                    continue;
                                };
                                if let Some(warning) = sim_anim.warning {
                                    let at = sim_anim.pos.unwrap_or(*pos);
                                    if !warning_marker_authorized(
                                        w,
                                        view_mode,
                                        warning,
                                        at,
                                        &mut sensors,
                                    ) || !point_visible(w, viewer, sight, at)
                                    {
                                        continue;
                                    }
                                    is_warning = true;
                                    anchor_pos = at;
                                } else if let Some((host_id, displacement)) = sim_anim.owner {
                                    let Some(host) = w.obj(host_id) else {
                                        continue;
                                    };
                                    let current_anchor = offset_pos(host.pos, displacement);
                                    if !TickEffectIndex::live_body_authorized(
                                        w, view_mode, sight, host_id,
                                    ) || !point_visible(w, viewer, sight, *pos)
                                        || !point_visible(w, viewer, sight, current_anchor)
                                    {
                                        continue;
                                    }
                                    attached = Some((host_id, displacement));
                                    anchor_pos = current_anchor;
                                } else if !point_visible(w, viewer, sight, *pos) {
                                    continue;
                                }
                            } else {
                                if name.eq_ignore_ascii_case(
                                    glasnost_sim::superweapons::WARNING_MARKER,
                                ) {
                                    continue;
                                }
                                if !point_visible(w, viewer, sight, *pos) {
                                    continue;
                                }
                                sim_anim_id = None;
                            }
                        }
                    }

                    let start_age = -(i64::from(delay.unwrap_or(0).max(0)).saturating_mul(elapsed));
                    self.push_playing(PlayingEffect {
                        sheet_idx,
                        pos: anchor_pos,
                        start_age,
                        attached,
                        source_vehicle,
                        sim_anim_id,
                        maker_id: None,
                        is_warning,
                    });
                }
                Effect::ShotAnim {
                    name,
                    pos,
                    delay,
                    attached: shot_attached,
                    id,
                    ..
                } => {
                    if self.anims.is_empty() {
                        continue;
                    }
                    let key = upper_bytes(name_bytes(name));
                    let Some(&sheet_idx) = self.anims.get(&key) else {
                        continue;
                    };
                    let mut attached = None;
                    let mut sim_anim_id = *id;
                    let mut is_warning = false;
                    let mut anchor_pos = *pos;

                    if let Some((firer, displacement)) = *shot_attached {
                        // Round 16 / M07: enforce ALL THREE simultaneously at capture!
                        let Some(host) = w.obj(firer) else {
                            continue;
                        };
                        let current_anchor = offset_pos(host.pos, displacement);
                        if !TickEffectIndex::live_body_authorized(w, view_mode, sight, firer)
                            || !point_visible(w, viewer, sight, *pos)
                            || !point_visible(w, viewer, sight, current_anchor)
                        {
                            continue;
                        }
                        attached = Some((firer, displacement));
                        anchor_pos = current_anchor;
                    } else if let Some(anim_id) = *id {
                        let Some(sim_anim) = w.anims.anims.get(&anim_id) else {
                            continue;
                        };
                        if let Some(warning) = sim_anim.warning {
                            let at = sim_anim.pos.unwrap_or(*pos);
                            if !warning_marker_authorized(w, view_mode, warning, at, &mut sensors)
                                || !point_visible(w, viewer, sight, at)
                            {
                                continue;
                            }
                            is_warning = true;
                            anchor_pos = at;
                        } else if let Some((host_id, displacement)) = sim_anim.owner {
                            let Some(host) = w.obj(host_id) else {
                                continue;
                            };
                            let current_anchor = offset_pos(host.pos, displacement);
                            if !TickEffectIndex::live_body_authorized(w, view_mode, sight, host_id)
                                || !point_visible(w, viewer, sight, *pos)
                                || !point_visible(w, viewer, sight, current_anchor)
                            {
                                continue;
                            }
                            attached = Some((host_id, displacement));
                            anchor_pos = current_anchor;
                        } else if !point_visible(w, viewer, sight, *pos) {
                            continue;
                        }
                    } else {
                        if name.eq_ignore_ascii_case(glasnost_sim::superweapons::WARNING_MARKER) {
                            continue;
                        }
                        if !point_visible(w, viewer, sight, *pos) {
                            continue;
                        }
                        sim_anim_id = None;
                    }

                    let start_age = -(i64::from(delay.unwrap_or(0).max(0)).saturating_mul(elapsed));
                    self.push_playing(PlayingEffect {
                        sheet_idx,
                        pos: anchor_pos,
                        start_age,
                        attached,
                        source_vehicle: None,
                        sim_anim_id,
                        maker_id: None,
                        is_warning,
                    });
                }
                Effect::Maker {
                    id,
                    pos,
                    owner,
                    event: MakerEvent::Made,
                    ..
                } => {
                    // Round 15 R05 / Round 16 F07: match ONLY MakerEvent::Made,
                    // require owner.is_none() and !m.conversion && m.owner.is_none(),
                    // and look up via canonical sim_player_anim_bytes(&m.player.name).
                    if self.anims.is_empty() || owner.is_some() {
                        continue;
                    }
                    let Some(m) = w.mutation.makers.get(id) else {
                        continue;
                    };
                    if m.conversion || m.owner.is_some() {
                        continue;
                    }
                    let key = upper_bytes(sim_player_anim_bytes(&m.player.name).into_owned());
                    let Some(&sheet_idx) = self.anims.get(&key) else {
                        continue;
                    };
                    let deploy_src = deploy_sources
                        .get(event_idx)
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
                    let start_age =
                        -(i64::from(m.player.loop_delay().max(0)).saturating_mul(elapsed));
                    self.push_playing(PlayingEffect {
                        sheet_idx,
                        pos: *pos,
                        start_age,
                        attached: None,
                        source_vehicle,
                        sim_anim_id: None,
                        maker_id: Some(*id),
                        is_warning: false,
                    });
                }
                _ => {}
            }
        }
        let _ = kill_index;
    }

    // Keep beams above the normal status extras (S-0102 claim 2), but
    // under the lettering. The status pass can change size between ticks.
    // Earlier spot groups are waves interleaved with the object layers.
    pub(super) fn after_lines(&mut self, scene: &Scene) {
        self.first_line = scene.spots.partition_point(|g| g.at != usize::MAX);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn draw(
        &mut self,
        scene: &mut Scene,
        w: &World,
        viewer: Option<HouseId>,
        sight: Option<&Sight>,
    ) {
        let view_mode = view_mode_from_legacy(viewer, sight);
        self.draw_with_mode(scene, w, view_mode, sight);
    }

    pub(super) fn draw_with_mode(
        &mut self,
        scene: &mut Scene,
        w: &World,
        view_mode: ViewMode,
        sight: Option<&Sight>,
    ) {
        if self.playing.is_empty() {
            return;
        }
        // Round 16 F03: Tier 2/3 trims optional legacy vehicle/anim overlay draws.
        if matches!(self.gpu_tier, GpuDegradeTier::Tier2 | GpuDegradeTier::Tier3) {
            return;
        }
        for line in scene.spots.iter_mut().skip(self.first_line) {
            line.at = scene.items.len();
        }
        let max_scale = self.gpu_tier.max_scale();
        let mut sensors: Option<Vec<ObjectId>> = None;

        // Re-verify authorization & visibility on EVERY draw, discarding
        // unauthorized/detached/hidden attached or source-vehicle entries (M07/N01).
        let mut i = 0;
        while i < self.playing.len() {
            let entry = self.playing[i];
            if entry.start_age < 0 {
                i += 1;
                continue;
            }
            let Some(draw_pos) =
                Self::playing_entry_authorized(w, view_mode, sight, &entry, &mut sensors)
            else {
                // Attached, warning, or source-vehicle-bound effects fail closed
                // and are discarded immediately when their authorization lapses;
                // plain world-anchored effects simply skip drawing while hidden.
                if entry.is_bound() {
                    self.playing.remove(i);
                } else {
                    i += 1;
                }
                continue;
            };
            i += 1;

            let sheet = &self.sheets[entry.sheet_idx];
            // spec: S-0101 F1, F2. Use the actual hit/anchor point, height included.
            let (x, y) =
                glasnost_render::projection::project_lifted(draw_pos.x, draw_pos.y, draw_pos.z);
            let Some(image) = self.frames.try_get_scaled(
                scene,
                sheet,
                (entry.start_age / FRAME_MS) as u32,
                max_scale,
            ) else {
                continue;
            };
            // RGBA pixels supply literal colours. Row paint still needs a
            // valid index, even on a map with no palette assets.
            if scene.rows.is_empty() {
                scene.add_row([0; 256]);
            }
            scene.items.push(Item {
                image,
                x: x + sheet.offset.0 - sheet.logical_size.0 / 2,
                y: y + sheet.offset.1 - sheet.logical_size.1 / 2,
                test: DepthTest::Ignore,
                depth: flat(),
                paint: Paint::Row(0),
                group: Group::Effects,
                provisional: false,
                object: None,
                stack: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_sim::{cloak::CloakState, combat::damage, econ::shroud, rules::Kind, testkit};

    fn effects() -> VehicleEffects {
        let grid: crate::art::EffectGrid =
            serde_json::from_str(r#"{"file":"boom.png","columns":5,"rows":4,"offset":[0,-14]}"#)
                .unwrap();
        let sheet = grid
            .decode(include_bytes!("../../examples/comic_boom/content/boom.png"))
            .unwrap();
        VehicleEffects::new(sheet, false)
    }

    const HIT: damage::Hit = damage::Hit {
        amount: 100_000,
        warhead: None,
        distance: 0,
        attacker: None,
        house: None,
        ignore_defences: true,
        no_escape: true,
    };

    // spec: S-0302, S-0312. The victim is gone by the time the view draws.
    #[test]
    fn simultaneous_losses_share_frames_and_redraws_do_not_advance_the_clock() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let mut effect = effects();
        let mut scene = Scene::default();
        let a = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, -3, 0), 0);
        let b = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 3, 0), 0);
        let c = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            1,
            testkit::mid(40, 0, 4),
            0,
        );
        damage::apply(&mut w, a, damage::Hit { amount: 1, ..HIT });
        damage::apply(&mut w, c, HIT);
        effect.tick(&w, None, None);
        assert!(effect.playing.is_empty());
        w.effects.clear();
        for id in [a, b] {
            damage::apply(&mut w, id, HIT);
            assert!(w.obj(id).is_none());
        }
        let mut seen = std::collections::BTreeSet::new();
        for frame in 0..20 {
            effect.tick(&w, None, None);
            w.effects.clear();
            for _ in 0..2 {
                scene.items.clear();
                effect.draw(&mut scene, &w, None, None);
                assert_eq!(scene.items.len(), 2);
                assert_ne!(scene.items[0].x, scene.items[1].x);
                assert!(scene.items.iter().all(|i| i.image == scene.items[0].image
                    && !i.provisional
                    && i.object.is_none()));
                seen.insert(scene.items[0].image);
                assert_eq!(seen.len(), frame + 1);
            }
        }
        effect.tick(&w, None, None);
        assert!(effect.playing.is_empty());
    }

    // spec: S-0409, S-0110, S-0516. A hidden loss must not start a
    // burst that becomes visible when the player explores the cell later.
    #[test]
    fn shroud_cloak_and_restricted_watch_hide_vehicle_losses() {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        let viewer = HouseId(0);
        let mut effect = effects();
        let a = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 0, 0), 0);
        let b = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 2, 0), 0);
        let point = w.obj(a).unwrap().pos;
        w.obj_mut(b).unwrap().cloak.state = CloakState::Cloaked;
        damage::apply(&mut w, a, HIT);
        damage::apply(&mut w, b, HIT);
        effect.tick(&w, Some(viewer), None);
        assert!(effect.playing.is_empty());
        shroud::crate_reveal(&mut w, viewer);
        let fog = Sight::new(&w, viewer, true);
        effect.tick(&w, Some(viewer), Some(&fog));
        assert!(effect.playing.is_empty());
        effect.tick(&w, Some(viewer), None);
        assert_eq!(effect.playing.len(), 1);
        assert_eq!(effect.playing[0].sheet_idx, 0);
        assert_eq!(effect.playing[0].pos, point);
        assert_eq!(effect.playing[0].start_age, 0);
        let mut scene = Scene::default();
        effect.draw(&mut scene, &w, Some(viewer), Some(&fog));
        assert!(scene.items.is_empty());
        effect.clear();
        effect.tick(&w, None, None);
        assert_eq!(effect.playing.len(), 2);
    }

    #[test]
    fn per_unit_type_destroyed_and_named_anim_hooks_render_distinct_sheets() {
        let decode = |rgba: [u8; 4], scale: u8| {
            let png = crate::art::tests::png(4 * u32::from(scale), 2 * u32::from(scale), rgba);
            crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], scale)
                .decode(&png)
                .unwrap()
        };
        let mut mod_fx = ModEffects {
            vehicle_destroyed: Some(decode([255, 0, 0, 255], 1)),
            destroyed_by_type: BTreeMap::from([
                ("CART".to_owned(), decode([0, 255, 0, 255], 1)),
                ("WALKER".to_owned(), decode([0, 0, 255, 255], 2)),
            ]),
            anims: BTreeMap::from([("ART-EXP1".to_owned(), decode([255, 255, 0, 255], 1))]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);
        assert!(fx.is_hd());

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, -2, 0), 0);
        let walker = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "WALKER",
            1,
            testkit::mid(40, 2, 0),
            0,
        );
        let anim_cell = testkit::mid(40, 0, 3);
        let shot_cell = testkit::mid(40, 0, -3);
        let anim_pos = Pos::new(anim_cell.x * 256 + 128, anim_cell.y * 256 + 128, 0);
        let shot_pos = Pos::new(shot_cell.x * 256 + 128, shot_cell.y * 256 + 128, 0);

        // Destroy both units (object is gone from World after damage::apply!).
        damage::apply(&mut w, cart, HIT);
        damage::apply(&mut w, walker, HIT);
        assert!(w.obj(cart).is_none() && w.obj(walker).is_none());

        // Emit case-insensitive named Anim and ShotAnim events.
        w.effects.push(Effect::Anim {
            name: "art-exp1".into(),
            pos: anim_pos,
            delay: None,
            reverse: false,
            z_adjust: None,
            id: None,
        });
        w.effects.push(Effect::ShotAnim {
            name: "Art-Exp1".into(),
            pos: shot_pos,
            delay: None,
            attached: None,
            z_adjust: None,
            id: None,
        });
        // Non-matching anim name must not trigger.
        w.effects.push(Effect::Anim {
            name: "UNMATCHED".into(),
            pos: anim_pos,
            delay: None,
            reverse: false,
            z_adjust: None,
            id: None,
        });

        fx.tick(&w, None, None);
        // 1 CART destroyed + 1 WALKER destroyed + 1 Anim + 1 ShotAnim = 4 active bursts.
        assert_eq!(fx.playing.len(), 4);

        let mut scene = Scene::default();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 4);

        // Distinct sheets must have distinct scene images and distinct RGB colors
        // (proving unique Sheet.id prevents Frames cache collisions!).
        let pixel_of = |img: u32| scene.rgb_indices(img).unwrap()[0];
        let cart_img = scene.items[0].image;
        let walker_img = scene.items[1].image;
        let anim_img = scene.items[2].image;
        let shot_img = scene.items[3].image;
        assert_eq!(pixel_of(cart_img), [0, 255, 0, 0]);
        assert_eq!(pixel_of(walker_img), [0, 0, 255, 0]);
        assert_eq!(scene.image_scale(walker_img), 2);
        assert_eq!(pixel_of(anim_img), [255, 255, 0, 0]);
        assert_eq!(anim_img, shot_img, "same anim sheet shares frame image");
        assert_ne!(cart_img, walker_img);
        assert_ne!(cart_img, anim_img);
    }

    #[test]
    fn delayed_anim_waits_before_drawing_and_active_instances_are_capped() {
        let png = crate::art::tests::png(4, 2, [255, 128, 0, 255]);
        let sheet = crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], 1)
            .decode(&png)
            .unwrap();
        let mut mod_fx = ModEffects {
            vehicle_destroyed: None,
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::from([("BOOM".to_owned(), sheet)]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3; // 48 ms per tick == FRAME_MS
        let cell = testkit::mid(40, 0, 0);
        let pos = Pos::new(cell.x * 256 + 128, cell.y * 256 + 128, 0);

        // Delayed anim (delay = 2 ticks) must not draw on tick 0 or tick 1,
        // then draw frame 0 on tick 2, frame 1 on tick 3, and expire on tick 4.
        w.effects.push(Effect::Anim {
            name: "BOOM".into(),
            pos,
            delay: Some(2),
            reverse: false,
            z_adjust: None,
            id: None,
        });
        let mut scene = Scene::default();
        fx.tick(&w, None, None);
        w.effects.clear();
        assert_eq!(fx.playing.len(), 1);
        fx.draw(&mut scene, &w, None, None);
        assert!(scene.items.is_empty(), "tick 0: still delayed");

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert!(scene.items.is_empty(), "tick 1: still delayed");

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 1, "tick 2: plays frame 0");
        let frame0 = scene.items[0].image;

        fx.tick(&w, None, None);
        scene.items.clear();
        fx.draw(&mut scene, &w, None, None);
        assert_eq!(scene.items.len(), 1, "tick 3: plays frame 1");
        assert_ne!(scene.items[0].image, frame0);

        fx.tick(&w, None, None);
        assert!(fx.playing.is_empty(), "tick 4: finished after 2 frames");

        // Flooding beyond MAX_PLAYING caps active instances and drops oldest entries.
        for i in 0..(MAX_PLAYING + 50) {
            w.effects.push(Effect::Anim {
                name: "BOOM".into(),
                pos: Pos::new(pos.x + i as i32, pos.y, 0),
                delay: None,
                reverse: false,
                z_adjust: None,
                id: None,
            });
        }
        fx.tick(&w, None, None);
        w.effects.clear();
        assert_eq!(fx.playing.len(), MAX_PLAYING);
        assert_eq!(fx.playing.front().unwrap().pos.x, pos.x + 50);
        assert_eq!(
            fx.playing.back().unwrap().pos.x,
            pos.x + (MAX_PLAYING + 49) as i32
        );
    }

    #[test]
    fn m07_attached_shot_anim_enforces_three_way_capture_and_recomputes_anchor_on_draw() {
        let png = crate::art::tests::png(4, 2, [0, 255, 255, 255]);
        let sheet = crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], 1)
            .decode(&png)
            .unwrap();
        let mut mod_fx = ModEffects {
            vehicle_destroyed: None,
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::from([("MUZZLE".to_owned(), sheet)]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let viewer = HouseId(0);
        shroud::crate_reveal(&mut w, viewer);
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 0, 0), 0);
        let pos = w.obj(firer).unwrap().pos;

        // Cloaked enemy firer must NOT capture an attached ShotAnim even though pos is visible.
        w.obj_mut(firer).unwrap().cloak.state = CloakState::Cloaked;
        w.effects.push(Effect::ShotAnim {
            name: "MUZZLE".into(),
            pos,
            delay: None,
            attached: Some((firer, Pos::new(64, 0, 0))),
            z_adjust: None,
            id: None,
        });
        fx.tick(&w, Some(viewer), None);
        assert!(
            fx.playing.is_empty(),
            "cloaked firer must be rejected at capture"
        );

        // Uncloak firer: capture succeeds and follows host movement on draw.
        w.obj_mut(firer).unwrap().cloak.state = CloakState::Uncloaked;
        fx.tick(&w, Some(viewer), None);
        assert_eq!(fx.playing.len(), 1);
        w.effects.clear();

        // Move host: draw must project at offset_pos(host.pos, displacement).
        let moved = Pos::new(pos.x + 512, pos.y + 256, pos.z);
        w.obj_mut(firer).unwrap().pos = moved;
        let expected_anchor = offset_pos(moved, Pos::new(64, 0, 0));
        let (ex, ey) = glasnost_render::projection::project_lifted(
            expected_anchor.x,
            expected_anchor.y,
            expected_anchor.z,
        );
        let mut scene = Scene::default();
        fx.draw(&mut scene, &w, Some(viewer), None);
        assert_eq!(scene.items.len(), 1);
        assert_eq!(scene.items[0].x, ex - 1);
        assert_eq!(scene.items[0].y, ey - 1);

        // If firer cloaks before next draw, attached effect is discarded immediately.
        w.obj_mut(firer).unwrap().cloak.state = CloakState::Cloaked;
        scene.items.clear();
        fx.draw(&mut scene, &w, Some(viewer), None);
        assert!(scene.items.is_empty());
        assert!(fx.playing.is_empty());
    }

    #[test]
    fn r05_forward_maker_dispatches_only_made_and_gates_deploy_source_vehicle() {
        let png = crate::art::tests::png(4, 2, [255, 0, 255, 255]);
        let sheet = crate::art::EffectGrid::new("fx.png".into(), 2, 1, [0, 0], 1)
            .decode(&png)
            .unwrap();
        let mut mod_fx = ModEffects {
            vehicle_destroyed: None,
            destroyed_by_type: BTreeMap::new(),
            anims: BTreeMap::from([("DEPLOYFX".to_owned(), sheet)]),
        };
        mod_fx.assign_ids();
        let mut fx = VehicleEffects::from_mod_effects(mod_fx, false);

        let mut w = testkit::game_with(&testkit::combat_ruleset(), 40, 3);
        w.game_speed = 3;
        let viewer = HouseId(0);
        shroud::crate_reveal(&mut w, viewer);
        let veh = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, testkit::mid(40, 0, 0), 0);
        let pos = w.obj(veh).unwrap().pos;

        let maker_id = ObjectId(9001);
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
        let mut env = DummyEnv;
        let player = glasnost_sim::anim_clock::Player::new(
            b"DEPLOYFX",
            glasnost_sim::anim_clock::Playback::missing(),
            w.tick,
            None,
            &mut env,
            &glasnost_sim::anim_clock::AnimQuirks::default(),
        );
        w.mutation.makers.insert(
            maker_id,
            glasnost_sim::mutation::Maker {
                anim: None,
                player,
                pos,
                layer: glasnost_sim::world::Layer::Ground,
                owner: None,
                spot: (pos.cell(), 0),
                conversion: false,
            },
        );

        // Ambiguous deploy source in restricted view must be declined.
        w.effects.push(Effect::Maker {
            id: maker_id,
            name: "DEPLOYFX".into(),
            pos,
            owner: None,
            frame: 0,
            event: MakerEvent::Made,
        });
        let kill_index = TickEffectIndex::build(&w.effects);
        fx.tick_with_context(
            &w,
            ViewMode::LocalPlayer(viewer),
            None,
            &kill_index,
            &[DeployAnimSource::Ambiguous],
        );
        assert!(
            fx.playing.is_empty(),
            "Ambiguous deploy in restricted view must decline"
        );

        // Owned(veh) succeeds when veh is visible & authorized, and drops if veh cloaks on draw.
        fx.tick_with_context(
            &w,
            ViewMode::LocalPlayer(viewer),
            None,
            &kill_index,
            &[DeployAnimSource::Owned(veh)],
        );
        assert_eq!(fx.playing.len(), 1);
        assert_eq!(fx.playing[0].source_vehicle, Some(veh));
        assert_eq!(fx.playing[0].maker_id, Some(maker_id));

        w.obj_mut(veh).unwrap().cloak.state = CloakState::Cloaked;
        let mut scene = Scene::default();
        fx.draw_with_mode(&mut scene, &w, ViewMode::LocalPlayer(viewer), None);
        assert!(scene.items.is_empty());
        assert!(fx.playing.is_empty());
    }
}
