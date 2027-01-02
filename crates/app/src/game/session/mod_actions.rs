//! Local gestures for mod actions. Only Play::issue crosses into the order
//! stream (spec: S-0213). No ownership, currency or cooldown is predicted.
//! nocite: design (#632). One request may be travelling through lockstep.

use glasnost_rules::mod_actions::TargetKind;
use glasnost_sim::mod_actions::{self, ModTarget};
use glasnost_sim::orders::Order;
use glasnost_ui::mod_actions::{Binding, Control, Panel};

use super::{
    Button, CellXY, HouseId, HudHit, ObjectId, Offer, Point, Rect, Session, Tool, cursor,
    next_stamp,
};

#[derive(Default)]
pub(super) struct Actions {
    pub(super) panel: Panel,
    pub(super) press: Option<ActionPress>,
    // The full order, including source and target. Even another local order
    // with the same catalogue index must not clear this one.
    pending: Option<(HouseId, Order)>,
    selection: Vec<ObjectId>,
    stamp: u64,
    drawn: u64,
    drawn_bindings: Vec<Binding>,
    pub(super) focused: bool,
}

impl Actions {
    pub(super) fn pending(&self) -> Option<Binding> {
        match &self.pending {
            Some((
                _,
                Order::ModAction {
                    action_id, source, ..
                },
            )) => Some(Binding {
                id: *action_id,
                source: *source,
            }),
            _ => None,
        }
    }

    pub(super) fn drawn(&mut self, bindings: Vec<Binding>) {
        self.drawn_bindings = bindings;
        self.drawn = self.stamp;
    }

    pub(super) fn changed(&mut self) {
        self.stamp = next_stamp();
    }
}

/// Shared by real mouse presses and the touch recognizer's delayed tap.
/// Include geometry and the session stamp even for a global action.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::game) struct ActionPress {
    stamp: u64,
    hit: Hit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Control(Control, Rect),
    Map(Binding, Option<ModTarget>),
}

impl Session {
    pub(super) fn action_house(&self) -> Option<HouseId> {
        let h = self.play.local?;
        (self.orders_live
            && (!self.network || self.play.outbox.is_some())
            && !self.paused
            && self.focused
            && !self.resigned
            && !self.play.replaying
            && self.play.running()
            && !self.order_block_hides_controls()
            && mod_actions::active_for(self.play.world(), h))
        .then_some(h)
    }

    pub(in crate::game) fn reset_actions(&mut self) {
        if let Some(out) = &mut self.play.outbox {
            out.retain(|o| !matches!(o, Order::ModAction { .. }));
        }
        self.abandon_press();
        self.actions = Actions::default();
        self.actions.changed();
        self.upgrade_panel = Default::default();
        self.reset_mod_hud();
        // A replaced catalogue can reuse all the same compact indices.
        self.targets
            .list
            .retain(|(_, h)| !matches!(h, HudHit::ModAction(_) | HudHit::Upgrade(_)));
        self.targets
            .stops
            .retain(|s| !matches!(s.main, HudHit::ModAction(_) | HudHit::Upgrade(_)));
    }

    pub(in crate::game) fn pending_action(&self) -> Option<&Order> {
        let (house, order) = self.actions.pending.as_ref()?;
        (self.play.local == Some(*house)).then_some(order)
    }

    /// Pending choice submission `(offer_id, action_id)`, if any.
    pub(in crate::game) fn pending_choice(&self) -> Option<(u64, u8)> {
        match self.pending_action()? {
            Order::ModAction {
                action_id,
                source: None,
                target: ModTarget::Choice { offer_id },
            } => Some((*offer_id, *action_id)),
            _ => None,
        }
    }

    pub(in crate::game) fn resolve_action(&mut self, admitted: bool) {
        let Some((house, order)) = self.actions.pending.take() else {
            return;
        };
        // Only one action can reach application per house in this step.
        // Ignore failures from other players or a restored pending queue.
        let refused = self.play.local == Some(house)
            && (!admitted || self.play.world().failed_mod_actions.contains(&house));
        if matches!(
            order,
            Order::ModAction {
                target: ModTarget::Choice { .. },
                ..
            }
        ) {
            self.mod_hud.choice_refused = refused;
            self.mod_hud.changed();
        } else {
            self.actions.panel.refused = refused;
            self.actions.changed();
        }
    }

    pub(in crate::game) fn cancel_action(&mut self) -> bool {
        if self.actions.panel.aiming.take().is_none() {
            return false;
        }
        self.actions.changed();
        true
    }

    pub(super) fn sync_actions(&mut self) {
        if self.play.world().mod_actions.is_none() {
            return;
        }
        if let Some((house, _)) = &self.actions.pending
            && (self.play.local != Some(*house)
                || !self.orders_live
                || (self.network && self.play.outbox.is_none()))
        {
            self.reset_actions();
        }
        if self.actions.stamp == 0 || self.actions.selection != self.play.selection {
            self.actions.selection.clone_from(&self.play.selection);
            self.actions.panel.page = 0;
            self.actions.panel.info = None;
            self.actions.panel.aiming = None;
            self.actions.changed();
        }
        let Some(h) = self.action_house() else {
            if self.actions.panel.open || self.actions.panel.aiming.is_some() {
                self.actions.changed();
            }
            // Network ticks continue behind the menu and without focus.
            self.actions.panel = Panel {
                refused: self.actions.panel.refused && (self.paused || !self.focused),
                ..Default::default()
            };
            self.actions.focused = false;
            return;
        };
        if let Some(b) = self.actions.panel.aiming
            && (self.play.tool != Tool::Select
                || self.play.attack_move_armed
                || self.route.held
                || self.compact.box_select
                || !self.action_ready(h, b))
        {
            self.cancel_action();
        }
        if let Some((b, _)) = self.actions.panel.info
            && Binding::visible(self.play.world(), h, &self.play.selection, b.id) != Some(b)
        {
            self.actions.panel.info = None;
            self.actions.changed();
        }
    }

    fn action_ready(&self, h: HouseId, b: Binding) -> bool {
        let w = self.play.world();
        self.actions.pending.is_none()
            && Binding::visible(w, h, &self.play.selection, b.id) == Some(b)
            && mod_actions::status(w, h, b.id, b.source).reason.is_none()
    }

    /// Shared entry point for controls referring to declared stable IDs.
    /// Untargeted and self actions submit here, others wait for the map.
    pub(in crate::game) fn submit_or_arm_action(&mut self, id: &str, source: Option<ObjectId>) {
        let Some(h) = self.action_house() else { return };
        let w = self.play.world();
        let Some(index) = mod_actions::lookup(w, id) else {
            return;
        };
        let b = Binding { id: index, source };
        if self.route.held || !self.action_ready(h, b) {
            return;
        }
        let Some(a) = mod_actions::definitions(w).and_then(|d| d.actions.get(index as usize))
        else {
            return;
        };
        let target = a.target;
        self.cancel_action();
        self.actions.panel.refused = false;
        match target {
            TargetKind::None => self.submit_action(h, b, ModTarget::None),
            TargetKind::SelfActor => self.submit_action(h, b, ModTarget::SelfActor),
            TargetKind::Cell | TargetKind::Unit => {
                self.play.tool = Tool::Select;
                self.play.attack_move_armed = false;
                self.disarm_box_select();
                self.aim = None;
                self.actions.selection.clone_from(&self.play.selection);
                self.actions.panel = Panel {
                    aiming: Some(b),
                    ..Default::default()
                };
                self.actions.changed();
            }
        }
    }

    fn activate_action(&mut self, b: Binding) {
        if let Some(id) = mod_actions::definitions(self.play.world())
            .and_then(|d| d.actions.get(b.id as usize))
            .map(|a| a.id.clone())
        {
            self.submit_or_arm_action(&id, b.source);
        }
    }

    /// Submit a choice card option by compact action index through the shared
    /// `Order::ModAction` lockstep sink (#634).
    pub(in crate::game) fn submit_choice_action(&mut self, offer_id: u64, action_id: u8) {
        let Some(h) = self.action_house() else { return };
        let w = self.play.world();
        if self.route.held
            || self.actions.pending.is_some()
            || mod_actions::choice_status(w, h, action_id, offer_id)
                .reason
                .is_some()
        {
            return;
        }
        self.cancel_action();
        self.play.tool = Tool::Select;
        self.play.attack_move_armed = false;
        self.drag = None;
        self.disarm_box_select();
        self.aim = None;
        self.mod_hud.choice_refused = false;
        self.submit_action(
            h,
            Binding {
                id: action_id,
                source: None,
            },
            ModTarget::Choice { offer_id },
        );
    }

    /// Submit a choice card option by declared stable action ID (#634).
    #[allow(dead_code)]
    pub(in crate::game) fn submit_choice_action_by_id(&mut self, offer_id: u64, id: &str) {
        let Some(index) = mod_actions::lookup(self.play.world(), id) else {
            return;
        };
        self.submit_choice_action(offer_id, index);
    }

    fn submit_action(&mut self, h: HouseId, b: Binding, target: ModTarget) {
        // Only the simulation may check occupant and movement reservations.
        // A plausible click always travels through the same local/net sink.
        let is_choice = matches!(target, ModTarget::Choice { .. });
        if !mod_actions::preview(self.play.world(), h, b.id, b.source, target) {
            if is_choice {
                self.mod_hud.choice_refused = true;
                self.mod_hud.changed();
            } else {
                self.actions.panel.refused = true;
            }
            return;
        }
        let order = mod_actions::order(b.id, b.source, target);
        let given = self.play.issue(vec![order.clone()]) != 0;
        if is_choice {
            self.mod_hud.choice_refused = !given;
            if given {
                self.actions.pending = Some((h, order));
            }
            self.mod_hud.changed();
        } else {
            self.actions.panel.refused = !given;
            if given {
                self.actions.pending = Some((h, order));
            }
            self.actions.changed();
        }
    }

    // spec: S-0214 claim 35, S-0409 Terms, S-0516 claim 26. The object
    // comes from the same viewer-filtered pick as an ordinary click.
    fn action_target(
        &self,
        b: Binding,
        cell: CellXY,
        object: Option<ObjectId>,
    ) -> Option<ModTarget> {
        let def = mod_actions::definitions(self.play.world())?
            .actions
            .get(b.id as usize)?;
        match def.target {
            TargetKind::Cell => Some(ModTarget::Cell(cell)),
            TargetKind::Unit => object.map(ModTarget::Unit),
            _ => None,
        }
    }

    pub(super) fn action_offer(&self, cell: CellXY, object: Option<ObjectId>) -> Option<Offer> {
        let b = self.actions.panel.aiming?;
        let valid = self.action_house().is_some_and(|h| {
            self.actions.selection == self.play.selection
                && self.action_ready(h, b)
                && self.action_target(b, cell, object).is_some_and(|target| {
                    mod_actions::preview(self.play.world(), h, b.id, b.source, target)
                })
        });
        // Reuse a pair of existing aim cursors (spec: S-0214 table CS).
        Some(Offer::Aim(if valid {
            cursor::Aim::ForceShield
        } else {
            cursor::Aim::NoForceShield
        }))
    }

    pub(super) fn action_control(&self, p: Point) -> Option<Control> {
        if self.paused || self.play.world().mod_actions.is_none() {
            return None;
        }
        match self.hud_at(p) {
            Some(HudHit::ModAction(control)) => Some(control),
            _ => None,
        }
    }

    pub(in crate::game) fn action_press_at(&mut self, p: Point) -> Option<ActionPress> {
        let hit = if let Some(control) = self.action_control(p) {
            let point = self.ui.to_ui(p);
            let &(rect, _) = self
                .targets
                .list
                .iter()
                .rev()
                .find(|(r, _)| r.contains(point))?;
            Hit::Control(control, rect)
        } else {
            let b = self.actions.panel.aiming?;
            if !self.on_map(p) {
                return None;
            }
            let (cell, object) = self.under(p);
            Hit::Map(b, self.action_target(b, cell, object))
        };
        Some(ActionPress {
            stamp: self.actions.stamp,
            hit,
        })
    }

    pub(super) fn release_action(
        &mut self,
        start: Point,
        p: Point,
        b: Button,
        outside: bool,
        scrolling: bool,
    ) -> bool {
        let original = self.actions.press.take();
        if original.is_none()
            && self.action_control(start).is_none()
            && self.action_control(p).is_none()
            && !(self.actions.panel.aiming.is_some() && self.on_map(start))
        {
            return false;
        }
        self.sync_actions();
        if outside || scrolling {
            return true;
        }
        if b == Button::Right {
            // spec: S-0214 claim 28. Cancelling leaves the selection alone.
            self.cancel_action();
            return true;
        }
        if let Some(press) = original
            && self.action_press_at(start) == original
            && self.action_press_at(p) == original
            && self.actions.selection == self.play.selection
        {
            match press.hit {
                Hit::Control(control, _) => self.action_hit(control),
                Hit::Map(binding, target) => {
                    self.cancel_action();
                    if let Some(h) = self.action_house()
                        && self.action_ready(h, binding)
                    {
                        if let Some(target) = target {
                            self.submit_action(h, binding, target);
                        } else {
                            self.actions.panel.refused = true;
                        }
                    }
                }
            }
        }
        true
    }

    pub(super) fn action_hit(&mut self, control: Control) {
        if self.actions.stamp != self.actions.drawn
            || self.action_house().is_none()
            || self.actions.selection != self.play.selection
        {
            return;
        }
        let panel = &mut self.actions.panel;
        if control == Control::Panel {
            return;
        }
        panel.refused = false;
        match control {
            Control::Cancel => {
                panel.aiming = None;
            }
            Control::Toggle => {
                panel.open = !panel.open;
                if panel.open {
                    self.mod_hud.panel.compact_sheet_open = false;
                    self.mod_hud.changed();
                }
            }
            _ if !panel.open => return,
            Control::Back => panel.info = None,
            Control::Info(b) => panel.info = Some((b, 0)),
            Control::Previous(n) | Control::Next(n) => {
                if let Some((_, page)) = &mut panel.info {
                    *page = n;
                } else {
                    panel.page = n;
                }
            }
            Control::Use(b) if panel.info.is_none() => self.activate_action(b),
            Control::Buy(effect) if panel.info.is_none() => self.buy_upgrade(effect),
            _ => return,
        }
        self.actions.focused = self.actions.panel.open;
        self.actions.changed();
    }

    pub(super) fn action_wheel(&mut self, delta: i32) -> bool {
        if delta == 0
            || !self.actions.panel.open
            || !self
                .pointer
                .is_some_and(|p| self.action_control(p).is_some())
        {
            return false;
        }
        let page = self.targets.list.iter().find_map(|(_, hit)| match hit {
            HudHit::ModAction(c @ Control::Previous(_)) if delta > 0 => Some(*c),
            HudHit::ModAction(c @ Control::Next(_)) if delta < 0 => Some(*c),
            _ => None,
        });
        if let Some(control) = page {
            self.action_hit(control);
        }
        true
    }

    pub(in crate::game) fn action_hotkey(&mut self, key: char) -> bool {
        if !self.actions.panel.open
            || self.route.held
            || self.type_select.held
            || glasnost_ui::mod_actions::bounds(&self.targets).is_none()
            || !(self.actions.focused
                || (self.hud_focus.shown
                    && matches!(self.sidebar_focus(), Some(HudHit::ModAction(_)))))
        {
            return false;
        }
        let Some(h) = self.action_house() else {
            return false;
        };
        let w = self.play.world();
        let Some(index) = mod_actions::definitions(w).and_then(|d| {
            d.actions.iter().position(|a| {
                !a.choice_only && a.hotkey.as_deref().is_some_and(|s| s.starts_with(key))
            })
        }) else {
            return false;
        };
        // A group recall or a simulation step can change the actor between
        // frames. Reserve shortcuts from both selections, including in the
        // detail view, so a displayed shortcut never becomes a unit command.
        let id = index as u8;
        let drawn = self
            .actions
            .drawn_bindings
            .iter()
            .find(|b| b.id == id)
            .copied();
        let live = Binding::visible(w, h, &self.play.selection, id);
        if let Some(b) = drawn
            && live == Some(b)
            && self.actions.panel.info.is_none()
            && self.actions.stamp == self.actions.drawn
            && self.actions.selection == self.play.selection
        {
            self.activate_action(b);
        }
        drawn.is_some() || live.is_some()
    }
}
