//! Client-side projection, world-space indicators, radar overlays, and modal
//! input handling for declarative mod HUD widgets (#634).
//!
//! All HUD views are pure projections of canonical [`World`] state. No
//! presentation state ever feeds the simulation, and all choice submissions
//! route through the shared `Order::ModAction` lockstep path (`#632`, S-0213).
//!
//! // nocite: design: #634 declarative engine-owned mod HUD session integration

use std::collections::BTreeMap;

use glasnost_map::CellXY;
use glasnost_render::projection::{TERRAIN_LIFT, local_area_rect, project_lifted};
use glasnost_sim::cloak;
use glasnost_sim::econ::shroud;
use glasnost_sim::gameplay;
use glasnost_sim::mod_actions;
use glasnost_sim::mod_hud::{self, MAX_KEY_BYTES, RecordKind, Scope};
use glasnost_sim::world::{HouseId, Object, ObjectId, Pos, World};
use glasnost_ui::draw::{DrawList, Prim, colour};
use glasnost_ui::geom::{Point, Rect};
use glasnost_ui::hud::HudHit;
use glasnost_ui::mod_hud::{Control, Model, PanelState, RadarMark, RadarOverlay};
use glasnost_ui::widget::{Focus, Nav, Targets};

use crate::mapview::watch::Sight;

use super::camera::Grid;
use super::{Button, Session, Tool, next_stamp};

/// Maximum world-space rings drawn per frame (`4 publishers × 4 rings`).
// nocite: design: #634 world ring geometry cap
const MAX_WORLD_RINGS: usize = 16;

/// Maximum projected perimeter dots per world-space ring.
// nocite: design: #634 world ring perimeter sample cap
const MAX_RING_DOTS: usize = 128;

/// Maximum unit attachments (`Badge` / `Bar`) processed per frame (`4 × 16`).
// nocite: design: #634 world attachment geometry cap
const MAX_WORLD_ATTACHMENTS: usize = 64;

/// Maximum stacked attachments shown directly above a single unit before `+N`.
// nocite: design: #634 per-unit attachment stack cap
const MAX_STACK_PER_UNIT: usize = 3;

/// Maximum minimap markers/pings projected onto the radar overlay (`4 × 8`).
// nocite: design: #634 radar overlay entry cap
const MAX_RADAR_OVERLAY_MARKS: usize = 32;

/// Identity of the last observed public campaign transmission posting (`#631`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct ObservedTransmission {
    publisher: u8,
    posted_tick: i32,
    id: String,
}

/// Local presentation state owned by [`Session`] for declarative mod HUD widgets.
#[derive(Default)]
pub(super) struct ModHud {
    pub(super) panel: PanelState,
    pub(super) choice_refused: bool,
    pub(super) press: Option<ModHudPress>,
    pub(super) choice_targets: Targets<HudHit>,
    pub(super) choice_focus: Focus<HudHit>,
    pub(super) stamp: u64,
    pub(super) drawn: u64,
    last_viewer: Option<(Option<HouseId>, bool)>,
    last_watching: bool,
    last_transmission: Option<ObservedTransmission>,
    pending_transmission_cue: Option<String>,
    suppress_transmission_backfill: bool,
}

impl ModHud {
    pub(super) fn changed(&mut self) {
        self.stamp = next_stamp();
    }

    pub(super) fn mark_drawn(&mut self) {
        self.drawn = self.stamp;
    }
}

/// Snapshot of a choice card's identity captured at pointer/touch press time
/// so any expiry, replacement, or page change cancels a held release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChoiceSnapshot {
    publisher: u8,
    key: [u8; MAX_KEY_BYTES],
    key_len: u8,
    page: usize,
}

impl ChoiceSnapshot {
    fn from_key(key: &mod_hud::Key, page: usize) -> Self {
        let mut buf = [0u8; MAX_KEY_BYTES];
        let bytes = key.id.as_bytes();
        let len = bytes.len().min(MAX_KEY_BYTES);
        buf[..len].copy_from_slice(&bytes[..len]);
        Self {
            publisher: key.publisher,
            key: buf,
            key_len: len as u8,
            page,
        }
    }
}

/// Shared by mouse presses and delayed touch taps (`PressOrigin`) so a release
/// never activates a replaced, expired, resized, or closed HUD control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::game) struct ModHudPress {
    stamp: u64,
    modal: bool,
    control: Control,
    rect: Rect,
    choice: Option<ChoiceSnapshot>,
}

impl ModHudPress {
    pub(super) fn is_modal(self) -> bool {
        self.modal
    }
}

impl Session {
    /// Current HUD viewer scope `(viewer, read_only)`.
    ///
    /// - Active playing house: `(Some(h), false)` (sees `Public` + `House(h)`).
    /// - Watch (including following a house), spectator, replay, post-defeat
    ///   observer, resigned, or disconnected: `(None, true)` (public-only, read-only).
    // nocite: design: #634 viewer scope and read-only enforcement
    pub(super) fn mod_hud_viewer_scope(&self) -> (Option<HouseId>, bool) {
        let w = self.play.world();
        if !self.play.watching()
            && !self.play.replaying
            && !self.resigned
            && self.orders_live
            && (!self.network || self.play.outbox.is_some())
            && let Some(h) = self.play.local
            && mod_hud::choice_eligible(w, Scope::House(h))
        {
            (Some(h), false)
        } else {
            (None, true)
        }
    }

    fn mod_hud_scope_visible(&self, scope: Scope) -> bool {
        let (viewer, read_only) = self.mod_hud_viewer_scope();
        match scope {
            Scope::Public => true,
            Scope::House(h) => !read_only && viewer == Some(h),
        }
    }

    fn visible_choice_ids(&self) -> Vec<u64> {
        let w = self.play.world();
        if w.mod_hud.is_none() || mod_actions::definitions(w).is_none() {
            return Vec::new();
        }
        mod_hud::records(w)
            .filter_map(|(_, record)| {
                if !self.mod_hud_scope_visible(record.scope) {
                    return None;
                }
                match &record.kind {
                    RecordKind::Choice(offer) if !offer.options.is_empty() => Some(offer.offer_id),
                    _ => None,
                }
            })
            .collect()
    }

    fn has_visible_choices(&self) -> bool {
        !self.visible_choice_ids().is_empty()
    }

    /// Whether the declarative choice modal is currently open over a live visible offer.
    pub(in crate::game) fn choice_modal_open(&self) -> bool {
        self.mod_hud.panel.choice_open && self.has_visible_choices()
    }

    /// Current choice modal hit targets in logical UI coordinates.
    pub fn choice_targets(&self) -> &Targets<HudHit> {
        &self.mod_hud.choice_targets
    }

    /// Current mod HUD local panel presentation state.
    pub fn mod_hud_panel(&self) -> PanelState {
        self.mod_hud.panel
    }

    /// Build a fresh per-frame HUD model from canonical [`World`] state,
    /// including verified campaign mission objective & transmission localization (`#631`).
    pub(super) fn build_mod_hud_model(&self) -> Model {
        let (viewer, read_only) = self.mod_hud_viewer_scope();
        glasnost_ui::mod_hud::build_model_with_mission(
            self.play.world(),
            viewer,
            read_only,
            self.pending_choice(),
            self.mod_hud.choice_refused,
            self.mission_hud.as_ref(),
        )
    }

    fn current_transmission(&self) -> Option<ObservedTransmission> {
        let w = self.play.world();
        let hud = w.mod_hud.as_deref()?;
        let mission_pub = self.mission_hud.as_ref().map(|m| m.publisher);
        for (key, record) in mod_hud::records(w) {
            if record.scope != Scope::Public || key.id != glasnost_sim::mission::COMMS_KEY {
                continue;
            }
            if let Some(pub_idx) = mission_pub
                && key.publisher != pub_idx
            {
                continue;
            }
            if let RecordKind::Transmission(tx) = &record.kind
                && mod_hud::publisher_bit(key.publisher)
                    .is_some_and(|bit| hud.active_mask & bit != 0)
            {
                return Some(ObservedTransmission {
                    publisher: key.publisher,
                    posted_tick: tx.posted_tick,
                    id: tx.id.clone(),
                });
            }
        }
        None
    }

    /// Snapshot the current world's active transmission without queuing a cue,
    /// suppressing historical audio backfill across snapshot restore, rejoin,
    /// replay switch, or seek (`#631`).
    pub(in crate::game) fn suppress_transmission_backfill(&mut self) {
        self.mod_hud.last_transmission = self.current_transmission();
        self.mod_hud.pending_transmission_cue = None;
        self.mod_hud.suppress_transmission_backfill = false;
    }

    fn observe_transmission(&mut self) {
        let current = self.current_transmission();
        if self.put_off_frames || self.mod_hud.suppress_transmission_backfill {
            self.mod_hud.last_transmission = current;
            if !self.put_off_frames {
                self.mod_hud.suppress_transmission_backfill = false;
            }
            return;
        }
        if current != self.mod_hud.last_transmission {
            if let Some(ref obs) = current {
                self.mod_hud.pending_transmission_cue = Some(obs.id.clone());
            }
            self.mod_hud.last_transmission = current;
        }
    }

    /// Return the transmission definition ID ONCE per newly observed live
    /// campaign transmission posting `(publisher, posted_tick, id)`, suppressing
    /// repeats on redraw/pause/seek and suppressing backlog during catch-up (`#631`).
    pub fn take_new_transmission_cue(&mut self) -> Option<String> {
        self.observe_transmission();
        self.mod_hud.pending_transmission_cue.take()
    }

    /// Full reset of transient mod HUD UI state (called on session swap,
    /// restore, catch-up, replay switch, and replay frame seek).
    pub(in crate::game) fn reset_mod_hud(&mut self) {
        self.mod_hud = ModHud {
            suppress_transmission_backfill: true,
            ..ModHud::default()
        };
        self.mod_hud.changed();
        self.targets
            .list
            .retain(|(_, h)| !matches!(h, HudHit::ModHud(_)));
        self.targets
            .stops
            .retain(|s| !matches!(s.main, HudHit::ModHud(_)));
    }

    /// Open the choice modal, clearing competing targeting, drag, selection box,
    /// and held route state cleanly without disturbing `hud_focus`.
    pub(in crate::game) fn open_choice_modal(&mut self) {
        if self.paused || !self.has_visible_choices() {
            return;
        }
        self.cancel_action();
        self.play.tool = Tool::Select;
        self.play.attack_move_armed = false;
        self.drag = None;
        self.right = None;
        self.radar_drag = false;
        self.disarm_box_select();
        self.aim = None;
        self.route_key(false);
        self.name_tip.off();
        self.mod_hud.choice_refused = false;
        self.mod_hud.press = None;
        self.mod_hud.choice_focus = Focus::new();
        self.mod_hud.panel.choice_open = true;
        self.mod_hud.panel.choice_info = None;
        self.mod_hud.changed();
    }

    /// Close the choice modal and clear its transient state, preserving `hud_focus`.
    pub(in crate::game) fn close_choice_modal(&mut self) {
        if !self.mod_hud.panel.choice_open
            && self.mod_hud.panel.choice_info.is_none()
            && !self.mod_hud.choice_refused
            && self.mod_hud.choice_targets.list.is_empty()
        {
            return;
        }
        self.mod_hud.panel.choice_open = false;
        self.mod_hud.panel.choice_info = None;
        self.mod_hud.choice_refused = false;
        self.mod_hud.choice_targets = Targets::new();
        self.mod_hud.choice_focus = Focus::new();
        self.mod_hud.press = None;
        self.mod_hud.changed();
    }

    /// Synchronize transient mod HUD state with current viewer scope and live choices.
    pub(super) fn sync_mod_hud(&mut self) {
        self.observe_transmission();
        let viewer = self.mod_hud_viewer_scope();
        let watching = self.play.watching();
        if self.mod_hud.last_viewer != Some(viewer) || self.mod_hud.last_watching != watching {
            self.mod_hud.last_viewer = Some(viewer);
            self.mod_hud.last_watching = watching;
            self.mod_hud.choice_refused = false;
            self.mod_hud.press = None;
            self.mod_hud.panel.choice_info = None;
            self.mod_hud.panel.choice_page = 0;
            self.mod_hud.panel.tracker_page = 0;
            self.mod_hud.choice_focus = Focus::new();
            self.mod_hud.changed();
        }
        if self.play.world().mod_hud.is_none() {
            if self.mod_hud.panel.choice_open
                || self.mod_hud.panel.compact_sheet_open
                || self.mod_hud.choice_refused
                || !self.mod_hud.choice_targets.list.is_empty()
            {
                self.mod_hud.panel.choice_open = false;
                self.mod_hud.panel.compact_sheet_open = false;
                self.mod_hud.panel.choice_info = None;
                self.mod_hud.choice_refused = false;
                self.mod_hud.press = None;
                self.mod_hud.choice_targets = Targets::new();
                self.mod_hud.choice_focus = Focus::new();
                self.mod_hud.changed();
            }
            return;
        }
        let visible_choices = self.visible_choice_ids();
        if visible_choices.is_empty() {
            // Clear `choice_open` when offers empty so a later offer never
            // pops the modal open unprompted.
            if self.mod_hud.panel.choice_open || self.mod_hud.panel.choice_info.is_some() {
                self.close_choice_modal();
            }
            if self.mod_hud.choice_refused {
                self.mod_hud.choice_refused = false;
                self.mod_hud.changed();
            }
        } else {
            let clamped = self
                .mod_hud
                .panel
                .choice_page
                .min(visible_choices.len() - 1);
            if clamped != self.mod_hud.panel.choice_page {
                self.mod_hud.panel.choice_page = clamped;
                self.mod_hud.changed();
            }
            if let Some((oid, aid, _)) = self.mod_hud.panel.choice_info {
                let active_oid = visible_choices[self.mod_hud.panel.choice_page];
                let still_valid = active_oid == oid
                    && mod_hud::find_choice(self.play.world(), oid)
                        .is_some_and(|(_, _, offer)| offer.options.contains(&aid));
                if !still_valid {
                    self.mod_hud.panel.choice_info = None;
                    self.mod_hud.changed();
                }
            }
        }
    }

    pub(super) fn mod_hud_control(&self, p: Point) -> Option<Control> {
        if self.paused || self.play.world().mod_hud.is_none() {
            return None;
        }
        let point = self.ui.to_ui(p);
        let hit = if self.choice_modal_open() {
            self.mod_hud.choice_targets.hit(point)
        } else {
            self.targets.hit(point)
        };
        match hit {
            Some(HudHit::ModHud(control)) => Some(control),
            _ => None,
        }
    }

    /// Capture an exact press snapshot (stamp, control, rect, modal flag, and
    /// live choice identity) for stale-release verification across mouse & touch.
    pub(in crate::game) fn mod_hud_press_at(&self, p: Point) -> Option<ModHudPress> {
        if self.paused || self.play.world().mod_hud.is_none() {
            return None;
        }
        let modal = self.choice_modal_open();
        let point = self.ui.to_ui(p);
        let list = if modal {
            &self.mod_hud.choice_targets.list
        } else {
            &self.targets.list
        };
        let &(rect, hit) = list.iter().rev().find(|(r, _)| r.contains(point))?;
        let HudHit::ModHud(control) = hit else {
            return None;
        };
        let w = self.play.world();
        let choice = match control {
            Control::PickChoice {
                offer_id,
                action_id,
            } => {
                let (viewer, read_only) = self.mod_hud_viewer_scope();
                if read_only || self.actions.pending().is_some() {
                    return None;
                }
                let h = viewer?;
                if self.action_house() != Some(h) {
                    return None;
                }
                let (key, scope, offer) = mod_hud::find_choice(w, offer_id)?;
                if !self.mod_hud_scope_visible(scope)
                    || !offer.options.contains(&action_id)
                    || mod_actions::choice_status(w, h, action_id, offer_id)
                        .reason
                        .is_some()
                {
                    return None;
                }
                Some(ChoiceSnapshot::from_key(
                    key,
                    self.mod_hud.panel.choice_page,
                ))
            }
            Control::ChoiceInfo {
                offer_id,
                action_id,
            } => {
                let (key, scope, offer) = mod_hud::find_choice(w, offer_id)?;
                if !self.mod_hud_scope_visible(scope) || !offer.options.contains(&action_id) {
                    return None;
                }
                Some(ChoiceSnapshot::from_key(
                    key,
                    self.mod_hud.panel.choice_page,
                ))
            }
            _ => None,
        };
        Some(ModHudPress {
            stamp: self.mod_hud.stamp,
            modal,
            control,
            rect,
            choice,
        })
    }

    pub(super) fn release_mod_hud(
        &mut self,
        start: Point,
        p: Point,
        b: Button,
        outside: bool,
        scrolling: bool,
    ) -> bool {
        let original = self.mod_hud.press.take();
        let modal_active = self.choice_modal_open();
        let modal_press = original.is_some_and(ModHudPress::is_modal);
        if !modal_active
            && !modal_press
            && original.is_none()
            && self.mod_hud_control(start).is_none()
            && self.mod_hud_control(p).is_none()
        {
            return false;
        }
        self.observer.pressed = None;
        self.sync_mod_hud();
        if outside || scrolling {
            return true;
        }
        if b == Button::Right {
            if modal_active {
                if self.mod_hud.panel.choice_info.is_some() {
                    self.mod_hud.panel.choice_info = None;
                    self.mod_hud.choice_focus = Focus::new();
                    self.mod_hud.changed();
                } else {
                    self.close_choice_modal();
                }
            }
            return true;
        }
        if b == Button::Left
            && let Some(press) = original
            && self.mod_hud_press_at(start) == Some(press)
            && self.mod_hud_press_at(p) == Some(press)
        {
            self.mod_hud_hit(press.control);
        }
        true
    }

    pub(in crate::game) fn mod_hud_hit(&mut self, control: Control) {
        if self.paused || self.play.world().mod_hud.is_none() {
            return;
        }
        match control {
            Control::Panel | Control::Comms | Control::ModalBackdrop => {}
            Control::ToggleTracker => {
                let safe = self.compact.safe.clamp_to(self.ui.ui).inset_rect(Rect::new(
                    0,
                    0,
                    self.ui.ui.0,
                    self.ui.ui.1,
                ));
                let map = self.layout().overlay_map.intersect(&safe);
                let narrow = self.compact.use_compact(self.ui.ui) || map.w < 460 || map.h < 240;
                if narrow {
                    let open = !self.mod_hud.panel.compact_sheet_open;
                    self.mod_hud.panel.compact_sheet_open = open;
                    if open {
                        self.actions.panel.open = false;
                        self.upgrade_panel.open = false;
                        self.actions.changed();
                    }
                } else {
                    self.mod_hud.panel.tracker_collapsed = !self.mod_hud.panel.tracker_collapsed;
                }
                self.mod_hud.changed();
            }
            Control::TrackerPrev(n) | Control::TrackerNext(n) => {
                self.mod_hud.panel.tracker_page = n;
                self.mod_hud.changed();
            }
            Control::OpenChoices => {
                if self.has_visible_choices() {
                    self.open_choice_modal();
                }
            }
            Control::ModalClose => {
                self.close_choice_modal();
            }
            Control::ModalPrev(n) | Control::ModalNext(n) => {
                let count = self.visible_choice_ids().len();
                if count > 0 {
                    self.mod_hud.panel.choice_page = n.min(count - 1);
                    self.mod_hud.panel.choice_info = None;
                    self.mod_hud.choice_refused = false;
                    self.mod_hud.choice_focus = Focus::new();
                    self.mod_hud.changed();
                }
            }
            Control::PickChoice {
                offer_id,
                action_id,
            } => {
                self.submit_choice_action(offer_id, action_id);
            }
            Control::ChoiceInfo {
                offer_id,
                action_id,
            } => {
                if mod_hud::find_choice(self.play.world(), offer_id).is_some_and(
                    |(_, scope, offer)| {
                        self.mod_hud_scope_visible(scope) && offer.options.contains(&action_id)
                    },
                ) {
                    self.mod_hud.panel.choice_info = Some((offer_id, action_id, 0));
                    self.mod_hud.choice_focus = Focus::new();
                    self.mod_hud.changed();
                }
            }
            Control::ChoiceInfoBack => {
                self.mod_hud.panel.choice_info = None;
                self.mod_hud.choice_focus = Focus::new();
                self.mod_hud.changed();
            }
            Control::ChoiceInfoPrev(n) | Control::ChoiceInfoNext(n) => {
                if let Some((_, _, page)) = &mut self.mod_hud.panel.choice_info {
                    *page = n;
                    self.mod_hud.changed();
                }
            }
        }
    }

    /// Mouse-wheel paging when resting over the non-modal mod HUD tracker.
    pub(super) fn mod_hud_wheel(&mut self, delta: i32) -> bool {
        if delta == 0
            || self.paused
            || self.choice_modal_open()
            || self.play.world().mod_hud.is_none()
        {
            return false;
        }
        let Some(control) = self.pointer.and_then(|p| self.mod_hud_control(p)) else {
            return false;
        };
        if control == Control::Comms {
            return true;
        }
        let page = self.targets.list.iter().find_map(|(_, hit)| match hit {
            HudHit::ModHud(c @ Control::TrackerPrev(_)) if delta > 0 => Some(*c),
            HudHit::ModHud(c @ Control::TrackerNext(_)) if delta < 0 => Some(*c),
            _ => None,
        });
        if let Some(control) = page {
            self.mod_hud_hit(control);
        }
        true
    }

    /// Keyboard navigation and activation while the choice modal is open.
    ///
    /// Consumes all keys while open; `Enter`/`Space` activation is gated on
    /// `fresh` so held auto-repeats never confirm or skip cards.
    pub(in crate::game) fn choice_modal_key(
        &mut self,
        k: crate::game::client::Key,
        shift: bool,
        fresh: bool,
    ) -> bool {
        use crate::game::client::Key;
        if self.paused || !self.choice_modal_open() {
            return false;
        }
        match k {
            Key::Escape => {
                if self.mod_hud.panel.choice_info.is_some() {
                    self.mod_hud.panel.choice_info = None;
                    self.mod_hud.choice_focus = Focus::new();
                    self.mod_hud.changed();
                } else {
                    self.close_choice_modal();
                }
                true
            }
            Key::Tab | Key::Down | Key::Up | Key::Left | Key::Right => {
                let nav = match k {
                    Key::Tab if shift => Nav::Prev,
                    Key::Tab | Key::Down => Nav::Next,
                    Key::Up => Nav::Prev,
                    Key::Left => Nav::Left,
                    Key::Right => Nav::Right,
                    _ => unreachable!(),
                };
                let _ = self
                    .mod_hud
                    .choice_focus
                    .nav(&self.mod_hud.choice_targets, nav);
                true
            }
            Key::Enter | Key::Space => {
                if !fresh {
                    return true;
                }
                if let Some(HudHit::ModHud(control)) = self
                    .mod_hud
                    .choice_focus
                    .nav(&self.mod_hud.choice_targets, Nav::Activate)
                    && self.mod_hud.stamp == self.mod_hud.drawn
                {
                    self.mod_hud_hit(control);
                }
                true
            }
            _ => true,
        }
    }

    /// Viewer cell visibility for world rings and radar marks (S-0409).
    fn mod_hud_cell_visible(&self, w: &World, cell: CellXY, sight: Option<&Sight>) -> bool {
        if let Some(local) = self.play.local {
            // spec: S-0409 (explored, never seen)
            shroud::explored(w, local, cell)
        } else if let Some(s) = sight {
            s.clear(w, cell)
        } else {
            true
        }
    }

    /// Viewer mobile-unit visibility for world badges and bars (S-0409, S-0516).
    fn mod_hud_unit_visible<'a>(&self, w: &'a World, id: ObjectId) -> Option<&'a Object> {
        let obj = gameplay::live_unit(w, id)?;
        if glasnost_sim::transport::riding(w, id).is_some()
            || glasnost_sim::superweapons::warp::phasing(w, id)
        {
            return None;
        }
        if let Some(local) = self.play.local {
            if !shroud::explored(w, local, obj.pos.cell())
                || cloak::hidden_from(w, id, Some(local))
                || matches!(
                    cloak::view::look(w, id, Some(local)),
                    cloak::view::Look::Hidden
                )
                || cloak::appears_disguised(w, id, Some(local))
                || !glasnost_sim::targeting::findable(w, id, Some(local))
            {
                return None;
            }
        } else if let Some(s) = self.observer.sight.as_ref() {
            if !s.visible(w, id)
                || cloak::appears_disguised(w, id, Some(s.house))
                || !glasnost_sim::targeting::findable(w, id, Some(s.house))
            {
                return None;
            }
        } else if !glasnost_sim::targeting::findable(w, id, None) {
            return None;
        }
        Some(obj)
    }

    /// Project visible minimap markers and timed alert pings onto the active radar.
    // nocite: design: #634 deterministic radar overlay projection without altering cached radar bytes
    pub(super) fn build_mod_hud_radar_overlay_with(&self, sight: Option<&Sight>) -> RadarOverlay {
        let w = self.play.world();
        if w.mod_hud.is_none() {
            return RadarOverlay::default();
        }
        let Some(radar) = self.radar.as_ref() else {
            return RadarOverlay::default();
        };
        let (rx, ry, rw, rh) = radar.image_rect();
        if rw <= 0 || rh <= 0 {
            return RadarOverlay::default();
        }
        let clip = Rect::new(rx, ry, rw, rh);
        let mut marks = Vec::new();
        for (_, record) in mod_hud::records(w) {
            if marks.len() >= MAX_RADAR_OVERLAY_MARKS {
                break;
            }
            if !self.mod_hud_scope_visible(record.scope) {
                continue;
            }
            let (cell, icon, color, ping_remaining) = match &record.kind {
                RecordKind::Marker { cell, icon, color } => (*cell, *icon, *color, None),
                RecordKind::Ping {
                    cell,
                    icon,
                    remaining,
                    color,
                } => (*cell, *icon, *color, Some(*remaining)),
                _ => continue,
            };
            if !w.cells.usable(cell) || !self.mod_hud_cell_visible(w, cell, sight) {
                continue;
            }
            let Some((x, y)) = radar.marker_pixel(Pos::centre(cell, 0)) else {
                continue;
            };
            marks.push(RadarMark {
                at: Point::new(x, y),
                icon,
                color,
                ping_remaining,
            });
        }
        RadarOverlay { clip, marks }
    }

    /// Draw world-space rings, unit badges, and secondary unit bars from
    /// canonical [`World`] state, clipped strictly to the map viewport and
    /// local playable area.
    // nocite: design: #634 world-space rings, unit badges, and secondary bars
    pub(super) fn draw_mod_hud_world(
        &self,
        d: &mut DrawList,
        map_rect: Rect,
        origin: (i32, i32),
        grid: Grid,
    ) {
        let w = self.play.world();
        if w.mod_hud.is_none() || map_rect.is_empty() {
            return;
        }
        let f = self.loaded.map.footprint;
        let (lx, ly, lw, lh) = local_area_rect(f.width, f.local);
        let local_raster = Rect::new(lx - origin.0, ly - origin.1, lw, lh).intersect(&grid.raster);
        let clip = grid.crop(local_raster).intersect(&map_rect);
        if clip.is_empty() {
            return;
        }

        let sight = self.observer.sight.as_ref();
        let mut rings_drawn = 0usize;
        let mut attachments_total = 0usize;
        let mut by_unit: BTreeMap<ObjectId, Vec<&RecordKind>> = BTreeMap::new();

        for (_, record) in mod_hud::records(w) {
            if !self.mod_hud_scope_visible(record.scope) {
                continue;
            }
            match &record.kind {
                RecordKind::Ring {
                    cell,
                    radius,
                    color,
                    progress,
                } => {
                    if rings_drawn >= MAX_WORLD_RINGS {
                        continue;
                    }
                    if !w.cells.usable(*cell) || !self.mod_hud_cell_visible(w, *cell, sight) {
                        continue;
                    }
                    rings_drawn += 1;
                    self.draw_world_ring(
                        d, w, clip, origin, grid, sight, *cell, *radius, *color, *progress,
                    );
                }
                RecordKind::Badge { unit, .. } | RecordKind::Bar { unit, .. } => {
                    if attachments_total >= MAX_WORLD_ATTACHMENTS {
                        continue;
                    }
                    if self.mod_hud_unit_visible(w, *unit).is_some() {
                        attachments_total += 1;
                        by_unit.entry(*unit).or_default().push(&record.kind);
                    }
                }
                _ => {}
            }
        }

        let mut scratch = DrawList::new();
        for (id, items) in by_unit {
            let Some(_obj) = self.mod_hud_unit_visible(w, id) else {
                continue;
            };
            let p = w.reference_point(id);
            let (qx, qy) = project_lifted(p.x, p.y, p.z);
            let (cx, cy) = grid.screen(qx - origin.0, qy - 8 - origin.1);
            let (_, hh) = grid.screen(0, 14);
            let mut top_y = cy - hh.max(8) - 4;

            let shown = items.len().min(MAX_STACK_PER_UNIT);
            for item in items.iter().take(shown) {
                match item {
                    RecordKind::Badge {
                        icon, pips, color, ..
                    } => {
                        let ink = glasnost_ui::mod_hud::token_rgba(*color);
                        let icon_s = 10;
                        let pip_count = pips.map_or(0, i32::from);
                        let pip_w = if pip_count > 0 { pip_count * 4 + 2 } else { 0 };
                        let pill_w = 2 + icon_s + pip_w + 2;
                        let pill_h = 12;
                        let pill = Rect::new(cx - pill_w / 2, top_y - pill_h, pill_w, pill_h);
                        top_y = pill.y - 2;

                        if pill.intersect(&clip).is_empty() {
                            continue;
                        }
                        d.fill(pill.inset(-1).intersect(&clip), colour::OUTLINE);
                        d.fill(pill.intersect(&clip), colour::BACKDROP);

                        scratch.prims.clear();
                        let icon_r = Rect::new(pill.x + 2, pill.y + 1, icon_s, icon_s);
                        glasnost_ui::mod_hud::draw_icon(&mut scratch, icon_r, *icon, ink);
                        for prim in &scratch.prims {
                            if let Prim::Fill { rect, rgba } = *prim {
                                d.fill(rect.intersect(&clip), rgba);
                            }
                        }
                        if pip_count > 0 {
                            let start_x = icon_r.right() + 2;
                            let py = pill.y + (pill_h - 4) / 2;
                            for k in 0..pip_count {
                                let pr = Rect::new(start_x + k * 4, py, 3, 4);
                                d.fill(pr.intersect(&clip), ink);
                            }
                        }
                    }
                    RecordKind::Bar {
                        value, cap, color, ..
                    } => {
                        let ink = glasnost_ui::mod_hud::token_rgba(*color);
                        let bar_w = 30;
                        let bar_h = 6;
                        let outer = Rect::new(cx - bar_w / 2, top_y - bar_h, bar_w, bar_h);
                        top_y = outer.y - 2;

                        if outer.intersect(&clip).is_empty() {
                            continue;
                        }
                        d.fill(outer.intersect(&clip), colour::OUTLINE);
                        let track = outer.inset(1);
                        d.fill(track.intersect(&clip), colour::BACKDROP);
                        let fill_w = if *cap == 0 {
                            0
                        } else {
                            ((u64::from(track.w.max(0) as u32) * u64::from((*value).min(*cap)))
                                / u64::from(*cap)) as i32
                        };
                        if fill_w > 0 {
                            let filled = Rect::new(track.x, track.y, fill_w, track.h);
                            d.fill(filled.intersect(&clip), ink);
                        }
                    }
                    _ => {}
                }
            }

            if items.len() > MAX_STACK_PER_UNIT {
                let extra = items.len() - MAX_STACK_PER_UNIT;
                let tag = format!("+{extra}");
                let tag_w = (glasnost_ui::font::text_width(&tag) + 6).max(18);
                let tag_h = 11;
                let pill = Rect::new(cx - tag_w / 2, top_y - tag_h, tag_w, tag_h);
                if !pill.intersect(&clip).is_empty() {
                    d.fill(pill.inset(-1).intersect(&clip), colour::OUTLINE);
                    d.fill(pill.intersect(&clip), colour::BACKDROP);
                    if clip.contains(pill.centre()) {
                        d.text_outlined(
                            pill.x + 3,
                            pill.y + 2,
                            tag,
                            colour::ACCENT,
                            pill.intersect(&clip),
                        );
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_world_ring(
        &self,
        d: &mut DrawList,
        w: &World,
        clip: Rect,
        origin: (i32, i32),
        grid: Grid,
        sight: Option<&Sight>,
        cell: CellXY,
        radius: u8,
        color: mod_hud::ColorToken,
        progress: Option<u8>,
    ) {
        // spec: S-0307 claim 1 (256 leptons per cell), S-0101 F1
        let cx = i64::from(cell.x) * 256 + 128;
        let cy = i64::from(cell.y) * 256 + 128;
        let rad = f64::from(radius) * 256.0;
        let dots = (usize::from(radius) * 12).clamp(24, MAX_RING_DOTS);
        let base = glasnost_ui::mod_hud::token_rgba(color);
        let dim = [base[0] / 2, base[1] / 2, base[2] / 2, 170];

        for i in 0..dots {
            // Clockwise starting at 12 o'clock on screen.
            let theta = std::f64::consts::TAU * (i as f64) / (dots as f64);
            let u = theta.sin();
            let v = -theta.cos();
            let dx = (u + v) * std::f64::consts::FRAC_1_SQRT_2 * rad;
            let dy = (v - u) * std::f64::consts::FRAC_1_SQRT_2 * rad;
            let lx = cx + dx.round() as i64;
            let ly = cy + dy.round() as i64;
            let sc = CellXY::new(lx.div_euclid(256) as i32, ly.div_euclid(256) as i32);

            // Skip unusable or uncleared samples BEFORE sampling terrain level.
            if !w.cells.usable(sc) || !self.mod_hud_cell_visible(w, sc, sight) {
                continue;
            }
            let level = w.cells.cell(sc).map_or(0, |c| i32::from(c.level));
            let (qx, qy) = project_lifted(lx as i32, ly as i32, 0);
            let (sx, sy) = grid.screen(qx - origin.0, qy - TERRAIN_LIFT * level - origin.1);
            if !clip.contains(Point::new(sx, sy)) {
                continue;
            }
            let ink = match progress {
                Some(pct) => {
                    if i * 100 < usize::from(pct) * dots {
                        base
                    } else {
                        dim
                    }
                }
                None => base,
            };
            d.fill(
                Rect::new(sx - 2, sy - 2, 4, 4).intersect(&clip),
                colour::OUTLINE,
            );
            d.fill(Rect::new(sx - 1, sy - 1, 2, 2).intersect(&clip), ink);
        }
    }
}
