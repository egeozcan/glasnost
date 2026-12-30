//! Mouse and keyboard dispatch for the command bar. Keep button state
//! derived from play so keyboard orders, focus loss and cancelled tools
//! immediately update the same controls.

use super::{
    Button, DrawList, GroupCommand, HudHit, Modifiers, Point, Rect, Session, Tool, colour, hud,
};
use hud::Command;

impl GroupCommand {
    /// spec: S-0213 claim 22 (digit modifiers). When several are held
    /// Ctrl wins, then Alt, then Shift. The web make-group key and the
    /// right mouse button act as Ctrl.
    pub(in crate::game) fn from_modifiers(mods: Modifiers, make: bool) -> Self {
        if make || mods.force_fire {
            Self::Make
        } else if mods.force_move {
            Self::Centre
        } else if mods.force_select {
            Self::Add
        } else {
            Self::Select
        }
    }
}

impl Session {
    pub(super) fn command_bar(&self) -> hud::CommandBar {
        let pressed = self.press.and_then(|(start, button)| {
            let HudHit::Command(cmd) = self.hud_at(start)? else {
                return None;
            };
            let valid =
                button == Button::Left || matches!(cmd, Command::Group(_) | Command::Beacon);
            (valid && self.hud_at(self.pointer?) == Some(HudHit::Command(cmd))).then_some(cmd)
        });
        hud::CommandBar {
            buttons: self.command_lists[usize::from(self.network)].clone(),
            planning: self.route_held(),
            attack_move: self.play.attack_move_armed,
            beacon: self.play.tool == Tool::Beacon,
            pressed,
            focus: match self.hud_focus.target(&self.targets) {
                Some(HudHit::Command(cmd)) if self.hud_focus.shown => Some(cmd),
                _ => None,
            },
        }
    }

    pub(super) fn command(&mut self, command: Command, button: Button, mods: Modifiers) {
        match command {
            Command::Group(digit) => {
                let cmd = GroupCommand::from_modifiers(mods, button == Button::Right);
                self.group_key(usize::from(digit), cmd);
            }
            Command::Beacon if button == Button::Right => {
                self.play.beacon = None;
                if self.play.tool == Tool::Beacon {
                    self.play.tool = Tool::Select;
                }
            }
            _ if button != Button::Left => {}
            Command::SelectType => self.type_select_tap(),
            Command::Unit(key) => self.key(key),
            // spec: S-0213 claim 16h (turning off the button commits).
            Command::Plan => self.route_key(!self.route_held()),
            Command::AttackMove => self.play.arm_attack_move(),
            Command::Cheer => self.play.cheer(),
            Command::Beacon => {
                self.play.attack_move_armed = false;
                self.play.tool = if self.play.tool == Tool::Beacon {
                    Tool::Select
                } else {
                    Tool::Beacon
                };
            }
        }
    }
}

/// Our local map pin (Q-3491). Clip every stroke to the map even at
/// fractional scales or while scrolling past the marker.
pub(super) fn draw_beacon(d: &mut DrawList, p: Point, clip: Rect) {
    let mut stroke = |x, y, w, h, ink| {
        d.fill(Rect::new(p.x + x, p.y + y, w, h).intersect(&clip), ink);
    };
    stroke(-7, -1, 15, 3, colour::OUTLINE);
    stroke(-5, 0, 11, 1, colour::ACCENT);
    stroke(-2, -24, 5, 24, colour::OUTLINE);
    stroke(-1, -22, 2, 22, colour::TEXT);
    stroke(-7, -30, 15, 14, colour::OUTLINE);
    stroke(-6, -29, 13, 12, colour::ACCENT);
    stroke(-4, -27, 9, 8, colour::BACKDROP);
    stroke(-1, -24, 3, 3, colour::TEXT);
}
