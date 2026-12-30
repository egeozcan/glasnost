//! In-match experience and purchases. The button occupies the bottom
//! left of the usable map, above any touch controls. Every visible part
//! of the open panel intercepts taps, including unaffordable rows.

use glasnost_sim::upgrades::{self, Effect};
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, Rgba, colour};
use crate::geom::{Point, Rect};
use crate::hud::HudHit;
use crate::widget::Targets;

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
fn available(map: Rect, targets: &Targets<HudHit>) -> Rect {
    let area = map.inset(7);
    let width = area.w.min(314);
    // Keep room for two chat lines above the offers on a narrow map.
    let mut top = if beside(map, area.x + width).is_none() {
        map.y + 36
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
    Rect::new(area.x, top, width, bottom - top)
}

/// Leave chat and announcements beside the panel on wide battlefields
/// and above it on narrower ones. Use the same targets as pointer input.
pub fn notice_area(map: Rect, targets: &Targets<HudHit>) -> Option<Rect> {
    let occupied = targets
        .rect_of(&HudHit::Upgrade(Action::Panel))
        .or_else(|| targets.rect_of(&HudHit::Upgrade(Action::Toggle)))?;
    Some(
        beside(map, occupied.right())
            .unwrap_or_else(|| Rect::new(map.x, map.y, map.w, occupied.y - map.y - 4)),
    )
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

fn label(effect: Effect, percent: u8) -> String {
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
    open: bool,
    hover: Option<Point>,
    targets: &mut Targets<HudHit>,
) -> DrawList {
    let mut d = DrawList::new();
    if !upgrades::active_for(w, h) {
        return d;
    }
    let rules = upgrades::rules(w).unwrap();
    let a = upgrades::account(w, h).unwrap();
    let area = available(map, targets);
    let n = rules.offers.len() as i32;
    // On a very small screen the radar or drawer may occupy the remaining
    // room. Closing it restores both the toggle and any open offers.
    if area.w < 218 || area.h < 61 + n * 25 {
        return d;
    }
    let roomy = area.h >= 80 + n * 44;
    let height = if roomy { 42 } else { 36 };
    let wide = a.xp >= 100_000;
    let badge = Rect::new(
        area.x,
        area.bottom() - height,
        if wide { 218 } else { 184 },
        height,
    );
    let ready = rules
        .offers
        .iter()
        .any(|o| upgrades::can_buy(w, h, o.effect));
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
    chevron(&mut d, badge.x + 17, y - 5, true, GOLD);
    chevron(&mut d, badge.x + 17, y, true, GOLD);
    let split = badge.right() - 98;
    d.text_left_med(
        Rect::new(badge.x + 27, y - 10, split - badge.x - 29, 20),
        &format!("{} XP", a.xp),
        GOLD,
    );
    d.fill(Rect::new(split, y - 8, 1, 17), BORDER);
    let button = Rect::new(split + 3, y - 12, 72, 24);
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

    let head = if roomy { 32 } else { 19 };
    let row_h = ((badge.y - area.y - head - 6) / n).min(50);
    let height = head + n * row_h + 2;
    let panel = Rect::new(area.x, badge.y - height - 4, area.w, height);
    d.fill(panel, INK);
    d.frame(panel, BORDER);
    targets.push_hit(panel, HudHit::Upgrade(Action::Panel));
    let title = Rect::new(panel.x + 6, panel.y + 1, panel.w - 12, head);
    d.text_left_med(Rect::new(title.x, title.y, 85, head), "UPGRADES", GOLD);
    let reward = if title.w >= 240 {
        format!("+{} XP per enemy unit", rules.xp_per_kill)
    } else {
        format!("+{} XP / kill", rules.xp_per_kill)
    };
    d.text_right_med(
        Rect::new(title.x + 85, title.y, title.w - 85, head),
        &reward,
        colour::TEXT,
    );
    for (i, o) in rules.offers.iter().enumerate() {
        let row = Rect::new(
            panel.x + 2,
            panel.y + head + 1 + i as i32 * row_h,
            panel.w - 4,
            row_h,
        );
        let can_buy = upgrades::can_buy(w, h, o.effect);
        let owned = a.owns(o.effect);
        let cost = u32::from(o.cost);
        let detail = label(o.effect, o.percent);
        let status = if owned {
            "Owned".into()
        } else if can_buy {
            "Buy".into()
        } else if a.xp < cost {
            format!("Need {} XP", cost - a.xp)
        } else {
            "Pending".into()
        };
        let status_w = if row.w >= 255 { 94 } else { 80 };
        let tag = Rect::new(
            row.right() - status_w - 6,
            row.y + (row.h - 30).max(4) / 2,
            status_w,
            (row.h - 4).min(30),
        );
        if can_buy {
            targets.push(row, HudHit::Upgrade(Action::Buy(o.effect)));
            d.fill(row, if hot(row) { colour::HOT } else { colour::PANEL });
            d.fill(tag, GOLD);
        } else if owned {
            d.fill(row, [27, 44, 43, 252]);
        }
        d.fill(Rect::new(row.x + 4, row.y, row.w - 8, 1), colour::RAISED);
        let mut x = row.x + 5;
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
        let info = Rect::new(x, row.y + 1, tag.x - x - 1, row.h - 2);
        let price = format!("{} XP", o.cost);
        let title_h = if row.h >= 38 { 19 } else { 13 };
        let price_h = if row.h >= 38 { 17 } else { 11 };
        let top = info.y + (info.h - title_h - price_h) / 2;
        d.text_left_med(
            Rect::new(info.x, top, info.w, title_h),
            &detail,
            colour::TEXT,
        );
        d.text_left_med(
            Rect::new(info.x, top + title_h, info.w, price_h),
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
