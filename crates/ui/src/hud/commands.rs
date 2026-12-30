//! Desktop command strip. Button placement, symbols and hints are client
//! design. The actions are shared with the keyboard and touch controls.

use std::sync::Arc;

use glasnost_sim::targeting::KeyCommand;

use super::{HudHit, HudModel, Symbol, symbol};
use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{Point, Rect};
use crate::widget::Targets;

pub(super) const HEIGHT: i32 = 32;

/// A button on the command bar. Each target identifies an action, even
/// when an imported interface lists it in a different position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Control group digit (0 denotes the tenth group).
    Group(u8),
    /// Select units of the same type.
    SelectType,
    /// An immediate order to the selection (S-0213 table T2).
    Unit(KeyCommand),
    /// Start planning a route or commit the current route.
    Plan,
    /// Arm one-click attack-move (S-0214 claim 5).
    AttackMove,
    /// Cheer.
    Cheer,
    /// Place a map beacon.
    Beacon,
}

/// Our layout without an imported list. The last button is multiplayer only.
const DEFAULT: &[Command] = &[
    Command::Group(1),
    Command::Group(2),
    Command::SelectType,
    Command::Unit(KeyCommand::Deploy),
    Command::Unit(KeyCommand::Guard),
    Command::Plan,
    Command::AttackMove,
    Command::Unit(KeyCommand::Stop),
    Command::Unit(KeyCommand::Scatter),
    Command::Cheer,
    Command::Beacon,
];

/// Current command strip. The list is shared across frames, while button
/// state can change between ticks without invalidating the build grid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandBar {
    /// The game's command list in file order, if supplied.
    pub buttons: Option<Arc<[Command]>>,
    /// The route control stays lit while the player is editing a route.
    pub planning: bool,
    /// Attack-move is armed for the next battlefield click.
    pub attack_move: bool,
    /// Waiting for the player to place a beacon.
    pub beacon: bool,
    /// Button under a held press, while the pointer remains over it.
    pub pressed: Option<Command>,
    /// Keyboard focus, when visible.
    pub focus: Option<Command>,
}

impl Command {
    fn hint(self, m: &HudModel) -> &'static str {
        match self {
            Self::Group(_) => "Select group  /  Right-click to assign",
            Self::SelectType => "Select matching units",
            Self::Unit(KeyCommand::Deploy) => "Deploy",
            Self::Unit(KeyCommand::Guard) => "Guard area",
            Self::Unit(KeyCommand::Stop) => "Stop",
            Self::Unit(KeyCommand::Scatter) => "Scatter",
            Self::Plan if m.commands.planning => "Send route",
            Self::Plan => "Plan a route",
            Self::AttackMove => "Attack-move",
            Self::Cheer => "Cheer",
            Self::Beacon => "Local beacon  /  Right-click to clear",
        }
    }

    fn active(self, m: &HudModel) -> bool {
        match self {
            Self::Group(g) => m.compact.active_group == Some(g),
            Self::Plan => m.commands.planning,
            Self::AttackMove => m.commands.attack_move,
            Self::Beacon => m.commands.beacon,
            _ => false,
        }
    }
}

/// A recessed strip with bright controls. Its unused span gives the
/// current command hint, including for keyboard-only play.
pub(super) fn draw(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    bar: Rect,
    m: &HudModel,
    hover: Option<Point>,
) {
    if bar.is_empty() {
        return;
    }
    let cmds = &m.commands;
    let buttons = cmds.buttons.as_deref().unwrap_or_else(|| {
        if m.compact.networked {
            DEFAULT
        } else {
            &DEFAULT[..DEFAULT.len() - 1]
        }
    });
    let edge = |y, h| Rect::new(bar.x, bar.y + y, bar.w, h);
    d.fill(bar, [14, 15, 20, 255]);
    d.fill(edge(0, 1), colour::OUTLINE);
    d.fill(edge(1, 1), [143, 149, 161, 255]);
    d.fill(edge(2, 1), colour::EDGE);
    d.fill(edge(3, 5), colour::PANEL);
    d.fill(edge(8, 6), [26, 29, 34, 255]);
    d.fill(edge(bar.h - 2, 1), colour::RAISED);
    for x in [bar.x, bar.right() - 12] {
        let cap = Rect::new(x, bar.y + 2, 12, bar.h - 3);
        d.fill(cap, colour::RAISED);
        d.frame(cap, colour::EDGE);
        d.fill(Rect::new(x + 2, cap.y + 1, 8, 2), colour::ACCENT);
        d.fill(Rect::new(x + 4, cap.centre().y - 2, 4, 4), colour::BACKDROP);
    }
    let step = ((bar.w - 32) / buttons.len().max(1) as i32).min(48);
    let mut x = bar.x + 16;
    let mut over = None;
    for &command in buttons {
        let r = Rect::new(x, bar.y + 4, step - 1, bar.h - 6);
        let hot = hover.is_some_and(|p| r.contains(p));
        if hot {
            over = Some(command);
        }
        let active = command.active(m);
        let pressed = cmds.pressed == Some(command);
        if active || hot || pressed {
            d.fill(
                r,
                if pressed {
                    colour::BACKDROP
                } else {
                    colour::HOT
                },
            );
            d.frame(r, if active { colour::ACCENT } else { colour::EDGE });
        }
        let ink = if hot || active {
            [255, 236, 154, 255]
        } else if matches!(command, Command::Unit(_)) && !m.compact.has_selection {
            colour::DIM
        } else {
            colour::ACCENT
        };
        let face = Rect::new(r.x, r.y + i32::from(pressed), r.w, r.h);
        if let Command::Group(g) = command {
            let at = face.centre();
            let ring = Rect::new(at.x - 10, at.y - 9, 21, 18);
            d.frame(ring, ink);
            d.text_centred_med(ring, &g.to_string(), ink);
            if m.compact.populated_groups & super::group_bit(g) != 0 {
                d.fill(Rect::new(at.x - 4, ring.bottom() + 1, 9, 2), colour::GOOD);
            }
        } else {
            symbol(d, face, &command.icon(), ink);
        }
        t.push(r, HudHit::Command(command));
        x += step;
    }
    let hint = over.or(cmds.focus).map(|c| c.hint(m)).or({
        if cmds.beacon {
            Some("Click to place a beacon")
        } else if cmds.attack_move {
            Some("Choose an attack-move target")
        } else if cmds.planning {
            Some("Planning route")
        } else {
            None
        }
    });
    if let Some(text) = hint {
        let available = bar.right() - 20 - x;
        let width = font::text_width(text) + 10;
        if width <= available {
            d.text_left(
                Rect::new(x + 5, bar.y, available, bar.h),
                text,
                colour::TEXT,
            );
        } else {
            let tip = Rect::new(bar.x + 8, bar.y - 20, width.min(bar.w - 16), 17);
            d.fill(tip, colour::BACKDROP);
            d.frame(tip, colour::EDGE);
            d.text_centred(tip, text, colour::TEXT);
        }
    }
}

impl Command {
    /// Pixel symbols drawn at the same scale as the fallback sidebar art.
    fn icon(self) -> Symbol {
        match self {
            Self::Group(_) => unreachable!("groups show their digit"),
            Self::SelectType => [
                "####....####",
                "#..........#",
                "#..##..##..#",
                "...##..##...",
                "............",
                "...##..##...",
                "...##..##...",
                "............",
                "#..........#",
                "#..........#",
                "####....####",
            ],
            Self::Unit(KeyCommand::Deploy) => [
                "#....##....#",
                "##...##...##",
                "###..##..###",
                ".....##.....",
                "...######...",
                "....####....",
                ".....##.....",
                "............",
                "..########..",
                ".##########.",
                "############",
            ],
            Self::Unit(KeyCommand::Guard) => [
                ".....##.....",
                "..########..",
                ".##########.",
                ".##..##..##.",
                ".##..##..##.",
                "..##.##.##..",
                "..##.##.##..",
                "...######...",
                "....####....",
                ".....##.....",
                "............",
            ],
            Self::Plan => [
                "........####",
                "........#..#",
                ".....####..#",
                "....##..####",
                "...###......",
                "...#.#......",
                "...###......",
                "....#.......",
                "####........",
                "#..#........",
                "####........",
            ],
            Self::AttackMove => [
                "........####",
                ".........###",
                "........####",
                ".....#.##..#",
                "...#.###....",
                "..##.##.....",
                "##...#...##.",
                "..##.##.....",
                "...#.#.#....",
                ".....#......",
                ".....#......",
            ],
            Self::Unit(KeyCommand::Stop) => [
                "...######...",
                "..########..",
                ".##########.",
                ".##########.",
                ".##########.",
                ".##########.",
                ".##########.",
                ".##########.",
                "..########..",
                "...######...",
                "............",
            ],
            Self::Unit(KeyCommand::Scatter) => [
                "####....####",
                "###......###",
                "#.##....##.#",
                "#..##..##..#",
                "............",
                ".....##.....",
                "............",
                "#..##..##..#",
                "#.##....##.#",
                "###......###",
                "####....####",
            ],
            Self::Cheer => [
                "##........##",
                ".##..##..##.",
                "..##.##.##..",
                "...######...",
                "....####....",
                ".....##.....",
                ".....##.....",
                "....####....",
                "...##..##...",
                "..##....##..",
                ".##......##.",
            ],
            Self::Beacon => [
                ".....##.....",
                "...######...",
                "..##....##..",
                ".##..##..##.",
                ".##..##..##.",
                ".##......##.",
                "..##....##..",
                "...######...",
                "....####....",
                ".....##.....",
                ".....##.....",
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::Prim;
    use crate::hud::{Layout, view};
    use crate::modes::Mode;

    fn button(t: &Targets<HudHit>, cmd: Command) -> Rect {
        let r = t.rect_of(&HudHit::Command(cmd)).unwrap();
        assert_eq!(t.hit(r.centre()), Some(HudHit::Command(cmd)));
        r
    }

    // spec: S-0005 claim 16a (list order). Our bar size, symbols and hints.
    #[test]
    fn the_configured_strip_replaces_the_default_and_hints_follow_the_action() {
        let size = (800, 600);
        let mut m = HudModel::default();
        let buttons = [Command::Plan, Command::Group(0), Command::Beacon];
        m.commands.buttons = Some(Arc::from(buttons));
        let (_, t) = view(&m, size, None, None);
        let [plan, group, beacon] = buttons.map(|cmd| button(&t, cmd));
        assert!(plan.right() <= group.x && group.right() <= beacon.x);
        assert!(t.rect_of(&HudHit::Command(Command::SelectType)).is_none());
        let d = view(&m, size, None, Some(plan.centre())).0;
        assert!(d.texts().contains(&"Plan a route"));
        m.commands.planning = true;
        m.commands.focus = Some(Command::Plan);
        let d = view(&m, size, None, None).0;
        assert!(d.texts().contains(&"Send route"));
        assert!(d.prims.contains(&Prim::Frame {
            rect: plan,
            rgba: colour::ACCENT
        }));
        m.commands.pressed = Some(Command::Plan);
        let d = view(&m, size, None, None).0;
        assert!(d.prims.contains(&Prim::Fill {
            rect: plan,
            rgba: colour::BACKDROP
        }));
    }

    #[test]
    fn even_a_full_list_fits_the_minimum_desktop_width() {
        let mut m = HudModel::default();
        let mut all = DEFAULT.to_vec();
        all.extend((3..=9).chain([0]).map(Command::Group));
        m.commands.buttons = Some(Arc::from(all.as_slice()));
        for size in [(640, 280), (640, 480), (1024, 600)] {
            let l = Layout::new(size);
            let (_, t) = view(&m, size, None, None);
            let mut end = 0;
            for &cmd in &all {
                let r = button(&t, cmd);
                assert!(r.x >= end && r.w >= 21);
                assert_eq!(r.intersect(&l.command_bar), r);
                assert!(r.intersect(&l.map).is_empty());
                end = r.right();
                if !matches!(cmd, Command::Group(_)) {
                    for row in cmd.icon() {
                        assert_eq!(row.len(), super::super::SYMBOL.0 as usize);
                        assert!(row.bytes().all(|b| matches!(b, b'#' | b'.')));
                    }
                }
            }
            assert_eq!(
                t.hit(Point::new(l.command_bar.right() - 2, l.command_bar.y + 1)),
                None
            );
            assert_eq!(t.rect_of(&HudHit::Mode(Mode::Power)), None);
        }
    }

    #[test]
    fn compact_views_keep_their_own_dock_and_two_mode_controls() {
        for size in [(360, 720), (700, 260), (830, 360)] {
            let mut m = HudModel::default();
            m.compact.touch_ui = size.1 != 260;
            m.compact.drawer_open = true;
            let l = Layout::for_view(size, &m.buttons, m.compact);
            let (_, t) = view(&m, size, None, None);
            assert!(l.command_bar.is_empty());
            assert!(!t.list.iter().any(|(_, h)| matches!(h, HudHit::Command(_))));
            assert_eq!(t.hit(l.modes[0].centre()), Some(HudHit::Mode(Mode::Repair)));
            assert_eq!(t.hit(l.modes[1].centre()), Some(HudHit::Mode(Mode::Sell)));
            assert_eq!(t.rect_of(&HudHit::Mode(Mode::Power)), None);
        }
    }
}
