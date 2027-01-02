//! design: watch mode. The same strip works from 640 × 480 up. Give the
//! space below the radar to either the comparison or a single profile.

use super::{Action, HouseRow, Profile, Vision, WatchModel, Zoom};
use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{self, Point, Rect};
use crate::hud::{CompactHud, HudHit, Layout, RADAR, TouchAction, VIEW_BOX_INK, view_box_lines};
use crate::widget::{self, ScrollMetrics, Targets};

/// Draw the watch sidebar and its keyboard and pointer targets.
pub fn view(
    m: &WatchModel,
    size: (i32, i32),
    radar_image: Option<u32>,
    hover: Option<Point>,
) -> (DrawList, Targets<HudHit>) {
    let l = Layout::observer(size);
    let mut panel = Panel {
        d: DrawList::new(),
        t: Targets::new(),
        hover,
        area: Rect::new(
            l.bar.x + 7,
            l.radar.bottom() + 6,
            l.bar.w - 14,
            l.bar.h - l.radar.bottom() - 10,
        ),
    };
    let p = &mut panel;
    p.t.push_hit(l.map, HudHit::Map);
    p.d.fill(l.bar, colour::PANEL);
    p.d.fill(Rect::new(l.bar.x, 0, 1, l.bar.h), colour::ACCENT);
    widget::button(
        &mut p.d,
        l.options,
        "Options",
        hover.is_some_and(|q| l.options.contains(q)),
        true,
    );
    p.t.push(l.options, HudHit::Options);

    let selected = m.profile.as_ref().and_then(|pr| {
        let i = m
            .houses
            .iter()
            .position(|r| r.house == pr.house && !r.defeated)?;
        Some((pr, i, &m.houses[i]))
    });
    let radar = l.radar;
    p.d.fill(radar, colour::BACKDROP);
    p.d.frame(
        Rect::new(radar.x - 1, radar.y - 1, radar.w + 2, radar.h + 2),
        colour::EDGE,
    );
    if let Some(id) = radar_image {
        p.d.image(id, radar);
        crate::mod_hud::draw_radar_overlay(&mut p.d, radar, &m.radar_overlays);
        // spec: S-0410 claim 11 (the battlefield outline over the radar map)
        if let Some(b) = m.view_box {
            for (a, c) in view_box_lines(b, Point::new(radar.x, radar.y)) {
                p.d.line(a, c, VIEW_BOX_INK);
            }
        }
        if let Some((pr, _, row)) = selected
            && let Some(q) = pr.marker
        {
            let at = Rect::new(radar.x + q.x - 3, radar.y + q.y - 3, 7, 7);
            p.d.frame(at.intersect(&radar), colour::OUTLINE);
            p.d.frame(at.inset(1).intersect(&radar), colour::TEXT);
            p.d.fill(at.inset(2).intersect(&radar), ink(row));
        }
        p.t.push_hit(radar, HudHit::Radar);
    } else {
        p.d.text_centred(radar, "No radar", colour::DIM);
    }

    p.zoom(m.zoom);
    let title = p.row(23, 18);
    p.d.text_left(title, "OBSERVER", colour::ACCENT);
    if selected.is_some_and(|(pr, _, _)| !pr.following) {
        p.d.text_centred(
            Rect::new(title.x + 56, title.y, 42, title.h),
            "Free",
            colour::TEXT,
        );
    }
    let clock = format!("{:02}:{:02}", m.seconds / 60, m.seconds % 60);
    right(&mut p.d, title, &clock, colour::TEXT);
    // Below the normal 480-pixel minimum, reserve the camera and vision
    // controls first. Do not draw the inspector over a control.
    if !m.selected.is_empty() && p.area.h >= 172 + 48 {
        p.area.h = (p.area.h - 48).max(0);
        let y = p.area.bottom() + 3;
        let r = Rect::new(p.area.x, y, p.area.w, 45);
        p.d.fill(r, colour::BACKDROP);
        p.d.fill(Rect::new(r.x, r.y, 2, r.h), colour::ACCENT);
        for (i, s) in m.selected.iter().take(3).enumerate() {
            let line = Rect::new(r.x + 3, y + 1 + i as i32 * 14, r.w - 6, 14);
            p.d.text_left(line, s, if i == 0 { colour::ACCENT } else { colour::TEXT });
        }
    }
    if let Some((pr, i, row)) = selected {
        p.profile(
            pr,
            i,
            row,
            m.houses.iter().filter(|h| !h.defeated).count() > 1,
        );
    } else {
        p.roster(&m.houses);
    }
    (panel.d, panel.t)
}

/// Width of the collapsible landscape observer drawer (logical px).
const COMPACT_LANDSCAPE_DRAWER_W: i32 = 224;
/// Height of the compact observer top bar content (logical px).
const COMPACT_TOP_H: i32 = 42;
/// Height of the compact portrait observer bottom dock content (logical px).
const COMPACT_DOCK_H: i32 = 50;

/// Returns `(map, overlay_map, radar, bar)` for mobile watch mode so
/// [`Session::layout`] and [`view_compact`] share identical geometry.
pub fn compact_layout(size: (i32, i32), compact: CompactHud) -> (Rect, Rect, Rect, Rect) {
    let (w, h) = size;
    let safe = compact.safe.clamp_to(size);
    let inner_x = safe.left;
    let inner_r = (w - safe.right).max(inner_x + 1);
    let inner_w = inner_r - inner_x;
    let full_map = Rect::new(0, 0, w, h);
    let top_bottom = (safe.top + COMPACT_TOP_H).min(h);
    if geom::is_portrait(size) {
        let dock_y = (h - safe.bottom - COMPACT_DOCK_H).max(top_bottom);
        let sheet_h = (h - top_bottom - (h - dock_y) - 16).clamp(120, 232);
        let sheet_y = (dock_y - sheet_h).max(top_bottom);
        let bar = if compact.drawer_open {
            Rect::new(0, sheet_y, w, (dock_y - sheet_y).max(0))
        } else {
            Rect::new(0, dock_y, w, (h - dock_y).max(0))
        };
        let radar = if compact.radar_open {
            Rect::new(
                (inner_r - RADAR.0 - 8).max(inner_x + 4),
                top_bottom + 6,
                RADAR.0,
                RADAR.1,
            )
        } else {
            Rect::new(
                (inner_r - RADAR.0 - 8).max(inner_x + 4),
                top_bottom + 6,
                0,
                0,
            )
        };
        let bottom_clear = if compact.drawer_open { sheet_y } else { dock_y };
        let overlay = Rect::new(
            inner_x,
            top_bottom + 2,
            inner_w,
            (bottom_clear - top_bottom - 2).max(0),
        );
        (full_map, overlay, radar, bar)
    } else {
        let open = compact.is_drawer_open(size);
        let drawer_x = if open {
            (inner_r - COMPACT_LANDSCAPE_DRAWER_W).max(inner_x)
        } else {
            inner_r
        };
        let bar = if open {
            Rect::new(drawer_x, 0, (w - drawer_x).max(0), h)
        } else {
            Rect::new(0, 0, w, top_bottom)
        };
        let radar = if compact.radar_open {
            let rx = (drawer_x - RADAR.0 - 8).max(inner_x + 4);
            Rect::new(rx, top_bottom + 6, RADAR.0, RADAR.1)
        } else {
            Rect::new(
                (drawer_x - RADAR.0 - 8).max(inner_x + 4),
                top_bottom + 6,
                0,
                0,
            )
        };
        let overlay = Rect::new(
            inner_x,
            top_bottom + 2,
            (drawer_x - inner_x).max(0),
            (h - safe.bottom - top_bottom - 2).max(0),
        );
        (full_map, overlay, radar, bar)
    }
}

/// Draw the touch-friendly mobile watch overlay (full-screen battlefield,
/// safe-area inset top observer bar, floating radar, and collapsible scrollable
/// player cards / profile drawer).
pub fn view_compact(
    m: &WatchModel,
    size: (i32, i32),
    radar_image: Option<u32>,
    hover: Option<Point>,
    compact: CompactHud,
    scroll: i32,
) -> (DrawList, Targets<HudHit>, ScrollMetrics) {
    let (w, h) = size;
    let safe = compact.safe.clamp_to(size);
    let inner_x = safe.left;
    let inner_r = (w - safe.right).max(inner_x + 1);
    let inner_w = inner_r - inner_x;
    let (full_map, overlay, radar, bar) = compact_layout(size, compact);
    let top_bottom = (safe.top + COMPACT_TOP_H).min(h);
    let portrait = geom::is_portrait(size);

    let mut d = DrawList::new();
    let mut t = Targets::new();
    let mut metrics = ScrollMetrics::default();
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    t.push_hit(full_map, HudHit::Map);

    let selected = m.profile.as_ref().and_then(|pr| {
        let i = m
            .houses
            .iter()
            .position(|r| r.house == pr.house && !r.defeated)?;
        Some((pr, i, &m.houses[i]))
    });

    // 1. Top observer bar (full bleed top; stops left of landscape drawer when open)
    let top_right = if !portrait && compact.is_drawer_open(size) {
        bar.x
    } else {
        w
    };
    let top_bar = Rect::new(0, 0, top_right, top_bottom);
    d.fill(top_bar, [26, 29, 35, 240]);
    d.fill(
        Rect::new(0, top_bar.bottom() - 1, top_right, 1),
        colour::ACCENT,
    );
    t.push_hit(top_bar, HudHit::Touch(TouchAction::Panel));

    let ctrl_y = safe.top + 3;
    let ctrl_h = 36;
    let mut rx = if !portrait && compact.is_drawer_open(size) {
        bar.x - 6
    } else {
        inner_r - 6
    };

    // Right-aligned top bar buttons: [Menu], [Players] (landscape collapsed), [Radar], [+], [100%], [-]
    if portrait || !compact.is_drawer_open(size) {
        let menu_w = 54;
        rx -= menu_w;
        let mr = Rect::new(rx, ctrl_y, menu_w, ctrl_h);
        widget::button(&mut d, mr, "Menu", hot(mr), true);
        t.push(mr, HudHit::Options);
        rx -= 4;
    }
    if !portrait && !compact.is_drawer_open(size) {
        let pw = 62;
        rx -= pw;
        let pr = Rect::new(rx, ctrl_y, pw, ctrl_h);
        widget::button(&mut d, pr, "Players", hot(pr), true);
        t.push_hit(pr, HudHit::Touch(TouchAction::ToggleDrawer));
        rx -= 4;
    }
    let radar_w = 52;
    rx -= radar_w;
    let rr = Rect::new(rx, ctrl_y, radar_w, ctrl_h);
    widget::button(&mut d, rr, "Radar", hot(rr) || compact.radar_open, true);
    t.push_hit(rr, HudHit::Touch(TouchAction::ToggleRadar));
    rx -= 5;

    // Zoom controls: [-] [100%] [+] (36px tall)
    let plus_w = 36;
    rx -= plus_w;
    let plus_r = Rect::new(rx, ctrl_y, plus_w, ctrl_h);
    let can_in = m.zoom.percent < 100;
    widget::button(&mut d, plus_r, "+", can_in && hot(plus_r), can_in);
    if can_in {
        t.push(plus_r, HudHit::Watch(Action::ZoomIn));
    }
    rx -= 3;

    let pct_w = 44;
    rx -= pct_w;
    let pct_r = Rect::new(rx, ctrl_y, pct_w, ctrl_h);
    widget::button(
        &mut d,
        pct_r,
        &format!("{}%", m.zoom.percent),
        can_in && hot(pct_r),
        can_in,
    );
    if can_in {
        t.push(pct_r, HudHit::Watch(Action::ResetZoom));
    }
    rx -= 3;

    let minus_w = 36;
    rx -= minus_w;
    let minus_r = Rect::new(rx, ctrl_y, minus_w, ctrl_h);
    let can_out = m.zoom.stop.is_none();
    widget::button(&mut d, minus_r, "-", can_out && hot(minus_r), can_out);
    if can_out {
        t.push(minus_r, HudHit::Watch(Action::ZoomOut));
    }

    // Left title + clock inside remaining top-bar space
    let left_w = (rx - inner_x - 10).max(40);
    let clock = format!("{:02}:{:02}", m.seconds / 60, m.seconds % 60);
    if left_w >= 110 {
        let title = if selected.is_some_and(|(pr, _, _)| !pr.following) {
            "OBSERVER (Free)"
        } else {
            "OBSERVER"
        };
        d.text_left(
            Rect::new(inner_x + 8, safe.top + 5, left_w, 14),
            title,
            colour::ACCENT,
        );
        d.text_left(
            Rect::new(inner_x + 8, safe.top + 22, left_w, 14),
            &clock,
            colour::TEXT,
        );
    } else {
        d.text_left(
            Rect::new(inner_x + 6, safe.top + 5, left_w, 14),
            "OBS",
            colour::ACCENT,
        );
        d.text_left(
            Rect::new(inner_x + 6, safe.top + 22, left_w, 14),
            &clock,
            colour::TEXT,
        );
    }

    // 2. Floating radar overlay (when open)
    if compact.radar_open && !radar.is_empty() {
        let frame = Rect::new(radar.x - 2, radar.y - 2, radar.w + 4, radar.h + 4);
        d.fill(frame, [18, 20, 24, 238]);
        d.frame(frame, colour::ACCENT);
        d.fill(radar, colour::BACKDROP);
        if let Some(id) = radar_image {
            d.image(id, radar);
            crate::mod_hud::draw_radar_overlay(&mut d, radar, &m.radar_overlays);
            if let Some(b) = m.view_box {
                for (a, c) in view_box_lines(b, Point::new(radar.x, radar.y)) {
                    d.line(a, c, VIEW_BOX_INK);
                }
            }
            if let Some((pr, _, row)) = selected
                && let Some(q) = pr.marker
            {
                let at = Rect::new(radar.x + q.x - 3, radar.y + q.y - 3, 7, 7);
                d.frame(at.intersect(&radar), colour::OUTLINE);
                d.frame(at.inset(1).intersect(&radar), colour::TEXT);
                d.fill(at.inset(2).intersect(&radar), ink(row));
            }
            t.push_hit(radar, HudHit::Radar);
        } else {
            d.text_centred(radar, "No radar", colour::DIM);
            t.push_hit(radar, HudHit::Touch(TouchAction::ToggleRadar));
        }
    }

    // 3. Selected unit inspector toast card (bottom-left of unobstructed map)
    if !m.selected.is_empty() && overlay.h >= 60 {
        let card_w = (overlay.w - 16).clamp(160, 236);
        let card = Rect::new(overlay.x + 8, overlay.bottom() - 58, card_w, 52);
        d.fill(card, [22, 25, 31, 238]);
        d.frame(card, colour::ACCENT);
        d.fill(Rect::new(card.x, card.y, 3, card.h), colour::ACCENT);
        t.push_hit(card, HudHit::Touch(TouchAction::Panel));
        for (i, s) in m.selected.iter().take(3).enumerate() {
            if i == 0 {
                let line = Rect::new(card.x + 8, card.y + 3, card.w - 12, 18);
                d.text_left_med(line, s, colour::ACCENT);
            } else {
                let line = Rect::new(
                    card.x + 8,
                    card.y + 22 + (i as i32 - 1) * 14,
                    card.w - 12,
                    14,
                );
                d.text_left(line, s, colour::TEXT);
            }
        }
    }

    // 4. Portrait bottom observer dock + expandable scrollable sheet, OR landscape right drawer
    if portrait {
        let dock_y = (h - safe.bottom - COMPACT_DOCK_H).max(top_bottom);
        if compact.drawer_open && bar.h >= 60 {
            d.fill(bar, [28, 31, 37, 246]);
            d.fill(Rect::new(bar.x, bar.y, bar.w, 1), colour::ACCENT);
            t.push_hit(bar, HudHit::Touch(TouchAction::Panel));
            let content = Rect::new(inner_x + 8, bar.y + 6, inner_w - 16, (bar.h - 10).max(0));
            metrics =
                draw_compact_observer_content(&mut d, &mut t, content, m, selected, hover, scroll);
        }
        // Persistent bottom dock: [All] [P1..P4] [+N] [List/Hide] (all 42px tall)
        let dock = Rect::new(0, dock_y, w, (h - dock_y).max(0));
        d.fill(dock, [26, 29, 35, 246]);
        d.fill(Rect::new(0, dock.y, w, 1), colour::ACCENT);
        t.push_hit(dock, HudHit::Touch(TouchAction::Panel));

        let by = dock_y + 4;
        let bh = 42;
        let all_w = 46;
        let all_r = Rect::new(inner_x + 6, by, all_w, bh);
        let all_on = selected.is_none();
        widget::button(&mut d, all_r, "All", hot(all_r) || all_on, true);
        if all_on {
            d.fill(
                Rect::new(all_r.x, all_r.bottom() - 3, all_r.w, 3),
                colour::ACCENT,
            );
        }
        t.push(all_r, HudHit::Watch(Action::Overview));

        let tog_w = 48;
        let tog_r = Rect::new(inner_r - 6 - tog_w, by, tog_w, bh);
        draw_watch_drawer_button(&mut d, tog_r, compact.drawer_open, hot(tog_r));
        t.push_hit(tog_r, HudHit::Touch(TouchAction::ToggleDrawer));

        let mid_x = all_r.right() + 5;
        let mid_w = (tog_r.x - 5 - mid_x).max(0);
        let total = m.houses.len();
        if total > 0 && mid_w >= 40 {
            let gap = 4;
            let overflow = total > 5;
            let more_w = if overflow { 42 } else { 0 };
            let avail_w = if overflow {
                (mid_w - more_w - gap).max(0)
            } else {
                mid_w
            };
            let max_tabs = if overflow { 4 } else { total };
            let mut indices: Vec<usize> = (0..total.min(max_tabs)).collect();
            if overflow
                && let Some((_, sel_idx, _)) = selected
                && !indices.contains(&sel_idx)
                && let Some(last) = indices.last_mut()
            {
                *last = sel_idx;
            }
            let shown_n = indices.len().max(1);
            let pw = ((avail_w - gap * (shown_n as i32 - 1)) / shown_n as i32).max(36);
            for (slot, &i) in indices.iter().enumerate() {
                let hr = &m.houses[i];
                let pr = Rect::new(mid_x + slot as i32 * (pw + gap), by, pw, bh);
                if pr.right() > mid_x + avail_w + 1 {
                    break;
                }
                let on = selected.is_some_and(|(_, idx, _)| idx == i);
                let enabled = !hr.defeated;
                widget::button(&mut d, pr, "", enabled && (hot(pr) || on), enabled);
                d.fill(Rect::new(pr.x + 2, pr.y + 3, 4, pr.h - 6), ink(hr));
                let lbl = if pw >= 74 {
                    format!("{} {}", i + 1, hr.name)
                } else {
                    format!("P{}", i + 1)
                };
                let text_r = Rect::new(pr.x + 8, pr.y, (pr.w - 10).max(16), pr.h);
                let ink_txt = if !enabled {
                    colour::DIM
                } else if on {
                    colour::ACCENT
                } else {
                    colour::TEXT
                };
                if font::text_width(&lbl) * 3 / 2 <= text_r.w {
                    d.text_centred_med(text_r, &lbl, ink_txt);
                } else if font::text_width(&lbl) <= text_r.w {
                    d.text_centred(text_r, &lbl, ink_txt);
                } else {
                    d.text_left(text_r, &lbl, ink_txt);
                }
                if on {
                    d.fill(Rect::new(pr.x, pr.bottom() - 3, pr.w, 3), colour::ACCENT);
                }
                if enabled {
                    t.push(pr, HudHit::Watch(Action::Profile(hr.house)));
                }
            }
            if overflow {
                let more_r = Rect::new(tog_r.x - 5 - more_w, by, more_w, bh);
                let rest = total.saturating_sub(indices.len());
                let lbl = format!("+{rest}");
                widget::button(
                    &mut d,
                    more_r,
                    &lbl,
                    hot(more_r) || compact.drawer_open,
                    true,
                );
                t.push_hit(more_r, HudHit::Touch(TouchAction::WatchOverflow));
            }
        }
    } else if compact.is_drawer_open(size) {
        // Landscape collapsible right observer panel
        d.fill(bar, [28, 31, 37, 244]);
        d.fill(Rect::new(bar.x, 0, 1, bar.h), colour::ACCENT);
        t.push_hit(bar, HudHit::Touch(TouchAction::Panel));

        let cx = bar.x + 8;
        let cw = (inner_r - cx - 6).max(120);
        let top_y = safe.top + 3;
        let hide_w = (cw - 6) / 2;
        let hide_r = Rect::new(cx, top_y, hide_w, 36);
        let menu_r = Rect::new(hide_r.right() + 6, top_y, cw - hide_w - 6, 36);
        widget::button(&mut d, hide_r, "Hide >", hot(hide_r), true);
        t.push_hit(hide_r, HudHit::Touch(TouchAction::ToggleDrawer));
        widget::button(&mut d, menu_r, "Menu", hot(menu_r), true);
        t.push(menu_r, HudHit::Options);

        let content_y = hide_r.bottom() + 6;
        let content = Rect::new(cx, content_y, cw, (h - safe.bottom - content_y - 4).max(0));
        metrics =
            draw_compact_observer_content(&mut d, &mut t, content, m, selected, hover, scroll);
    }

    (d, t, metrics)
}

/// Draws the Watch portrait bottom-dock drawer toggle button with a bold chevron
/// and `"List"` / `"Hide"` label.
fn draw_watch_drawer_button(d: &mut DrawList, r: Rect, open: bool, hot: bool) {
    widget::button_scaled(d, r, "", open || hot, true, 1);
    let ink = if open { colour::ACCENT } else { colour::TEXT };
    let cx = r.x + r.w / 2;
    let cy = r.y + 11;
    let (tip_y, wing_y) = if open {
        (cy + 3, cy - 2)
    } else {
        (cy - 3, cy + 2)
    };
    d.line((cx - 5, wing_y), (cx, tip_y), ink);
    d.line((cx, tip_y), (cx + 5, wing_y), ink);
    d.line((cx - 5, wing_y + 1), (cx, tip_y + 1), ink);
    d.line((cx, tip_y + 1), (cx + 5, wing_y + 1), ink);
    let lbl = if open { "Hide" } else { "List" };
    d.text_centred(Rect::new(r.x, r.y + 21, r.w, r.h - 24), lbl, ink);
    if open {
        d.fill(Rect::new(r.x, r.bottom() - 3, r.w, 3), colour::ACCENT);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_watch_btn(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    hover: Option<Point>,
    viewport: Option<Rect>,
    r: Rect,
    label: &str,
    action: Action,
    on: bool,
    enabled: bool,
) {
    let is_hot = hover.is_some_and(|p| viewport.is_none_or(|vp| vp.contains(p)) && r.contains(p));
    widget::button(d, r, label, enabled && (is_hot || on), enabled);
    if on {
        d.fill(r.inset(1), colour::ACCENT);
        d.text_centred_med(r, label, colour::BACKDROP);
    }
    if enabled {
        if let Some(vp) = viewport {
            t.push_scrolled(r, vp, HudHit::Watch(action));
        } else {
            t.push(r, HudHit::Watch(action));
        }
    }
}

fn draw_compact_observer_content(
    d: &mut DrawList,
    t: &mut Targets<HudHit>,
    area: Rect,
    m: &WatchModel,
    selected: Option<(&Profile, usize, &HouseRow)>,
    hover: Option<Point>,
    scroll: i32,
) -> ScrollMetrics {
    if area.w <= 0 || area.h <= 0 {
        return ScrollMetrics::default();
    }

    if let Some((pr, i, hr)) = selected {
        let cycle = m.houses.iter().filter(|h| !h.defeated).count() > 1;
        let content_h = 36 + 6 + 28 + 4 + 36 + 6 + 36 + 8 + 3 * 18 + 6;
        let metrics = ScrollMetrics {
            viewport: area,
            content_h,
        };
        let scroll = metrics.clamp(scroll);
        let bar_w = if metrics.overflows() { 6 } else { 0 };
        let cw = (area.w - bar_w - if bar_w > 0 { 4 } else { 0 }).max(80);
        let mut body = DrawList::new();
        let mut y = area.y - scroll;

        // Nav row: [<] [All players] [>] (36px tall)
        let nav_h = 36;
        let arrow_w = 36;
        let mid_w = (cw - 2 * arrow_w - 8).max(60);
        draw_compact_watch_btn(
            &mut body,
            t,
            hover,
            Some(area),
            Rect::new(area.x, y, arrow_w, nav_h),
            "<",
            Action::Cycle(false),
            false,
            cycle,
        );
        draw_compact_watch_btn(
            &mut body,
            t,
            hover,
            Some(area),
            Rect::new(area.x + arrow_w + 4, y, mid_w, nav_h),
            "All players",
            Action::Overview,
            false,
            true,
        );
        draw_compact_watch_btn(
            &mut body,
            t,
            hover,
            Some(area),
            Rect::new(area.x + cw - arrow_w, y, arrow_w, nav_h),
            ">",
            Action::Cycle(true),
            false,
            cycle,
        );
        y += nav_h + 6;

        // Player header band
        let hdr = Rect::new(area.x, y, cw, 28);
        body.fill(hdr, colour::BACKDROP);
        body.fill(Rect::new(hdr.x, hdr.y, 4, hdr.h), ink(hr));
        let title = format!("{}  {}", i + 1, hr.name);
        let money = format!("$ {}", number(hr.credits, 56));
        body.text_left_med(
            Rect::new(hdr.x + 8, hdr.y, (hdr.w - 86).max(40), hdr.h),
            &title,
            colour::TEXT,
        );
        body.text_right_med(hdr, &money, colour::ACCENT);
        y += 32;

        // Follow / Home row (36px tall)
        let half = (cw - 6) / 2;
        let follow_lbl = if pr.following { "Following" } else { "Follow" };
        draw_compact_watch_btn(
            &mut body,
            t,
            hover,
            Some(area),
            Rect::new(area.x, y, half, 36),
            follow_lbl,
            Action::Follow,
            pr.following,
            true,
        );
        draw_compact_watch_btn(
            &mut body,
            t,
            hover,
            Some(area),
            Rect::new(area.x + half + 6, y, cw - half - 6, 36),
            "Home",
            Action::Home,
            false,
            true,
        );
        y += 42;

        // Vision mode row: All / Player / Fog (36px tall)
        let gap = 4;
        let third = (cw - gap * 2) / 3;
        for (k, (mode, label)) in [
            (Vision::All, "All"),
            (Vision::Player, "Player"),
            (Vision::Fog, "Fog"),
        ]
        .into_iter()
        .enumerate()
        {
            let rx = area.x + k as i32 * (third + gap);
            let rw = if k == 2 { area.x + cw - rx } else { third };
            draw_compact_watch_btn(
                &mut body,
                t,
                hover,
                Some(area),
                Rect::new(rx, y, rw, 36),
                label,
                Action::Vision(mode),
                mode == pr.vision,
                true,
            );
        }
        y += 44;

        // Compact live summary lines
        for (label, val, col) in [
            (
                "Forces",
                format!("{} units, {} bldgs", hr.forces.units(), hr.forces.buildings),
                colour::TEXT,
            ),
            (
                "Kills / Lost",
                format!("{} / {}", hr.stats.kills, hr.stats.losses),
                colour::TEXT,
            ),
            (
                if hr.low_power { "Low power" } else { "Power" },
                format!("{}/{}", hr.power.0, hr.power.1),
                if hr.low_power {
                    colour::BAD
                } else {
                    colour::TEXT
                },
            ),
        ] {
            let r = Rect::new(area.x, y, cw, 16);
            body.text_left(r, label, colour::DIM);
            right(&mut body, r, &val, col);
            y += 18;
        }
        d.clipped(area, body);
        widget::scroll_fades(d, metrics, scroll);
        if bar_w > 0 {
            widget::scrollbar_metrics(
                d,
                Rect::new(area.right() - bar_w, area.y + 2, bar_w, (area.h - 4).max(0)),
                metrics,
                scroll,
            );
        }
        return metrics;
    }

    // Overview: fixed title + scrollable player cards (supports 5–8+ players cleanly)
    let hdr_h = 18;
    d.text_left(
        Rect::new(area.x, area.y, area.w, hdr_h),
        "Tap a player to follow",
        colour::ACCENT,
    );
    let list_vp = Rect::new(
        area.x,
        area.y + hdr_h + 2,
        area.w,
        (area.h - hdr_h - 2).max(0),
    );
    let card_h = 48;
    let gap = 6;
    let hint_h = 18;
    let content_h = m.houses.len() as i32 * (card_h + gap) + hint_h;
    let metrics = ScrollMetrics {
        viewport: list_vp,
        content_h,
    };
    let scroll = metrics.clamp(scroll);
    let bar_w = if metrics.overflows() { 6 } else { 0 };
    let cw = (list_vp.w - bar_w - if bar_w > 0 { 4 } else { 0 }).max(80);
    let hot_in = |r: Rect| hover.is_some_and(|p| list_vp.contains(p) && r.contains(p));
    let max = m
        .houses
        .iter()
        .filter(|h| !h.defeated)
        .map(|h| h.forces.units())
        .max()
        .unwrap_or(0);

    let mut body = DrawList::new();
    let mut y = list_vp.y - scroll;
    for (i, hr) in m.houses.iter().enumerate() {
        let r = Rect::new(list_vp.x, y, cw, card_h);
        if r.bottom() >= list_vp.y && r.y <= list_vp.bottom() {
            let enabled = !hr.defeated;
            let is_hot = enabled && hot_in(r);
            body.fill(
                r,
                if is_hot {
                    colour::HOT
                } else {
                    colour::BACKDROP
                },
            );
            body.frame(r, if is_hot { colour::ACCENT } else { colour::EDGE });
            body.fill(Rect::new(r.x, r.y, 4, r.h), ink(hr));
            let top_r = Rect::new(r.x + 8, r.y + 3, r.w - 12, 20);
            let name = format!("{}  {}", i + 1, hr.name);
            let money = if hr.defeated {
                "defeated".to_string()
            } else {
                format!("$ {}", number(hr.credits, 56))
            };
            body.text_left_med(
                Rect::new(top_r.x, top_r.y, (top_r.w - 82).max(40), top_r.h),
                &name,
                if enabled { colour::TEXT } else { colour::DIM },
            );
            body.text_right_med(
                top_r,
                &money,
                if enabled { colour::ACCENT } else { colour::DIM },
            );
            let sub_r = Rect::new(r.x + 8, r.y + 24, r.w - 12, 14);
            let sub = format!(
                "Units {}   Kills {}   Lost {}",
                hr.forces.units(),
                hr.stats.kills,
                hr.stats.losses
            );
            body.text_left(sub_r, &sub, colour::DIM);
            let bar = Rect::new(r.x + 4, r.bottom() - 4, r.w - 4, 3);
            body.fill(bar, colour::RAISED);
            if enabled && max > 0 {
                let bw = (i64::from(hr.forces.units()) * i64::from(bar.w) / i64::from(max)) as i32;
                body.fill(Rect::new(bar.x, bar.y, bw, bar.h), ink(hr));
            }
            if enabled {
                t.push_scrolled(r, list_vp, HudHit::Watch(Action::Profile(hr.house)));
            }
        }
        y += card_h + gap;
    }
    body.text_left(
        Rect::new(list_vp.x, y, cw, 14),
        "Pinch to zoom, tap a unit to inspect",
        colour::DIM,
    );

    d.clipped(list_vp, body);
    widget::scroll_fades(d, metrics, scroll);
    if bar_w > 0 {
        widget::scrollbar_metrics(
            d,
            Rect::new(
                list_vp.right() - bar_w,
                list_vp.y + 2,
                bar_w,
                (list_vp.h - 4).max(0),
            ),
            metrics,
            scroll,
        );
    }
    metrics
}

struct Panel {
    d: DrawList,
    t: Targets<HudHit>,
    hover: Option<Point>,
    area: Rect,
}

fn ink(row: &HouseRow) -> Rgba {
    let [r, g, b] = row.colour;
    [r, g, b, 255]
}

fn right(d: &mut DrawList, r: Rect, s: &str, colour: Rgba) {
    d.text(
        r.right() - font::text_width(s) - 3,
        r.y + (r.h - 7) / 2,
        s,
        colour,
        r,
    );
}

/// Keep signs and the most significant digits when a full number won't fit.
fn number(n: i32, width: i32) -> String {
    let full = n.to_string();
    if font::text_width(&full) <= width {
        return full;
    }
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")] {
        if n.unsigned_abs() >= unit as u32 {
            let digit = (n % unit).abs() / (unit / 10);
            let short = format!("{}.{digit}{suffix}", n / unit);
            return if digit != 0 && font::text_width(&short) <= width {
                short
            } else {
                format!("{}{suffix}", n / unit)
            };
        }
    }
    full
}

fn segment(r: Rect, index: i32, count: i32) -> Rect {
    let left = index * r.w / count;
    Rect::new(r.x + left, r.y, (index + 1) * r.w / count - left - 2, r.h)
}

impl Panel {
    fn row(&self, dy: i32, height: i32) -> Rect {
        Rect::new(self.area.x, self.area.y + dy, self.area.w, height)
    }

    fn hot(&self, r: Rect) -> bool {
        self.hover.is_some_and(|p| r.contains(p))
    }

    fn button(&mut self, r: Rect, label: &str, action: Action, on: bool, enabled: bool) {
        let hot = self.hot(r);
        widget::button(&mut self.d, r, label, hot, enabled);
        if on {
            self.d.fill(r.inset(1), colour::ACCENT);
            self.d.text_centred(r, label, colour::BACKDROP);
        }
        if enabled {
            self.t.push(r, HudHit::Watch(action));
        }
    }

    fn zoom(&mut self, zoom: Zoom) {
        let r = self.row(0, 20);
        self.d.text_left(
            Rect::new(r.x, r.y, 50, r.h),
            zoom.stop.unwrap_or("Zoom"),
            colour::DIM,
        );
        let button = |dx, w| Rect::new(r.x + dx, r.y, w, r.h);
        self.button(
            button(50, 27),
            "-",
            Action::ZoomOut,
            false,
            zoom.stop.is_none(),
        );
        self.button(
            button(79, 45),
            &format!("{}%", zoom.percent),
            Action::ResetZoom,
            false,
            zoom.percent < 100,
        );
        self.button(
            button(126, 28),
            "+",
            Action::ZoomIn,
            false,
            zoom.percent < 100,
        );
    }

    fn name(&mut self, r: Rect, i: usize, h: &HouseRow) {
        let text = if h.defeated {
            colour::DIM
        } else {
            colour::TEXT
        };
        self.d.fill(Rect::new(r.x, r.y, 3, r.h), ink(h));
        self.d.text_centred(
            Rect::new(r.x + 4, r.y, 14, r.h),
            &(i + 1).to_string(),
            colour::ACCENT,
        );
        let details = if h.defeated {
            "defeated".into()
        } else {
            format!("$ {}", number(h.credits, 49))
        };
        let width = font::text_width(&details) + 6;
        let label = Rect::new(r.x + 17, r.y, r.w - width - 17, r.h);
        self.d.text_left(label, &h.name, text);
        right(&mut self.d, r, &details, text);
    }

    fn roster(&mut self, rows: &[HouseRow]) {
        let title = self.row(41, 15);
        self.d.text_left(title, "Player profiles", colour::TEXT);
        right(
            &mut self.d,
            title,
            &format!("1-{}", rows.len()),
            colour::DIM,
        );
        let top = title.bottom() + 2;
        let slots = rows.len().max(1) as i32;
        let pitch = ((self.area.bottom() - top) / slots).clamp(14, 72);
        let large = pitch >= 48;
        let max = rows
            .iter()
            .filter(|h| !h.defeated)
            .map(|h| h.forces.units())
            .max()
            .unwrap_or(0);
        for (i, h) in rows.iter().enumerate() {
            let r = Rect::new(self.area.x, top + i as i32 * pitch, self.area.w, pitch - 2);
            if r.bottom() > self.area.bottom() {
                break;
            }
            let hot = !h.defeated && self.hot(r);
            self.d
                .fill(r, if hot { colour::HOT } else { colour::BACKDROP });
            self.name(Rect::new(r.x, r.y, r.w, if large { 19 } else { 12 }), i, h);
            if pitch >= 28 {
                self.comparison(r, h, pitch);
            }
            let bar = Rect::new(r.x, r.bottom() - 2, r.w, 2);
            self.d.fill(bar, colour::RAISED);
            if !h.defeated {
                if max > 0 {
                    let w = (i64::from(h.forces.units()) * i64::from(r.w) / i64::from(max)) as i32;
                    self.d.fill(Rect::new(bar.x, bar.y, w, bar.h), ink(h));
                }
                if hot {
                    self.d.frame(r, colour::ACCENT);
                }
                self.t.push(r, HudHit::Watch(Action::Profile(h.house)));
            }
        }
        for (i, tip) in [
            "Bars compare unit counts",
            "Pick a player to follow",
            "Click a unit to inspect",
        ]
        .into_iter()
        .enumerate()
        {
            let line = Rect::new(
                self.area.x,
                top + slots * pitch + 6 + i as i32 * 14,
                self.area.w,
                14,
            );
            if line.bottom() <= self.area.bottom() {
                self.d.text_left(line, tip, colour::DIM);
            }
        }
    }

    fn comparison(&mut self, r: Rect, h: &HouseRow, pitch: i32) {
        let fields = [
            ("Units", h.forces.units()),
            ("Kills", h.stats.kills),
            ("Lost", h.stats.losses),
        ];
        for (n, (label, value)) in fields.into_iter().enumerate() {
            let col = segment(r, n as i32, 3);
            let text = if h.defeated {
                colour::DIM
            } else {
                colour::TEXT
            };
            if pitch >= 48 {
                self.d
                    .text_centred(Rect::new(col.x, r.y + 19, col.w, 11), label, colour::DIM);
                self.d.text_centred(
                    Rect::new(col.x, r.y + 30, col.w, 12),
                    &number(value, col.w - 3),
                    text,
                );
            } else {
                let value = number(value, col.w - 5 - font::text_width(label));
                let mut line = format!("{label} {value}");
                if font::text_width(&line) > col.w - 2 {
                    line = format!("{} {value}", &label[..1]);
                }
                self.d
                    .text_centred(Rect::new(col.x, r.y + 12, col.w, 11), &line, colour::DIM);
            }
        }
        if pitch >= 62 {
            let info = Rect::new(r.x + 1, r.y + 43, r.w - 2, 12);
            self.d.text_left(
                info,
                &format!("Bldgs {}", number(h.forces.buildings, 29)),
                colour::DIM,
            );
            let power = if h.low_power {
                "Low power".into()
            } else {
                format!("Pwr {}/{}", number(h.power.0, 26), number(h.power.1, 26))
            };
            right(
                &mut self.d,
                info,
                &power,
                if h.low_power {
                    colour::BAD
                } else {
                    colour::DIM
                },
            );
        }
        if pitch >= 72 {
            let line = Rect::new(r.x + 1, r.y + 55, r.w - 2, 12);
            let order = h.activity.filter(|_| !h.defeated).unwrap_or_default();
            let name = Rect::new(line.x, line.y, line.w - font::text_width(order) - 6, line.h);
            self.d.text_left(name, &h.country, colour::DIM);
            right(&mut self.d, line, order, colour::ACCENT);
        }
    }

    fn profile(&mut self, p: &Profile, i: usize, h: &HouseRow, cycle: bool) {
        let nav = self.row(42, 19);
        self.button(
            Rect::new(nav.x, nav.y, 25, nav.h),
            "<",
            Action::Cycle(false),
            false,
            cycle,
        );
        self.button(
            Rect::new(nav.x + 27, nav.y, 100, nav.h),
            "0  All players",
            Action::Overview,
            false,
            true,
        );
        self.button(
            Rect::new(nav.right() - 25, nav.y, 25, nav.h),
            ">",
            Action::Cycle(true),
            false,
            cycle,
        );
        let name = self.row(65, 18);
        self.d.fill(name, colour::BACKDROP);
        self.name(name, i, h);
        let country = self.row(83, 14);
        let team = h
            .team
            .map_or_else(|| "Solo".into(), |n| format!("Team {n}"));
        self.d.text_left(
            Rect::new(country.x, country.y, country.w - 46, country.h),
            &h.country,
            colour::DIM,
        );
        right(&mut self.d, country, &team, colour::DIM);
        let r = self.row(100, 19);
        let follow = if p.following { "Following" } else { "Follow" };
        self.button(segment(r, 0, 2), follow, Action::Follow, p.following, true);
        self.button(segment(r, 1, 2), "Home", Action::Home, false, true);
        let order = self.row(120, 15);
        self.d.text_left(order, "Orders", colour::DIM);
        right(
            &mut self.d,
            order,
            h.activity.unwrap_or("None recent"),
            colour::TEXT,
        );
        let r = self.row(137, 19);
        for (k, (mode, label)) in [
            (Vision::All, "All"),
            (Vision::Player, "Player"),
            (Vision::Fog, "Fog"),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                segment(r, k as i32, 3),
                label,
                Action::Vision(mode),
                mode == p.vision,
                true,
            );
        }
        let vision = match p.vision {
            Vision::All => "All terrain and forces",
            Vision::Player => "Player's explored map",
            Vision::Fog => "Live sight, dim beyond",
        };
        self.d.text_centred(self.row(157, 15), vision, colour::DIM);

        let ledger = self.row(175, 74);
        if ledger.bottom() > self.area.bottom() {
            return;
        }
        self.d.fill(ledger, colour::BACKDROP);
        let power = format!("{} / {}", number(h.power.0, 29), number(h.power.1, 29));
        let r = self.row(176, 14);
        self.d.text_left(
            r,
            if h.low_power {
                "Low power"
            } else {
                "Power / Use"
            },
            if h.low_power {
                colour::BAD
            } else {
                colour::DIM
            },
        );
        right(&mut self.d, r, &power, colour::TEXT);
        for (n, (label, a, b)) in [
            ("Inf / Vehicles", h.forces.infantry, h.forces.vehicles),
            ("Air / Bldgs", h.forces.aircraft, h.forces.buildings),
            ("Kills / Lost", h.stats.kills, h.stats.losses),
            ("Built / Live pts", h.built, h.stats.score),
        ]
        .into_iter()
        .enumerate()
        {
            let r = self.row(190 + n as i32 * 14, 14);
            self.d.text_left(r, label, colour::DIM);
            let width = (r.w - 10 - font::text_width(label) - font::text_width(" / ")) / 2;
            let line = format!("{} / {}", number(a, width), number(b, width));
            right(&mut self.d, r, &line, colour::TEXT);
        }
        self.production(p, ink(h));
    }

    fn production(&mut self, p: &Profile, tint: Rgba) {
        let heading = self.row(252, 17);
        if heading.bottom() + 19 > self.area.bottom() {
            return;
        }
        self.d.text_left(heading, "Production", colour::ACCENT);
        let y = heading.bottom() + 2;
        let per_page = ((self.area.bottom() - y) / 17).max(1) as usize;
        let pages = p.lines.len().div_ceil(per_page);
        let page = p.page.min(pages.saturating_sub(1));
        if pages > 1 {
            let r = Rect::new(heading.right() - 65, heading.y, 65, heading.h);
            let label = format!("{}/{}  >", page + 1, pages);
            self.button(r, &label, Action::NextPage(pages), false, true);
        } else if pages == 0 {
            right(&mut self.d, heading, "Idle", colour::DIM);
        }
        for (i, line) in p
            .lines
            .iter()
            .skip(page * per_page)
            .take(per_page)
            .enumerate()
        {
            let r = Rect::new(self.area.x, y + i as i32 * 17, self.area.w, 14);
            let state = line
                .status
                .map_or_else(|| format!("{}%", line.percent), str::to_owned);
            let status = if line.queued > 0 {
                format!("{state} +{}", line.queued)
            } else {
                state
            };
            let name = Rect::new(r.x, r.y, r.w - font::text_width(&status) - 5, r.h);
            self.d.text_left(name, &line.name, colour::TEXT);
            right(
                &mut self.d,
                r,
                &status,
                if line.status.is_some() {
                    colour::ACCENT
                } else {
                    colour::DIM
                },
            );
            let bar = Rect::new(r.x, r.bottom(), r.w, 2);
            self.d.fill(bar, colour::RAISED);
            self.d
                .fill(Rect::new(bar.x, bar.y, bar.w * line.percent / 100, 2), tint);
        }

        let y = y + p.lines.len().min(per_page) as i32 * 17 + 5;
        if p.units.is_empty() || y + 31 > self.area.bottom() {
            return;
        }
        let title = Rect::new(self.area.x, y, self.area.w, 17);
        self.d.text_left(title, "Top unit types", colour::ACCENT);
        for (i, (name, count)) in p.units.iter().enumerate() {
            let r = Rect::new(title.x, title.bottom() + i as i32 * 14, title.w, 14);
            if r.bottom() > self.area.bottom() {
                break;
            }
            let n = number(*count, 36);
            let left = Rect::new(r.x, r.y, r.w - font::text_width(&n) - 6, r.h);
            self.d.text_left(left, name, colour::TEXT);
            right(&mut self.d, r, &n, colour::TEXT);
        }
    }
}
