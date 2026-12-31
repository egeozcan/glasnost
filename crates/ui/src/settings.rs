//! The settings screen (our own layout): volumes, scroll speed, display
//! scale, captions, the house colour choice, the tooltip option, touchpad
//! scrolling and the key bindings. It only
//! draws the values it is given and reports what was clicked; what they
//! mean and where they are stored is the client's (`glasnost-app`,
//! `settings`).

use crate::draw::{DrawList, colour};
use crate::geom::{self, Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};

/// A stepped value row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// Sound-effects volume.
    Sound,
    /// Announcement (voice) volume.
    Voices,
    /// Music volume.
    Music,
    /// Scroll speed.
    Scroll,
    /// Display scale of the whole game picture (Auto, 1x, 2x, 3x).
    Display,
    /// Size of the interface (the sidebar and the menus).
    Scale,
    /// Presentation-only enhanced visuals (HD voxels, 24-bit lighting, HiDPI effects).
    Enhanced,
    /// 2D sprite/tile scaling filter (Crisp, Sharp, xBRZ 2x).
    SpriteFilter,
    /// Captions for announcements, on or off.
    Captions,
    /// House colours for colour-blind players, on or off.
    Colours,
    /// The tooltip option: name tips over the battlefield, on or off.
    ToolTips,
    /// Touchpad scrolling, on or off (our own addition).
    Touchpad,
}

/// All rows in the order drawn.
pub const ROWS: [Row; 12] = [
    Row::Sound,
    Row::Voices,
    Row::Music,
    Row::Scroll,
    // design: readable text and display scale (lead's request 2026-11-10): the display scale's row above the interface size's
    Row::Display,
    Row::Scale,
    Row::Enhanced,
    Row::SpriteFilter,
    Row::Captions,
    Row::Colours,
    Row::ToolTips,
    Row::Touchpad,
];

/// A target of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsHit {
    /// A step of a value row: -1 lower, +1 higher.
    Step(Row, i32),
    /// Start rebinding the binding at this index.
    Rebind(usize),
    /// Toggle the collapsible desktop keyboard bindings section on touch.
    ToggleKeys,
    /// Restore every setting to its default.
    Reset,
    /// Leave the screen.
    Back,
}

/// What the screen shows.
pub struct Page<'a> {
    /// The value text of each row, in [`ROWS`] order.
    pub values: [String; 12],
    /// Each rebindable action and the key it has now.
    pub bindings: Vec<(String, String)>,
    /// The binding waiting for a key press.
    pub rebinding: Option<usize>,
    /// Keys that cannot be rebound: label and key.
    pub fixed: Vec<(String, String)>,
    /// A line about the last change (a refusal or a storage problem).
    pub note: &'a str,
    /// Whether the user is on a touch/mobile screen (shows the touch guide
    /// first and collapses desktop keybindings behind a disclosure toggle).
    pub touch_mode: bool,
    /// Whether desktop keybindings are currently expanded in `touch_mode`.
    pub show_keys: bool,
}

fn label(r: Row) -> &'static str {
    match r {
        Row::Sound => "Sound effects",
        Row::Voices => "Voices",
        Row::Music => "Music",
        Row::Scroll => "Scroll speed",
        // design: readable text and display scale (lead's request 2026-11-10): "Display scale" now names the whole picture's factor; the interface-only scale is "Interface size"
        Row::Display => "Display scale",
        Row::Scale => "Interface size",
        Row::Enhanced => "Enhanced visuals",
        Row::SpriteFilter => "Sprite filter",
        Row::Captions => "Captions",
        Row::Colours => "Colour-blind houses",
        Row::ToolTips => "Name tips",
        Row::Touchpad => "Touchpad scrolling",
    }
}

/// Draws the screen and lays out its targets: the values on the left, the
/// keys on the right, Reset and Back below.
pub fn view(
    size: (i32, i32),
    page: &Page<'_>,
    hover: Option<Point>,
) -> (DrawList, Targets<SettingsHit>) {
    let (d, t, _) = view_scrolled(size, page, hover, 0);
    (d, t)
}

/// Draws the settings screen with vertical `scroll` (used on compact
/// viewports), returning scroll bounds alongside the draw list and targets.
pub fn view_scrolled(
    size: (i32, i32),
    page: &Page<'_>,
    hover: Option<Point>,
    scroll: i32,
) -> (DrawList, Targets<SettingsHit>, ScrollMetrics) {
    view_safe(size, SafeArea::ZERO, page, hover, scroll)
}

/// Draws the settings screen with vertical `scroll` and device `safe` insets.
pub fn view_safe(
    size: (i32, i32),
    safe: SafeArea,
    page: &Page<'_>,
    hover: Option<Point>,
    scroll: i32,
) -> (DrawList, Targets<SettingsHit>, ScrollMetrics) {
    if geom::is_compact(size) {
        return view_compact(size, safe.clamp_to(size), page, hover, scroll);
    }
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let pw = 620;
    let cw = 290;
    let row_pitch = 20;
    let left_h = row_pitch * ROWS.len() as i32;
    // Fit all 11 bindings, both columns of fixed keys and the note even
    // when the interface has just 480 logical pixels of height.
    let key_pitch = 20;
    let keys_h = 18 + key_pitch * page.bindings.len() as i32;
    let fixed_lines = (page.fixed.len() as i32 + 1) / 2;
    let content = left_h.max(keys_h) + 18 + 14 * fixed_lines;
    let actions_y = 26 + content + 12;
    let ph = actions_y + 30 + 14 + 10;
    let r = Rect::new((w - pw) / 2, (h - ph) / 2, pw, ph);
    widget::panel(&mut d, r, Some("SETTINGS"));
    let x0 = r.x + 10;
    let x1 = r.x + 20 + cw;
    let mut y = r.y + 26;
    for (row, value) in ROWS.iter().zip(&page.values) {
        let (a, b) = widget::choice(&mut d, Rect::new(x0, y, cw, 18), label(*row), value, true);
        t.push_choice(
            a,
            SettingsHit::Step(*row, -1),
            b,
            SettingsHit::Step(*row, 1),
        );
        y += row_pitch;
    }
    let mut y = r.y + 26;
    d.text_left(Rect::new(x1, y, cw, 14), "Keys", colour::ACCENT);
    y += 18;
    for (i, (action, key)) in page.bindings.iter().enumerate() {
        let waiting = page.rebinding == Some(i);
        let br = Rect::new(x1, y, cw, 18);
        let text = if waiting {
            format!("{action}: press a key")
        } else {
            format!("{action}: {key}")
        };
        widget::button(&mut d, br, &text, waiting || hot(br), true);
        t.push(br, SettingsHit::Rebind(i));
        y += key_pitch;
    }
    let y = r.y + 26 + left_h.max(keys_h);
    d.text_left(Rect::new(x0, y + 2, cw, 14), "Fixed keys", colour::ACCENT);
    let y = y + 18;
    for (i, (action, key)) in page.fixed.iter().enumerate() {
        let (col, line) = (i as i32 / fixed_lines, i as i32 % fixed_lines);
        d.text_left(
            Rect::new(
                if col == 0 { x0 } else { x1 } + 4,
                y + 14 * line,
                cw - 4,
                12,
            ),
            &format!("{action}: {key}"),
            colour::DIM,
        );
    }
    let y = r.y + actions_y;
    let reset = Rect::new(x0, y, 160, 20);
    widget::button(&mut d, reset, "Reset to defaults", hot(reset), true);
    t.push(reset, SettingsHit::Reset);
    let back = Rect::new(r.right() - 170, y, 160, 20);
    widget::button(&mut d, back, "Back", hot(back), true);
    t.push(back, SettingsHit::Back);
    d.text_centred(Rect::new(r.x, y + 30, pw, 14), page.note, colour::TEXT);
    (d, t, ScrollMetrics::default())
}

const TOUCH_GUIDE: [(&str, &str); 6] = [
    ("Tap", "Select unit or issue order"),
    ("Drag", "Pan battlefield"),
    ("2-finger tap", "Cancel or deselect"),
    ("Select + drag", "Box-select units"),
    ("Hold build icon", "Pause or cancel build"),
    ("Drag radar", "Jump camera"),
];

fn view_compact(
    size: (i32, i32),
    safe: SafeArea,
    page: &Page<'_>,
    hover: Option<Point>,
    scroll: i32,
) -> (DrawList, Targets<SettingsHit>, ScrollMetrics) {
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
    let outer = Rect::new(0, 0, w, h);
    let header_bottom = widget::panel_safe(&mut d, outer, safe, Some("SETTINGS"), 2);
    let has_note = !page.note.is_empty();
    let footer_h = (if has_note { 72 } else { 56 }) + safe.bottom;
    let vp_x = 1 + safe.left;
    let vp_w = (w - 2 - safe.left - safe.right).max(120);
    let viewport = Rect::new(
        vp_x,
        header_bottom,
        vp_w,
        (h - header_bottom - footer_h).max(40),
    );
    let bar_w = 6;
    let pad = 10;
    let inner_w = (viewport.w - pad * 2 - bar_w).max(120);
    let x0 = viewport.x + pad;
    let hot_in = |r: Rect| hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let two_col = inner_w >= 540;

    let row_h = if two_col { 34 } else { 38 };
    let row_gap = 6;
    let key_h = if two_col { 32 } else { 36 };
    let key_gap = 6;
    let hide_desktop_keys = page.touch_mode && !page.show_keys;
    let visible_rows: Vec<(Row, &String)> = ROWS
        .iter()
        .zip(&page.values)
        .filter(|&(row, _)| !(hide_desktop_keys && *row == Row::Touchpad))
        .map(|(&r, v)| (r, v))
        .collect();
    let guide_h = if page.touch_mode {
        22 + TOUCH_GUIDE.len() as i32 * 16 + 14
    } else {
        0
    };
    let toggle_h = if page.touch_mode { 40 + 10 } else { 0 };
    let keys_section_h = if hide_desktop_keys {
        0
    } else {
        26 + page.bindings.len() as i32 * (key_h + key_gap)
            + 26
            + if two_col {
                page.fixed.len().div_ceil(2) as i32 * 15
            } else {
                page.fixed.len() as i32 * 15
            }
    };

    let content_h = if two_col && !page.touch_mode {
        let left_h = 8 + visible_rows.len() as i32 * (row_h + row_gap);
        let right_h = 8 + 18 + page.bindings.len() as i32 * (key_h + key_gap);
        let fixed_rows = page.fixed.len().div_ceil(2) as i32;
        left_h.max(right_h) + 24 + fixed_rows * 15 + 12
    } else if two_col {
        let left_h = 8 + visible_rows.len() as i32 * (row_h + row_gap);
        let right_h = 8 + guide_h + toggle_h;
        left_h.max(right_h) + keys_section_h + 12
    } else {
        8 + visible_rows.len() as i32 * (row_h + row_gap) + guide_h + toggle_h + keys_section_h + 12
    };
    let metrics = ScrollMetrics {
        viewport,
        content_h,
    };
    let scroll = metrics.clamp(scroll);

    let mut body = DrawList::new();
    let y_start = viewport.y + 8 - scroll;

    let draw_touch_guide = |body: &mut DrawList, x: i32, y: i32, gw: i32| -> i32 {
        body.text_left(Rect::new(x, y, gw, 14), "TOUCH CONTROLS", colour::ACCENT);
        let card_y = y + 16;
        let card_h = TOUCH_GUIDE.len() as i32 * 16 + 10;
        let card = Rect::new(x, card_y, gw, card_h);
        body.fill(card, colour::PANEL);
        body.frame(card, colour::EDGE);
        let lw = (gw * 38 / 100).clamp(90, 128);
        for (i, (gesture, desc)) in TOUCH_GUIDE.iter().enumerate() {
            let ry = card_y + 5 + i as i32 * 16;
            body.text_left(Rect::new(x + 8, ry, lw, 14), gesture, colour::ACCENT);
            body.text_left(
                Rect::new(x + 8 + lw, ry, (gw - lw - 14).max(0), 14),
                desc,
                colour::TEXT,
            );
        }
        card.bottom() + 10
    };

    if two_col {
        let col_w = (inner_w - 14) / 2;
        let x1 = x0 + col_w + 14;
        let mut y = y_start;
        for (row, value) in &visible_rows {
            let r = Rect::new(x0, y, col_w, row_h);
            let (a, b) = widget::choice_touch(&mut body, r, label(*row), value, true, 1);
            t.push_choice_scrolled(
                a,
                SettingsHit::Step(*row, -1),
                b,
                SettingsHit::Step(*row, 1),
                viewport,
            );
            y += row_h + row_gap;
        }
        let left_end = y;
        let mut ry = y_start;
        if page.touch_mode {
            ry = draw_touch_guide(&mut body, x1, ry, col_w);
            let tb = Rect::new(x1, ry, col_w, 40);
            let lbl = if page.show_keys {
                "Keyboard controls (Hide)"
            } else {
                "Keyboard controls (Show)"
            };
            widget::button_quiet(&mut body, tb, lbl, hot_in(tb), true);
            t.push_scrolled(tb, viewport, SettingsHit::ToggleKeys);
            ry += 48;
            if page.show_keys {
                let mut ky = left_end.max(ry) + 6;
                body.text_left(Rect::new(x0, ky, inner_w, 14), "KEYS", colour::ACCENT);
                ky += 18;
                for (i, (action, key)) in page.bindings.iter().enumerate() {
                    let waiting = page.rebinding == Some(i);
                    let br = Rect::new(x0, ky, inner_w, key_h);
                    let text = if waiting {
                        format!("{action}: press a key")
                    } else {
                        format!("{action}: {key}")
                    };
                    widget::button(&mut body, br, &text, waiting || hot_in(br), true);
                    t.push_scrolled(br, viewport, SettingsHit::Rebind(i));
                    ky += key_h + key_gap;
                }
                ky += 8;
                body.text_left(Rect::new(x0, ky, inner_w, 14), "FIXED KEYS", colour::ACCENT);
                ky += 18;
                for (i, (action, key)) in page.fixed.iter().enumerate() {
                    let col = (i % 2) as i32;
                    let line = (i / 2) as i32;
                    let fx = if col == 0 { x0 } else { x1 };
                    body.text_left(
                        Rect::new(fx, ky + line * 15, col_w, 13),
                        &format!("{action}: {key}"),
                        colour::DIM,
                    );
                }
            }
        } else {
            body.text_left(Rect::new(x1, ry, col_w, 14), "KEYS", colour::ACCENT);
            ry += 18;
            for (i, (action, key)) in page.bindings.iter().enumerate() {
                let waiting = page.rebinding == Some(i);
                let br = Rect::new(x1, ry, col_w, key_h);
                let text = if waiting {
                    format!("{action}: press a key")
                } else {
                    format!("{action}: {key}")
                };
                widget::button(&mut body, br, &text, waiting || hot_in(br), true);
                t.push_scrolled(br, viewport, SettingsHit::Rebind(i));
                ry += key_h + key_gap;
            }
            let mut ky = left_end.max(ry) + 8;
            body.text_left(Rect::new(x0, ky, inner_w, 14), "FIXED KEYS", colour::ACCENT);
            ky += 18;
            for (i, (action, key)) in page.fixed.iter().enumerate() {
                let col = (i % 2) as i32;
                let line = (i / 2) as i32;
                let fx = if col == 0 { x0 } else { x1 };
                body.text_left(
                    Rect::new(fx, ky + line * 15, col_w, 13),
                    &format!("{action}: {key}"),
                    colour::DIM,
                );
            }
        }
    } else {
        let mut y = y_start;
        for (row, value) in &visible_rows {
            let r = Rect::new(x0, y, inner_w, row_h);
            let (a, b) = widget::choice_touch(&mut body, r, label(*row), value, true, 1);
            t.push_choice_scrolled(
                a,
                SettingsHit::Step(*row, -1),
                b,
                SettingsHit::Step(*row, 1),
                viewport,
            );
            y += row_h + row_gap;
        }
        if page.touch_mode {
            y += 6;
            y = draw_touch_guide(&mut body, x0, y, inner_w);
            let tb = Rect::new(x0, y, inner_w, 40);
            let lbl = if page.show_keys {
                "Keyboard controls (Hide)"
            } else {
                "Keyboard controls (Show)"
            };
            widget::button_quiet(&mut body, tb, lbl, hot_in(tb), true);
            t.push_scrolled(tb, viewport, SettingsHit::ToggleKeys);
            y += 48;
        }
        if !hide_desktop_keys {
            y += 4;
            body.text_left(Rect::new(x0, y, inner_w, 14), "KEYS", colour::ACCENT);
            y += 18;
            for (i, (action, key)) in page.bindings.iter().enumerate() {
                let waiting = page.rebinding == Some(i);
                let br = Rect::new(x0, y, inner_w, key_h);
                let text = if waiting {
                    format!("{action}: press a key")
                } else {
                    format!("{action}: {key}")
                };
                widget::button(&mut body, br, &text, waiting || hot_in(br), true);
                t.push_scrolled(br, viewport, SettingsHit::Rebind(i));
                y += key_h + key_gap;
            }
            y += 8;
            body.text_left(Rect::new(x0, y, inner_w, 14), "FIXED KEYS", colour::ACCENT);
            y += 18;
            for (action, key) in &page.fixed {
                body.text_left(
                    Rect::new(x0 + 4, y, inner_w - 4, 13),
                    &format!("{action}: {key}"),
                    colour::DIM,
                );
                y += 15;
            }
        }
    }
    d.clipped(viewport, body);
    widget::scroll_fades(&mut d, metrics, scroll);
    widget::scrollbar(
        &mut d,
        Rect::new(
            viewport.right() - bar_w,
            viewport.y + 2,
            bar_w,
            (viewport.h - 4).max(0),
        ),
        scroll,
        viewport.h,
        content_h,
    );

    let footer = Rect::new(
        1,
        viewport.bottom(),
        (w - 2).max(0),
        (h - viewport.bottom() - 1).max(0),
    );
    d.fill(footer, colour::PANEL);
    d.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::EDGE);
    let btn_y = if has_note {
        d.text_centred(
            Rect::new(x0, footer.y + 4, inner_w + bar_w, 14),
            page.note,
            colour::TEXT,
        );
        footer.y + 22
    } else {
        footer.y + 7
    };
    let foot_w = (viewport.w - 20).max(160);
    let fx0 = viewport.x + 10;
    let reset_w = (foot_w * 46 / 100).max(110);
    let back_w = foot_w - reset_w - 10;
    let reset = Rect::new(fx0, btn_y, reset_w, 42);
    let back = Rect::new(fx0 + reset_w + 10, btn_y, back_w, 42);
    widget::button_quiet(&mut d, reset, "Reset to defaults", hot(reset), true);
    widget::button_quiet(&mut d, back, "Back", hot(back), true);
    t.push(reset, SettingsHit::Reset);
    t.push(back, SettingsHit::Back);

    (d, t, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Page<'static> {
        Page {
            values: [
                "100".into(),
                "100".into(),
                "100".into(),
                "4 of 7".into(),
                "Auto (2x)".into(),
                "100%".into(),
                "Off".into(),
                "Crisp".into(),
                "On".into(),
                "Off".into(),
                "On".into(),
                "On".into(),
            ],
            bindings: vec![("Stop".into(), "S".into()), ("Guard".into(), "G".into())],
            rebinding: None,
            fixed: vec![("Options".into(), "Escape".into())],
            note: "",
            touch_mode: false,
            show_keys: false,
        }
    }

    #[test]
    fn every_target_is_reachable_at_a_small_window() {
        let mut p = page();
        p.bindings = (0..5).map(|i| (format!("A{i}"), "K".into())).collect();
        p.fixed = (0..12).map(|i| (format!("F{i}"), "K".into())).collect();
        let (d, t) = view((640, 480), &p, None);
        assert!(d.texts().contains(&"SETTINGS"));
        for hit in [
            SettingsHit::Step(Row::Music, 1),
            SettingsHit::Step(Row::Display, 1),
            SettingsHit::Step(Row::Scale, -1),
            SettingsHit::Step(Row::Enhanced, 1),
            SettingsHit::Step(Row::SpriteFilter, 1),
            SettingsHit::Step(Row::Colours, 1),
            SettingsHit::Step(Row::ToolTips, -1),
            SettingsHit::Step(Row::Touchpad, 1),
            SettingsHit::Rebind(4),
            SettingsHit::Reset,
            SettingsHit::Back,
        ] {
            let r = t.rect_of(&hit).unwrap();
            assert_eq!(t.hit(r.centre()), Some(hit));
            assert!(r.y >= 0 && r.bottom() <= 480, "{hit:?} {r:?}");
        }
        for size in [(640, 480), (800, 600)] {
            let mut p = page();
            // The client's counts: 11 bindings, 16 fixed keys.
            p.bindings = (0..11).map(|i| (format!("A{i}"), "K".into())).collect();
            p.fixed = (0..16).map(|i| (format!("F{i}"), "K".into())).collect();
            p.note = "Settings could not be kept.";
            let (d, t) = view(size, &p, None);
            assert!(d.texts().contains(&p.note));
            let screen = Rect::new(0, 0, size.0, size.1);
            for prim in &d.prims {
                if let crate::draw::Prim::Frame { rect, .. } = prim {
                    assert_eq!(rect.intersect(&screen), *rect, "{size:?} {rect:?}");
                }
            }
            for (r, _) in &t.list {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {r:?}"
                );
            }
        }
        // Every value row is one keyboard stop, then the keys, Reset and Back.
        assert_eq!(t.stops.len(), ROWS.len() + 5 + 2);
        assert!(d.texts().contains(&"F11: K"));
    }

    /// Every row's label fits beside its value box.
    #[test]
    fn every_label_fits_its_row() {
        for row in ROWS {
            let w = crate::font::text_width(label(row));
            assert!(w <= 290 * 2 / 5, "{row:?} is {w} pixels wide");
        }
    }

    #[test]
    fn compact_settings_keeps_all_targets_within_viewport_and_scrolls() {
        let mut p = page();
        p.bindings = (0..11)
            .map(|i| (format!("Action {i}"), "K".into()))
            .collect();
        p.fixed = (0..16)
            .map(|i| (format!("Fixed {i}"), "K".into()))
            .collect();
        for size in [(360, 700), (393, 733), (852, 333)] {
            let (_, t, m) = view_scrolled(size, &p, None, 0);
            assert!(m.max_scroll() > 0, "{size:?} should scroll");
            for (r, _) in &t.list {
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {r:?}"
                );
            }
            assert!(t.rect_of(&SettingsHit::Reset).is_some());
            assert!(t.rect_of(&SettingsHit::Back).is_some());
            assert!(t.rect_of(&SettingsHit::Step(Row::Sound, 1)).is_some());
            // Scrolling reveals bindings further down while keeping sticky footer pinned.
            let (_, t2, _) = view_scrolled(size, &p, None, m.max_scroll());
            assert!(t2.rect_of(&SettingsHit::Back).is_some());
            assert_eq!(t2.stops.len(), ROWS.len() + 11 + 2);
        }
    }
}
