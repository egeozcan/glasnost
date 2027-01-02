//! design: watch mode. The player being inspected is a camera subject,
//! never a local player. This state belongs to this one client session.

use std::cell::RefCell;

use super::activity::{Activity, Cue};
use super::{
    DrawList, EdgeScroll, HouseId, HudHit, Modifiers, ObjectId, PauseHit, Point, Session, SimKind,
    TypeRef, colour, project_lifted, victory,
};
use crate::mapview::watch::Sight;
use glasnost_sim::world::{HouseRole, Pos, World};
use glasnost_ui::watch::{self, Action, Vision};

/// Opening Options can put Leave directly beneath a held finger.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Press {
    Game(HudHit),
    Options(PauseHit),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct WatchCacheKey {
    pub tick: i32,
    pub ticks_run: i32,
    pub house: Option<HouseId>,
    pub vision: Vision,
    pub sight_rev: u64,
    pub world_rev: u64,
    pub strings_rev: u64,
    pub radar_present: bool,
    pub marker: Option<Point>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SelectedKey {
    pub id: ObjectId,
    pub visible: bool,
    pub health: i32,
    pub strength: i32,
    pub owner: Option<HouseId>,
    pub kind: SimKind,
    pub type_index: u32,
    pub strings_rev: u64,
}

pub(super) struct WatchCache {
    pub key: WatchCacheKey,
    pub selected_key: Option<SelectedKey>,
    pub model: watch::WatchModel,
}

/// One active perspective per world revision. An immutable inspection or
/// radar read can need this before the next frame installs it in Live.
struct CachedSight {
    world_rev: u64,
    rev: u64,
    sight: Sight,
}

#[derive(Default)]
pub(super) struct Observer {
    pub house: Option<HouseId>,
    pub vision: Vision,
    pub following: bool,
    pub activity: Activity,
    /// The snapshot installed in the live drawing.
    pub sight: Option<Sight>,
    pub sight_rev: u64,
    /// The local viewer installed in Live, including outside a profile.
    live_local: Option<HouseId>,
    /// Last world checked for a profile's eligibility. All vision has
    /// no sight bitmap, but the watched player can still be defeated.
    profile_world_rev: u64,
    /// Outer None means no pending resource edit. Inner None means the
    /// session had no Live before the edit.
    pub(super) live_before_edit: Option<Option<u64>>,
    sight_cache: RefCell<Option<CachedSight>>,
    // A defeat, resize or production update can replace a control before
    // the pointer comes up. A release must still be over the same action.
    pub pressed: Option<Press>,
    pub touched: Option<Press>,
    // Pressing a number with the pointer resting on the edge should
    // actually follow the player. A fresh pointer movement takes over.
    pub parked: Option<Point>,
    pub(super) page: usize,
    /// Cached simulation-derived watch model; cheap view fields (`zoom`,
    /// `view_box`, `following`, `page`) refresh in O(1) between ticks.
    pub(super) watch_cache: RefCell<Option<WatchCache>>,
}

impl Observer {
    pub(super) fn new(live_local: Option<HouseId>) -> Self {
        Self {
            live_local,
            ..Self::default()
        }
    }
}

fn home(w: &World, house: HouseId) -> Option<Pos> {
    let own = w.objects.values().filter(|o| {
        o.owner == Some(house) && o.on_map && o.health > 0 && o.kind != SimKind::Terrain
    });
    let at = own.min_by_key(|o| {
        if glasnost_ai::scripted::is_yard(w, o) {
            0
        } else if o.kind == SimKind::Building {
            1
        } else if glasnost_ai::scripted::deploys_into_yard(w, o.kind, o.type_index) {
            2
        } else {
            3
        }
    })?;
    Some(w.reference_point(at.id))
}

fn active(w: &World, h: HouseId) -> bool {
    // spec: S-0414 claims 5 and 7. Check the same player slot as
    // watch::players without scanning the roster on each world edit.
    w.houses.get(usize::from(h.0)).is_some_and(|p| {
        p.role == HouseRole::Player
            && !p.removed
            && !p.econ.setup.observer
            && !p.econ.result.defeated
    })
}

impl Session {
    pub(super) fn watch_press_target(&self, p: Point, mods: Modifiers) -> Option<Press> {
        if !self.focused {
            return None;
        }
        if self.paused {
            return self.pause_targets.hit(self.ui.to_ui(p)).map(Press::Options);
        }
        if self.choice_modal_open() {
            return None;
        }
        self.hud_at(p)
            .filter(|h| {
                !matches!(h, HudHit::Watch(_))
                    || (mods == Modifiers::default() && self.mods == Modifiers::default())
            })
            .map(Press::Game)
    }

    /// The gesture recogniser synthesises both mouse events at finger-up.
    /// Remember the actual contact so a replaced button cannot be tapped.
    pub(crate) fn start_watch_touch(&mut self, p: Point, mods: Modifiers) {
        self.observer.touched = self.watch_press_target(p, mods);
    }

    /// Clear any held Watch touch target (e.g. while the choice modal is open).
    pub(crate) fn clear_watch_touch(&mut self) {
        self.observer.touched = None;
    }

    /// A profile change cancels a held drag as well as a tap. Otherwise
    /// the next movement of the old finger would interrupt Follow.
    pub(crate) fn watch_drag_active(&self) -> bool {
        !self.choice_modal_open() && self.observer.touched == Some(Press::Game(HudHit::Map))
    }

    pub(crate) fn watch_tap_matches(&mut self, p: Point, mods: Modifiers) -> bool {
        self.observer
            .touched
            .take()
            .is_some_and(|target| self.watch_press_target(p, mods) == Some(target))
    }

    pub(crate) fn watch_number(&mut self, n: usize) {
        if n == 0 {
            self.watch_action(Action::Overview, None);
        } else {
            let h = watch::players(&self.play.game.world).nth(n - 1);
            if let Some(h) = h {
                self.watch_action(Action::Profile(h), None);
            }
        }
    }

    pub(crate) fn watch_action(&mut self, action: Action, anchor: Option<Point>) {
        if !self.play.watching()
            || self.network
            || !self.focused
            || self.paused
            || self.press.is_some()
        {
            return;
        }
        let current = self.observer.house;
        let w = &self.play.game.world;
        match action {
            Action::ZoomIn | Action::ZoomOut | Action::ResetZoom => {
                self.change_zoom(action, anchor)
            }
            Action::Profile(h) if active(w, h) => self.open_profile(h),
            Action::Overview if current.is_some() => {
                self.close_profile();
                self.change_viewer();
            }
            Action::Cycle(forward) => {
                let live: Vec<_> = watch::players(w)
                    .filter(|&h| !victory::defeated(w, h))
                    .collect();
                if let Some(i) = live.iter().position(|&p| Some(p) == current) {
                    let offset = if forward { 1 } else { live.len() - 1 };
                    self.open_profile(live[(i + offset) % live.len()]);
                }
            }
            Action::Vision(v) if current.is_some() && self.observer.vision != v => {
                self.observer.vision = v;
                self.change_viewer();
                self.track_order(false);
            }
            Action::Follow if current.is_some() => {
                if self.observer.following {
                    self.release_camera();
                } else {
                    self.follow_orders();
                }
            }
            Action::Home => {
                if let Some(h) = current {
                    let at = home(w, h);
                    self.release_camera();
                    if let Some(p) = at {
                        self.set_centre(project_lifted(p.x, p.y, p.z));
                    }
                }
            }
            Action::NextPage(pages) if current.is_some() && pages > 1 => {
                self.observer.page = (self.observer.page.min(pages - 1) + 1) % pages;
            }
            _ => {}
        }
    }

    fn open_profile(&mut self, h: HouseId) {
        if self.observer.house.is_none() {
            self.hud_focus.at = Some(HudHit::Watch(Action::Overview));
        }
        self.observer.house = Some(h);
        self.observer.page = 0;
        self.change_viewer();
        self.follow_orders();
    }

    fn close_profile(&mut self) {
        self.hud_focus.at = self
            .observer
            .house
            .map(|h| HudHit::Watch(Action::Profile(h)));
        self.observer.house = None;
        self.observer.vision = Vision::Player;
        self.release_camera();
    }

    pub(super) fn clear_inspection(&mut self) {
        // A defeat can reveal an object or replace a control under a
        // held button. Finish neither a click nor a tap across viewers.
        self.abandon_press();
        self.play.clear_selection();
        self.hover = None;
        self.hover_mark = None;
        self.lookup_image = None;
        self.name_tip.off();
        self.forget_picks();
    }

    fn change_viewer(&mut self) {
        self.clear_inspection();
        self.refresh_sight();
        self.redraw_watch();
        self.radar_changes += 1;
    }

    /// A public game edit can remove the subject before the next frame
    /// closes its profile and clears the held controls.
    pub(super) fn active_watch_house(&self) -> Option<HouseId> {
        self.observer
            .house
            .filter(|&h| self.play.watching() && active(self.play.world(), h))
    }

    /// spec: S-0409 claims 2, 8 and 15. Active coverage is a bitmap of
    /// applied sight and satellite coverage. Even within a tick, a world
    /// edit can change it. Sight clones share the bitmap with Live.
    pub(super) fn watch_sight(&self) -> (u64, Option<Sight>) {
        let Some(house) = self
            .active_watch_house()
            .filter(|_| self.observer.vision != Vision::All)
        else {
            return (0, None);
        };
        let fog = self.observer.vision == Vision::Fog;
        let world_rev = self.play.game.revision();
        let mut slot = self.observer.sight_cache.borrow_mut();
        if slot.as_ref().is_none_or(|s| {
            s.world_rev != world_rev || s.sight.house != house || s.sight.fog() != fog
        }) {
            *slot = Some(CachedSight {
                world_rev,
                rev: super::next_stamp(),
                sight: Sight::new(self.play.world(), house, fog),
            });
        }
        let current = slot.as_ref().expect("watch sight populated");
        (current.rev, Some(current.sight.clone()))
    }

    /// A frame or pick must use the same filtering for drawn bodies and
    /// pointer candidates. A full redraw also settles a deferred frame.
    pub(super) fn sync_watch_sight(&mut self) {
        if self.refresh_viewer() {
            self.redraw_watch();
        }
    }

    /// Ticks and catch-up already redraw the scene. Install any changed
    /// viewpoint first, without another draw or a second sight lookup.
    pub(super) fn refresh_viewer(&mut self) -> bool {
        let edit = self.observer.live_before_edit.take();
        let replaced = edit
            .is_some_and(|before| before != self.loaded.live.as_ref().map(super::Live::body_stamp));
        let rev = self.play.game.revision();
        let profile_changed = self.play.watching()
            && self.observer.house.is_some()
            && self.observer.profile_world_rev != rev
            && (self.observer.vision != Vision::All || self.active_watch_house().is_none());
        if replaced || self.observer.live_local != self.play.local || profile_changed {
            self.refresh_sight();
            return true;
        }
        self.observer.profile_world_rev = rev;
        if edit.is_some() {
            // set_viewer alone leaves the bodies and their stamp intact.
            // Restore the viewer for future drawing without rebuilding
            // the scene for unrelated edits such as a new string table.
            self.install_viewer();
        }
        false
    }

    fn redraw_watch(&mut self) {
        self.frame_owed = false;
        self.with_live_redraw(|live, inputs, scene| live.redraw(inputs, scene));
    }

    /// Before another frame is drawn, including a tick with a deferred
    /// draw. Losing sight invalidates even a stationary pointer's marks.
    pub(super) fn refresh_sight(&mut self) {
        // A profile action can also force this installation before the
        // next frame checks for a replacement.
        self.observer.live_before_edit = None;
        if self.play.watching() && self.observer.house != self.active_watch_house() {
            self.close_profile();
            self.clear_inspection();
        }
        let (sight_rev, sight) = self.watch_sight();
        let w = &self.play.game.world;
        if let Some(s) = &sight {
            self.play.selection.retain(|&id| s.inspect(w, id));
            if self
                .hover
                .and_then(|(_, id)| id)
                .is_some_and(|id| !s.inspect(w, id))
            {
                self.hover = None;
                self.hover_mark = None;
                self.name_tip.off();
                self.lookup_image = None;
                self.press_image = None;
            }
        }
        self.observer.live_local = self.play.local;
        self.observer.profile_world_rev = self.play.game.revision();
        self.observer.sight = sight;
        self.observer.sight_rev = sight_rev;
        self.install_viewer();
        if let Some(live) = &mut self.resources.loaded.live {
            live.set_marks(&self.play.selection, self.hover_mark);
        }
    }

    fn install_viewer(&mut self) {
        if let Some(live) = &mut self.resources.loaded.live {
            if let Some(local) = self.play.local {
                // spec: S-0513 claim 33. A public redraw can renew the
                // body stamp without changing the source marker's viewer.
                live.set_local_viewer(local);
            } else {
                live.set_watch_sight(self.observer.sight.clone());
            }
        }
    }

    fn follow_orders(&mut self) {
        self.edge = EdgeScroll::default();
        self.observer.following = true;
        self.observer.parked = self.pointer;
        self.track_order(true);
    }

    pub(super) fn release_camera(&mut self) {
        self.observer.following = false;
        self.observer.parked = None;
    }

    fn cue(&self) -> Option<Cue> {
        self.observer.activity.current(self.active_watch_house()?)
    }

    fn marker_position(&self) -> Option<Pos> {
        let c = self.cue()?;
        (c.cell_order
            || self
                .watch_sight()
                .1
                .as_ref()
                .is_none_or(|s| s.clear(self.play.world(), c.where_to.cell())))
        .then_some(c.where_to)
    }

    pub(super) fn track_order(&mut self, jump: bool) {
        if !self.observer.following {
            return;
        }
        let Some(h) = self.active_watch_house() else {
            return;
        };
        let w = &self.play.game.world;
        let p = if let Some(c) = self.cue() {
            if self
                .watch_sight()
                .1
                .as_ref()
                .is_none_or(|s| s.clear(w, c.where_to.cell()))
            {
                Some(c.where_to)
            } else {
                c.actor
                    .and_then(|id| w.obj(id))
                    .filter(|o| o.on_map && o.owner == Some(h))
                    .map(|o| w.reference_point(o.id))
            }
        } else {
            None
        };
        let Some(p) = p.or_else(|| jump.then(|| home(w, h)).flatten()) else {
            return;
        };
        let at = project_lifted(p.x, p.y, p.z);
        let size = self.view_size();
        // Keep a shot while the destination is in its middle half.
        if jump
            || (at.0 - self.centre.0).abs() > size.0 / 4
            || (at.1 - self.centre.1).abs() > size.1 / 4
        {
            self.set_centre(at);
        }
    }

    pub(super) fn watch_name(&self, t: TypeRef) -> String {
        // spec: S-0004 claim 17 (resolved type name where present)
        self.cached_watch_name_ready(t)
    }

    pub(super) fn watch_marker(&self) -> Option<Point> {
        self.marker_position()
            .and_then(|pos| self.radar.as_ref()?.marker_pixel(pos))
            .map(|(x, y)| Point::new(x, y))
    }

    pub(super) fn watch_profile(
        &self,
        house: HouseId,
        units: Vec<(TypeRef, i32)>,
        marker: Option<Point>,
    ) -> watch::Profile {
        watch::Profile {
            house,
            following: self.observer.following,
            vision: self.observer.vision,
            marker,
            units: units
                .into_iter()
                .map(|(t, n)| (self.watch_name(t), n))
                .collect(),
            page: self.observer.page,
            lines: watch::production_lines(&self.play.game.world, house, |t| self.watch_name(t)),
        }
    }

    /// Short corners around the issued position, clear of the object
    /// itself. The marker stays legible at every map zoom.
    pub(super) fn draw_order(&self, d: &mut DrawList) {
        let Some(p) = self.marker_position() else {
            return;
        };
        let Some(h) = self.observer.house else { return };
        let (x, y) = project_lifted(p.x, p.y, p.z);
        let v = self.view();
        let (x, y) = self.map_grid().screen(x - v.origin.0, y - v.origin.1);
        let m = self.map_rect();
        if !m.contains(Point::new(x, y)) {
            return;
        }
        let [r, g, b] = self
            .house_colours
            .get(usize::from(h.0))
            .copied()
            .unwrap_or([255; 3]);
        for (dx, dy) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            let at = |i, j| (x + dx * i + dy * j, y + dy * i + dx * j);
            for k in -1..=1 {
                d.line(at(9, k), at(17, k), colour::OUTLINE);
            }
            d.line(at(10, 0), at(15, 0), [r, g, b, 255]);
            d.line(at(10, 0), at(11, 0), colour::TEXT);
        }
    }
}
