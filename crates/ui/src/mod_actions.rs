//! Mod actions and legacy purchases share one place on the battlefield.
//! All numbers and eligibility are read afresh, outside the sidebar cache.
//! nocite: design (#632). Layout, paging and glyphs are our own.

use glasnost_rules::mod_actions::{Action, ActionKind, Cost, ModActions, Relation, TargetKind};
use glasnost_sim::mod_actions::{self, Status};
use glasnost_sim::upgrades::{self, Effect};
use glasnost_sim::world::{HouseId, ObjectId, World};

use crate::draw::{DrawList, Rgba, colour};
use crate::geom::{Point, Rect};
use crate::hud::{HudHit, TouchAction};
use crate::widget::Targets;

/// A catalogue entry and the exact actor shown on its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    /// Index in the resolved action array.
    pub id: u8,
    /// Absent for house actions.
    pub source: Option<ObjectId>,
}

impl Binding {
    /// At most one binding per entry. Never choose a representative of a group.
    pub fn visible(w: &World, h: HouseId, selection: &[ObjectId], id: u8) -> Option<Self> {
        let action = mod_actions::definitions(w)?.actions.get(id as usize)?;
        // nocite: design: #634 choice-only actions appear only in HUD choice cards
        if action.choice_only {
            return None;
        }
        let source = if action.actors.is_empty() {
            None
        } else {
            let &[actor] = selection else { return None };
            Some(actor)
        };
        mod_actions::matches_source(w, h, id, source).then_some(Self { id, source })
    }
}

/// Controls carry their actual destinations, so a held press cannot move
/// to an unrelated entry after a page or selection change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// The entire occupied rectangle, including disabled actions and gutters.
    Panel,
    /// Show or hide the list.
    Toggle,
    /// Cancel an armed action.
    Cancel,
    /// Activate an enabled entry.
    Use(Binding),
    /// Read full details, also available on disabled entries.
    Info(Binding),
    /// Return from the detail view.
    Back,
    /// Previous page in the list or description. Keep the two buttons
    /// distinct even when both lead to the same page (two pages total).
    Previous(usize),
    /// Next page in the list or description.
    Next(usize),
    /// A legacy purchase in a mixed game.
    Buy(Effect),
}

/// Presentation state owned by the local session.
#[derive(Default, Debug, Clone, Copy)]
pub struct Panel {
    /// Show the list.
    pub open: bool,
    /// List page, zero based.
    pub page: usize,
    /// Detail view and its own page.
    pub info: Option<(Binding, usize)>,
    /// Collapsed to the cancel button while picking a target.
    pub aiming: Option<Binding>,
    /// Generic response, including refusals caused by hidden state.
    pub refused: bool,
}

/// The panel's occupied rectangle, in logical HUD pixels.
pub fn bounds(targets: &Targets<HudHit>) -> Option<Rect> {
    targets.rect_of(&HudHit::ModAction(Control::Panel))
}

/// Read-only inputs, including the two independent lockstep acknowledgements.
pub struct View<'a> {
    /// Current selection, in selection order.
    pub selection: &'a [ObjectId],
    /// Pending mod action.
    pub pending: Option<Binding>,
    /// Legacy purchases use their existing order and pending slot.
    pub purchase: Option<Effect>,
    /// Pointer in logical HUD pixels.
    pub hover: Option<Point>,
}

fn price(defs: &ModActions, action: &Action, status: &Status) -> String {
    let (amount, currency) = match &action.cost {
        None => return "Free".into(),
        Some(Cost::Credits(n)) => (n, "credits"),
        Some(Cost::Xp(n)) => (n, "XP"),
        Some(Cost::Resource { id, amount }) => {
            let label = defs
                .resources
                .iter()
                .find(|r| r.id == *id)
                .map_or(id.as_str(), |r| r.label.as_str());
            (amount, label)
        }
    };
    format!("{amount} {currency} (have {})", status.balance)
}

fn state(status: &Status, pending: Option<bool>) -> String {
    let mut text = if status.owned {
        "Owned".into()
    } else if pending == Some(true) {
        "Pending".into()
    } else if pending.is_some() {
        "Wait".into()
    } else if status.cooldown > 0 {
        format!("{} ticks", status.cooldown)
    } else {
        status.reason.unwrap_or("Ready").to_owned()
    };
    if let Some(n) = status.charges {
        text.push_str(&format!("  {n} left"));
    }
    text
}

// Unlike the summary rows, the detail pages must expose all text, even
// a single 128-character word or the longest stable ID on a phone.
fn wrap(lines: &mut Vec<String>, mut text: &str, width: i32) {
    while !text.is_empty() {
        let mut end = 0;
        for (i, c) in text.char_indices() {
            let next = i + c.len_utf8();
            if i != 0 && crate::font::text_width(&text[..next]) > width {
                break;
            }
            end = next;
        }
        if end < text.len()
            && let Some(space) = text[..end].rfind(' ').filter(|&n| n > 0)
        {
            end = space;
        }
        lines.push(text[..end].to_owned());
        text = text[end..].trim_start();
    }
}

fn details(
    defs: &ModActions,
    a: &Action,
    status: &Status,
    pending: Option<bool>,
    width: i32,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut add = |s: &str| wrap(&mut lines, s, width);
    add(&a.label);
    if let Some(tip) = &a.tooltip {
        add(tip);
    }
    add(&price(defs, a, status));
    add(&state(status, pending));
    if a.kind == ActionKind::Doctrine {
        add("Doctrine");
    }
    if let Some(key) = &a.hotkey {
        add(&format!("Hotkey {}", key.to_ascii_uppercase()));
    }
    let target = match a.target {
        TargetKind::None => "No target",
        TargetKind::SelfActor => "Self",
        TargetKind::Cell => "Pick a cell",
        TargetKind::Unit => match a.relation {
            Some(Relation::Own) => "Pick your unit or building",
            Some(Relation::Ally) => "Pick an allied unit or building",
            _ => "Pick an enemy unit or building",
        },
    };
    add(target);
    if let Some(range) = a.range {
        add(&format!("Range {range} cells"));
    }
    if a.cooldown_ticks > 0 {
        add(&format!("Cooldown {} ticks", a.cooldown_ticks));
    }
    for id in &a.requires {
        if let Some(parent) = defs.actions.iter().find(|p| p.id == *id) {
            add(&format!("Requires {}", parent.label));
        }
    }
    lines
}

fn glyph(d: &mut DrawList, at: Point, action: &Action, scale: i32, ink: Rgba) {
    let Some(rows) = &action.icon else {
        let r = Rect::new(at.x, at.y, 12 * scale, 10 * scale);
        d.frame(r.inset(scale), ink);
        d.fill(r.inset(4 * scale), ink);
        return;
    };
    for (dy, row) in rows.iter().enumerate() {
        for (dx, b) in row.bytes().enumerate() {
            if b == b'1' {
                d.fill(
                    Rect::new(
                        at.x + dx as i32 * scale,
                        at.y + dy as i32 * scale,
                        scale,
                        scale,
                    ),
                    ink,
                );
            }
        }
    }
}

struct Canvas<'a> {
    d: DrawList,
    targets: &'a mut Targets<HudHit>,
    hover: Option<Point>,
}

impl Canvas<'_> {
    fn button(&mut self, r: Rect, control: Control, text: &str) {
        self.targets.push(r, HudHit::ModAction(control));
        let hot = self.hover.is_some_and(|p| r.contains(p));
        self.d
            .fill(r, if hot { colour::HOT } else { colour::PANEL });
        self.d.frame(r, colour::EDGE);
        self.d.text_centred_med(r, text, colour::ACCENT);
    }

    fn footer(&mut self, r: Rect, info: bool, page: usize, pages: usize) {
        let (control, title) = if info {
            (Control::Back, "Back")
        } else {
            (Control::Toggle, "Close")
        };
        if pages == 1 {
            self.button(r, control, title);
            return;
        }
        let side = (r.w / 4).min(48);
        self.button(
            Rect::new(r.x, r.y, side, r.h),
            Control::Previous((page + pages - 1) % pages),
            "<",
        );
        self.button(
            Rect::new(r.right() - side, r.y, side, r.h),
            Control::Next((page + 1) % pages),
            ">",
        );
        self.button(
            Rect::new(r.x + side, r.y, r.w - 2 * side, r.h),
            control,
            &format!("{title} {}/{pages}", page + 1),
        );
    }

    fn row(
        &mut self,
        row: Rect,
        action: Option<Control>,
        title: &str,
        detail: &str,
        icon: Option<&Action>,
    ) {
        let ink = if let Some(control) = action {
            self.targets.push(row, HudHit::ModAction(control));
            let hot = self.hover.is_some_and(|p| row.contains(p));
            self.d
                .fill(row, if hot { colour::HOT } else { colour::PANEL });
            colour::ACCENT
        } else {
            colour::DIM
        };
        let mut left = row.x;
        if let Some(a) = icon {
            let scale = if row.w >= 200 && row.h >= 24 { 2 } else { 1 };
            glyph(
                &mut self.d,
                Point::new(left + 4, row.centre().y - 5 * scale),
                a,
                scale,
                ink,
            );
            left += 6 + 12 * scale;
        }
        let w = row.right() - left;
        self.d
            .text_left_med(Rect::new(left, row.y, w, row.h / 2), title, colour::TEXT);
        self.d.text_left_med(
            Rect::new(left, row.y + row.h / 2, w, row.h / 2),
            detail,
            ink,
        );
    }
}

/// Draw the current page above existing touch controls. The list includes
/// legacy offers after the mod's ordered rows, without a second overlay.
/// Return the exact bindings for this frame across all pages so the focused
/// panel can reserve their shortcuts until the next frame.
pub fn view(
    w: &World,
    h: HouseId,
    map: Rect,
    countdowns: Rect,
    panel: Panel,
    input: View<'_>,
    targets: &mut Targets<HudHit>,
) -> (DrawList, Vec<Binding>) {
    let mut c = Canvas {
        d: DrawList::new(),
        targets,
        hover: input.hover,
    };
    let Some(defs) = mod_actions::definitions(w) else {
        return (c.d, Vec::new());
    };
    if !mod_actions::active_for(w, h) {
        return (c.d, Vec::new());
    }
    // nocite: design: #634 suppress empty Actions toggle when only choice_only actions exist
    if defs.actions.iter().all(|a| a.choice_only) && upgrades::rules(w).is_none() {
        return (c.d, Vec::new());
    }
    // Keep the compact pill's footprint for layout, but stamp its hit as
    // Cancel on this frame. A later frame may put Deploy in its place.
    if panel.aiming.is_some()
        && let Some(pill) = c.targets.rect_of(&HudHit::Touch(TouchAction::Cancel))
    {
        c.targets.push_hit(pill, HudHit::ModAction(Control::Cancel));
    }
    let area = crate::upgrades::available(map, countdowns, c.targets, 290);
    if area.w < 114 || area.h < 56 {
        return (c.d, Vec::new());
    }
    let foot = (area.h / 3).clamp(24, 42);
    let footer = Rect::new(area.x, area.bottom() - foot, area.w, foot);
    if !panel.open || panel.aiming.is_some() {
        let (control, title) = if let Some(b) = panel.aiming {
            let cell = defs
                .actions
                .get(b.id as usize)
                .is_some_and(|a| a.target == TargetKind::Cell);
            (
                Control::Cancel,
                if cell {
                    "Pick cell / Cancel"
                } else {
                    "Pick unit / Cancel"
                },
            )
        } else if panel.refused {
            (Control::Toggle, "Action refused")
        } else if input.pending.is_some() {
            (Control::Toggle, "Pending")
        } else {
            (Control::Toggle, "Actions")
        };
        let badge = Rect::new(footer.x, footer.y, footer.w.min(178), foot);
        c.targets.push_hit(badge, HudHit::ModAction(Control::Panel));
        c.button(badge, control, title);
        return (c.d, Vec::new());
    }

    let bindings: Vec<_> = (0..defs.actions.len())
        .filter_map(|i| Binding::visible(w, h, input.selection, i as u8))
        .collect();
    let legacy = upgrades::rules(w).zip(upgrades::account(w, h));
    let count = bindings.len() + legacy.map_or(0, |(rules, _)| rules.offers.len());
    let info = panel.info.filter(|(binding, _)| bindings.contains(binding));
    let room = area.h - foot;
    let header = if room >= 72 {
        22
    } else if room >= 38 || panel.refused {
        12
    } else {
        0
    };
    let rows = ((room - header) / 48).clamp(1, 6) as usize;
    let pages = count.div_ceil(rows).max(1);
    let page = panel.page.min(pages - 1);
    let first = page * rows;
    let shown = (count - first).min(rows).max(1);
    let row_h = ((room - header) / shown as i32).min(52);
    let height = if info.is_some() {
        room.min(334)
    } else {
        header + row_h * shown as i32
    };
    let body = Rect::new(area.x, footer.y - height, area.w, height);
    let occupied = Rect::new(body.x, body.y, body.w, height + foot);
    c.targets
        .push_hit(occupied, HudHit::ModAction(Control::Panel));
    c.d.fill(occupied, colour::BACKDROP);
    if let Some((b, n)) = info {
        // A delayed reply may arrive while the player reads another row.
        let body = if panel.refused {
            c.d.text_centred_med(
                Rect::new(body.x, body.y, body.w, header),
                "Action refused",
                colour::ACCENT,
            );
            Rect::new(body.x, body.y + header, body.w, body.h - header)
        } else {
            body
        };
        let status = mod_actions::status(w, h, b.id, b.source);
        let lines = details(
            defs,
            &defs.actions[b.id as usize],
            &status,
            input.pending.map(|p| p == b),
            body.w - 12,
        );
        let step = if body.h >= 80 { 17 } else { 11 };
        let per_page = ((body.h - 4) / step).max(1) as usize;
        let pages = lines.len().div_ceil(per_page).max(1);
        let page = n.min(pages - 1);
        for (i, line) in lines
            .iter()
            .skip(page * per_page)
            .take(per_page)
            .enumerate()
        {
            let r = Rect::new(body.x + 2, body.y + 2 + i as i32 * step, body.w - 4, step);
            c.d.text_left_med(r, line, if i == 0 { colour::ACCENT } else { colour::TEXT });
        }
        c.footer(footer, true, page, pages);
        return (c.d, bindings);
    }
    let prompt = if panel.refused {
        "Action refused"
    } else if input.pending.is_some() {
        "Pending"
    } else if input.selection.len() > 1 || count == 0 {
        "Select one actor"
    } else {
        "Actions"
    };
    if header > 0 || count == 0 {
        let r = Rect::new(
            body.x,
            body.y,
            body.w,
            if count == 0 { body.h } else { header },
        );
        c.d.text_centred_med(r, prompt, colour::ACCENT);
    }
    for index in first..(first + rows).min(count) {
        let row = Rect::new(
            body.x + 1,
            body.y + header + (index - first) as i32 * row_h + 1,
            body.w - 2,
            row_h - 2,
        );
        if let Some(&b) = bindings.get(index) {
            let a = &defs.actions[b.id as usize];
            let status = mod_actions::status(w, h, b.id, b.source);
            let enabled = status.reason.is_none() && input.pending.is_none();
            let title = match &a.hotkey {
                Some(key) => format!("[{}] {}", key.to_ascii_uppercase(), a.label),
                None => a.label.clone(),
            };
            let detail = format!(
                "{}   {}",
                state(&status, input.pending.map(|p| p == b)),
                price(defs, a, &status)
            );
            let info_w = (row.w / 4).min(44);
            c.row(
                Rect::new(row.x, row.y, row.w - info_w, row.h),
                enabled.then_some(Control::Use(b)),
                &title,
                &detail,
                Some(a),
            );
            c.button(
                Rect::new(row.right() - info_w, row.y, info_w, row.h),
                Control::Info(b),
                "?",
            );
        } else if let Some((rules, account)) = legacy {
            let offer = &rules.offers[index - bindings.len()];
            let enabled = input.purchase.is_none() && upgrades::can_buy(w, h, offer.effect);
            let status = if account.owns(offer.effect) {
                "Owned"
            } else if input.purchase.is_some() {
                "Pending"
            } else if enabled {
                "Buy"
            } else {
                "Need XP"
            };
            let price = format!("{status}  {} XP (have {})", offer.cost, account.xp);
            c.row(
                row,
                enabled.then_some(Control::Buy(offer.effect)),
                &crate::upgrades::label(offer.effect, offer.percent),
                &price,
                None,
            );
        }
    }
    c.footer(footer, false, page, pages);
    (c.d, bindings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_descriptions_keep_every_character_of_long_identifiers() {
        // nocite: design #632. The narrow detail view is paged, never elided.
        let mut lines = Vec::new();
        let token = "W".repeat(128);
        wrap(&mut lines, &token, 102);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| crate::font::text_width(l) <= 102));
        assert_eq!(lines.concat(), token);
    }
}
