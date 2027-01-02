//! In-match experience and purchases. The button occupies the bottom
//! left of the usable map, above any touch controls. Every visible part
//! of the open panel intercepts taps, including unaffordable rows.

use glasnost_sim::upgrades::{self, Effect};
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, Rgba, colour};
use crate::geom::{Point, Rect};
use crate::hud::HudHit;
use crate::widget::Targets;

/// The local view can be opened or closed while a network order travels.
/// Balance and ownership always come from the simulation.
#[derive(Clone, Copy, Debug, Default)]
pub struct Panel {
    /// Whether to show offers.
    pub open: bool,
    /// Our order, until lockstep accepts or rejects it.
    pub in_flight: Option<Effect>,
}

/// A control as it was drawn at the time of a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Open or close without interrupting play.
    Toggle,
    /// An enabled, unowned offer.
    Buy(Effect),
    /// Background and disabled rows swallow clicks.
    Panel,
}

// On a narrow map with timers, the effect gets the first line and the
// price and status share the second. Both fit at 114 with the small font.
const MIN_PANEL_WIDTH: i32 = 114;
const SIDE_BY_SIDE: i32 = 184;
const MAX_PANEL_WIDTH: i32 = 314;
const BADGE_HEIGHT: i32 = 42;
const MIN_ROW_HEIGHT: i32 = 20;
const GOLD: Rgba = [249, 196, 88, 255];
const INK: Rgba = [17, 22, 28, 248];
const BORDER: Rgba = [99, 110, 117, 255];

fn beside(map: Rect, right: i32) -> Option<Rect> {
    let x = right + 4;
    (map.right() - x >= 280).then(|| Rect::new(x, map.y, map.right() - x, map.h))
}

/// Remaining vertical space between touch banners or radar at the top
/// and command pills at the bottom. Use their actual hit rectangles, which
/// already account for insets, orientation, groups and the More row.
pub(crate) fn available(
    map: Rect,
    countdowns: Rect,
    targets: &Targets<HudHit>,
    full_height: i32,
) -> Rect {
    let area = map.inset(7);
    let mut width = area.w.min(MAX_PANEL_WIDTH);
    // Leave room for chat and captions even on a narrow map.
    let mut top = if beside(map, area.x + width).is_none() {
        map.y + 26
    } else {
        area.y
    };
    let mut bottom = area.bottom();
    for &(r, hit) in &targets.list {
        if matches!(hit, HudHit::Touch(_) | HudHit::Radar)
            && !r
                .intersect(&Rect::new(area.x, area.y, width, area.h))
                .is_empty()
        {
            if r.centre().y <= map.centre().y {
                top = top.max(r.bottom() + 5);
            } else {
                bottom = bottom.min(r.y - 5);
            }
        }
    }
    if !countdowns.is_empty() && countdowns.x < area.x + width {
        // Prefer a narrower panel next to a tall stack of countdowns.
        let beside = countdowns.x - area.x - 4;
        if beside >= MIN_PANEL_WIDTH && bottom - countdowns.bottom() - 4 < full_height {
            width = beside;
        } else {
            top = top.max(countdowns.bottom() + 4);
        }
    }
    Rect::new(area.x, top, width, bottom - top)
}

/// Leave chat and announcements beside bottom-left panels on wide battlefields
/// and above them on narrower ones, while trimming width for right-anchored mod
/// HUD panels and clearing top-left ones. Use the same targets as pointer input.
// nocite: design: #634 directional reservation across mod_actions, upgrades, and mod_hud
pub fn notice_area(map: Rect, countdowns: Rect, targets: &Targets<HudHit>) -> Option<Rect> {
    let mod_action = crate::mod_actions::bounds(targets);
    let upgrade = targets
        .rect_of(&HudHit::Upgrade(Action::Toggle))
        .map(|badge| {
            let panel = targets
                .rect_of(&HudHit::Upgrade(Action::Panel))
                .unwrap_or(badge);
            (panel.y, badge.right().max(panel.right()))
        });
    let mod_hud_panel = targets.rect_of(&HudHit::ModHud(crate::mod_hud::Control::Panel));
    let mod_hud_comms = crate::mod_hud::comms_bounds(targets);
    if mod_action.is_none()
        && upgrade.is_none()
        && mod_hud_panel.is_none()
        && mod_hud_comms.is_none()
    {
        return None;
    }

    let hud_rects: [Option<Rect>; 2] = [mod_hud_panel, mod_hud_comms];

    let mut bl: Option<(i32, i32)> = None;
    let mut add_bl = |top: i32, right: i32| {
        bl = Some(match bl {
            Some((t, r)) => (t.min(top), r.max(right)),
            None => (top, right),
        });
    };
    if let Some(panel) = mod_action {
        add_bl(panel.y, panel.right());
    }
    if let Some((top, right)) = upgrade {
        add_bl(top, right);
    }
    for panel in hud_rects.into_iter().flatten() {
        if panel.centre().x <= map.centre().x && panel.centre().y >= map.centre().y {
            add_bl(panel.y, panel.right());
        }
    }

    let mut space = if let Some((top, right)) = bl {
        free_space(map, countdowns, top, right)
    } else {
        let mut s = map;
        if !s.intersect(&countdowns).is_empty() {
            let left = countdowns.x - s.x - 4;
            let below = s.bottom() - countdowns.bottom();
            if left >= MIN_PANEL_WIDTH {
                s.w = left;
            } else if below >= 30 {
                s.h = below;
                s.y = countdowns.bottom();
            }
        }
        s
    };

    for hr in hud_rects
        .into_iter()
        .flatten()
        .filter(|r| r.centre().x > map.centre().x)
    {
        if !space.intersect(&hr).is_empty() {
            let left_w = (hr.x - 4 - space.x).max(0);
            let below_y = hr.bottom() + 4;
            let below_h = space.bottom() - below_y;
            if left_w >= MIN_PANEL_WIDTH || below_h < 30 {
                space.w = space.w.min(left_w);
            } else {
                space.y = below_y;
                space.h = below_h;
            }
        }
    }

    for htl in hud_rects
        .into_iter()
        .flatten()
        .filter(|r| r.centre().x <= map.centre().x && r.centre().y < map.centre().y)
    {
        if !space.intersect(&htl).is_empty() {
            let below_y = htl.bottom() + 4;
            let below_h = (space.bottom() - below_y).max(0);
            space.y = below_y;
            space.h = below_h;
        }
    }

    Some(space)
}

fn free_space(map: Rect, countdowns: Rect, top: i32, right: i32) -> Rect {
    let mut space =
        beside(map, right).unwrap_or_else(|| Rect::new(map.x, map.y, map.w, top - map.y - 4));
    if !space.intersect(&countdowns).is_empty() {
        let below = space.bottom() - countdowns.bottom();
        let left = countdowns.x - space.x - 4;
        if below >= 30 {
            space.h = below;
            space.y = countdowns.bottom();
        } else if left >= MIN_PANEL_WIDTH {
            space.w = left;
        }
    }
    space
}

fn chevron(d: &mut DrawList, x: i32, y: i32, up: bool, ink: Rgba) {
    let dy = if up { 4 } else { -4 };
    for i in 0..2 {
        d.line((x - 6, y + dy + i), (x, y + i), ink);
        d.line((x, y + i), (x + 6, y + dy + i), ink);
    }
}

// Small silhouettes drawn on the HUD pixel grid, independent of the
// faction's art set. Each bit is a two-by-two pixel block.
fn insignia(d: &mut DrawList, at: Point, effect: Effect, ink: Rgba) {
    let rows = match effect {
        Effect::TankSpeed => [
            0x630, 0x318, 0x18c, 0x0c6, 0x063, 0x0c6, 0x18c, 0x318, 0x630,
        ],
        Effect::InfantryDiscount => [
            0x0f0, 0x1f8, 0x37c, 0x6fe, 0x6fe, 0xfff, 0x3fc, 0x1f8, 0x0f0,
        ],
        Effect::TankDiscount => [
            0x000, 0x3c0, 0x7ff, 0x7e0, 0xffc, 0x000, 0xffe, 0xaaa, 0x7fc,
        ],
    };
    for (dy, bits) in rows.into_iter().enumerate() {
        for dx in 0..12 {
            if bits & (1 << (11 - dx)) != 0 {
                d.fill(Rect::new(at.x + 2 * dx, at.y + 2 * dy as i32, 2, 2), ink);
            }
        }
    }
}

pub(crate) fn label(effect: Effect, percent: u8) -> String {
    match effect {
        Effect::TankSpeed => format!("Tank speed +{percent}%"),
        Effect::InfantryDiscount => format!("Infantry cost -{percent}%"),
        Effect::TankDiscount => format!("Tank cost -{percent}%"),
    }
}

/// Draw from live simulation values. Presses alone never change the balance.
pub fn view(
    w: &World,
    h: HouseId,
    map: Rect,
    countdowns: Rect,
    Panel { open, in_flight }: Panel,
    hover: Option<Point>,
    targets: &mut Targets<HudHit>,
) -> DrawList {
    let mut d = DrawList::new();
    let safe = map.inset(7);
    // Keep room for notices and the battlefield. On the smallest screens
    // collapse the build drawer before opening a second panel.
    if safe.w < SIDE_BY_SIDE || !upgrades::active_for(w, h) {
        return d;
    }
    let Some(rules) = upgrades::rules(w) else {
        return d;
    };
    let a = upgrades::account(w, h).unwrap();
    let n = rules.offers.len() as i32;
    let full_height = BADGE_HEIGHT + 32 + 6 + n * 44;
    let area = available(map, countdowns, targets, full_height);
    let wide = a.xp >= 100_000;
    let width = area.w.min(if wide { 218 } else { SIDE_BY_SIDE });
    let roomy = area.h >= full_height;
    // A short landscape viewport can fit the badge beside Select even
    // when it cannot fit both the badge and the offers above that row.
    let mut corner = Rect::new(
        safe.x + safe.w.min(MAX_PANEL_WIDTH) - width,
        safe.bottom() - BADGE_HEIGHT,
        width,
        BADGE_HEIGHT,
    );
    // The badge can use the space below the timers even if the offers
    // have to stay to their left. Fit it to the right of the touch pills.
    for &(r, hit) in &targets.list {
        if matches!(hit, HudHit::Touch(_) | HudHit::Radar) && !r.intersect(&corner).is_empty() {
            corner.w = corner.right() - r.right() - 4;
            corner.x = r.right() + 4;
        }
    }
    let inline = !roomy
        && corner.y >= area.bottom() + 4
        && corner.w >= MIN_PANEL_WIDTH
        && corner.intersect(&countdowns).is_empty();
    // Pinned groups can fill the bottom row even after deselection.
    // In that case the badge can carry the reward instead of a header.
    let (height, head) = if roomy {
        (BADGE_HEIGHT, 32)
    } else if inline || area.h >= 32 + 17 + 6 + n * MIN_ROW_HEIGHT {
        (32, 17)
    } else {
        (24, 0)
    };
    let badge = if inline {
        corner
    } else {
        Rect::new(area.x, area.bottom() - height, width, height)
    };
    let panel_bottom = (badge.y - 4).min(area.bottom());
    let row_h = ((panel_bottom - area.y - head - 2) / n).min(50);
    // Closing a conflicting drawer or radar restores the same offers.
    if row_h < MIN_ROW_HEIGHT {
        return d;
    }
    let enabled = |effect| in_flight.is_none() && upgrades::can_buy(w, h, effect);
    let ready = rules.offers.iter().any(|o| enabled(o.effect));
    let next = rules
        .offers
        .iter()
        .filter(|o| !a.owns(o.effect))
        .map(|o| u32::from(o.cost))
        .min();
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    d.fill(badge, if hot(badge) { colour::HOT } else { INK });
    d.frame(badge, if ready || open { GOLD } else { BORDER });
    let y = badge.centre().y - 2;
    let mut xp = format!("{} XP", a.xp);
    let button = if badge.w < SIDE_BY_SIDE || head == 0 {
        let half = (badge.h - 6) / 2;
        let balance = Rect::new(badge.x + 6, badge.y + 1, badge.w - 32, half);
        if head == 0 {
            let summary = format!("{xp}  +{}/kill", rules.xp_per_kill);
            if crate::font::text_width(&summary) <= balance.w - 2 {
                xp = summary;
            }
        }
        d.text_centred_med(balance, &xp, GOLD);
        Rect::new(balance.x, balance.bottom(), balance.w, half)
    } else {
        let balance_x = if wide && badge.w < 218 {
            badge.x + 4
        } else {
            chevron(&mut d, badge.x + 17, y - 5, true, GOLD);
            chevron(&mut d, badge.x + 17, y, true, GOLD);
            badge.x + 27
        };
        let split = badge.right() - 98;
        d.text_left_med(
            Rect::new(balance_x, y - 10, split - balance_x - 2, 20),
            &xp,
            GOLD,
        );
        d.fill(Rect::new(split, y - 8, 1, 17), BORDER);
        Rect::new(split + 3, y - 12, 72, 24)
    };
    let (text, ink) = if open {
        ("Close", colour::TEXT)
    } else if ready {
        d.fill(button, GOLD);
        ("Upgrade", colour::BACKDROP)
    } else {
        ("Upgrades", colour::TEXT)
    };
    d.text_centred_med(button, text, ink);
    chevron(
        &mut d,
        badge.right() - 14,
        y + if open { 2 } else { -2 },
        !open,
        if ready { GOLD } else { colour::TEXT },
    );
    if let Some(cost) = next {
        let bar = Rect::new(badge.x + 5, badge.bottom() - 5, badge.w - 10, 2);
        d.fill(bar, colour::RAISED);
        d.fill(
            Rect::new(
                bar.x,
                bar.y,
                bar.w * a.xp.min(cost) as i32 / cost as i32,
                bar.h,
            ),
            GOLD,
        );
    }
    targets.push(badge, HudHit::Upgrade(Action::Toggle));
    if !open {
        return d;
    }

    let height = head + n * row_h + 2;
    let panel = Rect::new(area.x, panel_bottom - height, area.w, height);
    d.fill(panel, INK);
    d.frame(panel, BORDER);
    targets.push_hit(panel, HudHit::Upgrade(Action::Panel));
    let stacked = panel.w < SIDE_BY_SIDE;
    if head > 0 {
        let title = Rect::new(panel.x + 6, panel.y + 1, panel.w - 12, head);
        let reward = if title.w >= 240 {
            format!("+{} XP per enemy unit", rules.xp_per_kill)
        } else {
            format!("+{} XP / kill", rules.xp_per_kill)
        };
        if stacked {
            d.text_centred_med(title, &reward, GOLD);
        } else {
            d.text_left_med(Rect::new(title.x, title.y, 85, head), "UPGRADES", GOLD);
            d.text_right_med(
                Rect::new(title.x + 85, title.y, title.w - 85, head),
                &reward,
                colour::TEXT,
            );
        }
    }
    for (i, o) in rules.offers.iter().enumerate() {
        let row = Rect::new(
            panel.x + 2,
            panel.y + head + 1 + i as i32 * row_h,
            panel.w - 4,
            row_h,
        );
        let can_buy = enabled(o.effect);
        let owned = a.owns(o.effect);
        let cost = u32::from(o.cost);
        let detail = label(o.effect, o.percent);
        let status = if owned {
            "Owned".into()
        } else if can_buy {
            "Buy".into()
        } else if a.xp < cost {
            format!("Need {} XP", cost - a.xp)
        } else if in_flight.is_some_and(|effect| effect != o.effect) {
            "Wait".into()
        } else {
            "Pending".into()
        };
        let status_w = match row.w {
            255.. => 94,
            210.. => 80,
            _ => 62,
        };
        let (title_h, price_h) = match row.h {
            38.. => (19, 17),
            26.. => (13, 11),
            _ => (9, 9),
        };
        let top = row.y + (row.h - title_h - price_h) / 2;
        let (tag_y, tag_h) = if stacked {
            (top + title_h, price_h)
        } else {
            (row.y + (row.h - 30).max(4) / 2, (row.h - 4).min(30))
        };
        let tag = Rect::new(row.right() - status_w - 5, tag_y, status_w, tag_h);
        if can_buy {
            targets.push(row, HudHit::Upgrade(Action::Buy(o.effect)));
            d.fill(row, if hot(row) { colour::HOT } else { colour::PANEL });
            d.fill(tag, GOLD);
        } else if owned {
            d.fill(row, [27, 44, 43, 252]);
        }
        d.fill(Rect::new(row.x + 4, row.y, row.w - 8, 1), colour::RAISED);
        let mut x = row.x + 4;
        if row.w >= 280 {
            insignia(
                &mut d,
                Point::new(x + 6, row.centre().y - 9),
                o.effect,
                if owned {
                    colour::GOOD
                } else if can_buy {
                    GOLD
                } else {
                    colour::DIM
                },
            );
            x += 38;
        }
        let price_w = tag.x - x - 1;
        let title_w = if stacked {
            row.right() - x - 5
        } else {
            price_w
        };
        let price = format!("{} XP", o.cost);
        d.text_left_med(Rect::new(x, top, title_w, title_h), &detail, colour::TEXT);
        d.text_left_med(
            Rect::new(x, top + title_h, price_w, price_h),
            &price,
            if can_buy { GOLD } else { colour::DIM },
        );
        d.text_centred_med(
            tag,
            &status,
            if owned {
                colour::GOOD
            } else if can_buy {
                colour::BACKDROP
            } else {
                colour::DIM
            },
        );
    }
    d
}
