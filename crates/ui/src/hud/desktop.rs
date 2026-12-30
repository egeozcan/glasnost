//! Desktop sidebar geometry and chrome. S-0411 claim 19 leaves the shell
//! layout to us. The same layout drives drawing, input and tips.

use super::{ButtonArt, ButtonImage, HudModel, Layout, RADAR, SIDEBAR_W, STANDARD, Slot, commands};
use crate::draw::{DrawList, colour};
use crate::geom::Rect;

/// Enough room for the compact header, radar, one full build row and footer.
pub(super) const MIN_HEIGHT: i32 = 280;
const PANEL_INSET: i32 = 7;
const MODE_HEIGHT: i32 = 32;
const TAB_HEIGHT: i32 = 28;
const GRID_GAP: i32 = 2;

// Our two-column strip fitted inside the optional sidebar frame. Keep the
// existing, larger cards for stand-alone art packs and the touch drawer.
const FRAMED: Slot = Slot {
    card: (62, 50),
    pitch: (64, 50),
};

/// Images meet at the centre seam. Missing images get equal cells, and a
/// very large replacement cannot push the controls into a second row.
fn controls<const N: usize>(area: Rect, art: [Option<ButtonImage>; N], gap: i32) -> [Rect; N] {
    let n = N as i32;
    let limit = (area.w - gap * (n - 1)) / n;
    let width = art
        .into_iter()
        .flatten()
        .map(|a| a.size.0)
        .max()
        .unwrap_or(limit)
        .clamp(20, limit);
    let x = area.x + (area.w - n * width - (n - 1) * gap) / 2;
    std::array::from_fn(|i| Rect::new(x + i as i32 * (width + gap), area.y, width, area.h))
}

impl ButtonArt {
    /// Available space for desktop build icons, independent of resolution.
    /// The client also uses this when fitting custom art for the painter.
    pub fn desktop_slot(&self) -> Slot {
        if self.shell[1].is_some_and(|s| s.has(0) && s.size == (SIDEBAR_W, FRAMED.pitch.1)) {
            FRAMED
        } else {
            STANDARD
        }
    }
}

impl Layout {
    /// Desktop play. Reserve the full bottom edge before computing the
    /// number of complete visible build rows (S-0411 claim 18).
    pub fn with_buttons((w, h): (i32, i32), art: &ButtonArt) -> Self {
        let bar = Rect::new(w - SIDEBAR_W, 0, SIDEBAR_W, h);
        let x = bar.x + (bar.w - RADAR.0) / 2;
        let map = Rect::new(0, 0, bar.x, h - commands::HEIGHT);
        let command_bar = Rect::new(0, map.bottom(), map.w, h - map.h);
        let panel = art.shell[0];
        let slot = art.desktop_slot();
        // At the compact height floor keep one build row by placing the
        // counter next to Options. The radar always has its native canvas.
        let (credits, options, y) = if h < 320 {
            (Rect::new(x, 2, 82, 16), Rect::new(x + 84, 2, 56, 16), 21)
        } else {
            (
                Rect::new(x, 3, RADAR.0, 18),
                Rect::new(x, 23, RADAR.0, 19),
                49,
            )
        };
        let radar = Rect::new(x, y, RADAR.0, RADAR.1);
        let top = radar.bottom() + if h < 320 { 2 } else { 7 };
        let shell = panel.is_some_and(|p| p.has(0));
        let gap = if shell { 0 } else { 2 };
        let scroll = controls(Rect::new(x, h - 28, RADAR.0, 27), art.scroll, gap);
        // Reduce the space above the tools if a replacement shell would
        // otherwise squeeze out the last visible row.
        let controls_h = MODE_HEIGHT + gap + TAB_HEIGHT + GRID_GAP;
        let room = scroll[0].y - top - controls_h - slot.pitch.1;
        let inset = if shell { room.clamp(0, PANEL_INSET) } else { 0 };
        let modes = controls(
            Rect::new(x, top + inset, RADAR.0, MODE_HEIGHT),
            [art.repair, art.sell],
            gap,
        );
        let tabs = controls(
            Rect::new(x, modes[0].bottom() + gap, RADAR.0, TAB_HEIGHT),
            art.tabs,
            gap,
        );
        let gy = tabs[0].bottom() + GRID_GAP;
        let rows = ((scroll[0].y - gy) / slot.pitch.1).max(0);
        let grid = Rect::new(
            bar.x + if slot == FRAMED { 21 } else { 20 },
            gy,
            slot.card.0 + slot.pitch.0,
            rows * slot.pitch.1,
        );
        Self {
            map,
            overlay_map: map,
            command_bar,
            bar,
            radar,
            credits,
            power: Rect::new(bar.x + 3, grid.y, 11, grid.h),
            modes,
            tabs,
            grid,
            slot,
            scroll,
            options,
            cols: 2,
        }
    }

    /// The desktop observer panel has no player commands or credit counter.
    pub fn observer(size: (i32, i32)) -> Self {
        let mut l = Self::new(size);
        l.map.h = size.1;
        l.overlay_map = l.map;
        l.command_bar = Rect::default();
        l.options = Rect::new(l.radar.x, 2, RADAR.0, 16);
        l.radar.y = 22;
        l
    }
}

/// A shell piece is anchored to the start of its band, with any excess
/// cropped at the opposite edge. No missing piece disables another.
fn piece(d: &mut DrawList, area: Rect, art: Option<ButtonImage>) -> bool {
    if let Some(a) = art.filter(|a| a.has(0))
        && !area.is_empty()
    {
        d.sprite(a.id, 0, area.x + (area.w - a.size.0) / 2, area.y, area);
        true
    } else {
        false
    }
}

pub(super) fn shell(d: &mut DrawList, l: &Layout, m: &HudModel, hot: bool) {
    let bar = l.bar;
    let band = |top, end| Rect::new(bar.x, top, bar.w, end - top);
    let [panel, strip, footer, filler] = m.buttons.shell;
    let panel_y = if panel.is_some_and(|p| p.has(0)) {
        (l.modes[0].y - PANEL_INSET).max(l.radar.bottom() + 1)
    } else {
        l.modes[0].y
    };
    let footer_y = l.scroll[0].y;
    d.fill(bar, colour::PANEL);
    d.frame(bar, colour::EDGE);
    d.fill(Rect::new(bar.x, 0, 1, bar.h), colour::ACCENT);
    header(d, l, band(0, panel_y), m.credits, hot);

    // spec: S-0411 claim 19 (the shell lies underneath the buttons)
    piece(d, band(panel_y, l.grid.y), panel);
    for row in 0..l.rows() {
        let y = l.grid.y + row as i32 * l.row_pitch();
        if l.slot == FRAMED && piece(d, band(y, y + l.row_pitch()), strip) {
            continue;
        }
        for col in 0..2 {
            let r = l.cameo(2 * row + col);
            d.fill(r, colour::BACKDROP);
            d.frame(r, [49, 53, 61, 255]);
        }
    }
    let remainder = band(l.grid.bottom(), footer_y);
    if !piece(d, remainder, filler) && remainder.h > 8 {
        let vent = Rect::new(l.grid.x, remainder.y + 2, l.grid.w, remainder.h - 5);
        d.fill(vent, colour::BACKDROP);
        d.hatch(vent, 6, 0, colour::PANEL);
        d.frame(vent, colour::RAISED);
    }
    piece(d, band(footer_y, bar.bottom()), footer);
    super::draw_power_bar(d, l.power, m.power, m.meter);
}

/// Our own metal trim joins the credit readout, menu key and radar to the
/// optional frame. Its rails stay outside the radar's native image.
fn header(d: &mut DrawList, l: &Layout, r: Rect, credits: i32, hot: bool) {
    d.fill(r, colour::BACKDROP);
    d.frame(r, colour::OUTLINE);
    d.frame(r.inset(1), colour::EDGE);
    d.frame(r.inset(2), colour::PANEL);
    let trim = [
        colour::PANEL,
        colour::EDGE,
        colour::DIM,
        colour::EDGE,
        colour::RAISED,
        colour::PANEL,
        colour::OUTLINE,
    ];
    for (i, ink) in trim.into_iter().enumerate() {
        let left = r.x + 2 + i as i32;
        let right = r.right() - 2 - trim.len() as i32 + i as i32;
        for x in [left, right] {
            d.fill(Rect::new(x, 2, 1, r.h - 2), ink);
        }
    }
    for x in [r.x + 3, r.right() - 9] {
        for y in [6, r.bottom() - 11] {
            d.fill(Rect::new(x, y, 5, 5), colour::OUTLINE);
            d.fill(Rect::new(x + 1, y + 1, 3, 3), colour::EDGE);
            d.fill(Rect::new(x + 1, y + 1, 2, 1), colour::TEXT);
        }
    }
    d.fill(l.credits, colour::OUTLINE);
    d.frame(l.credits, [111, 87, 50, 255]);
    d.text_centred_med(l.credits, &format!("$ {credits}"), [255, 213, 92, 255]);

    let key = l.options;
    d.fill(key, if hot { colour::HOT } else { colour::RAISED });
    d.frame(key, if hot { colour::ACCENT } else { colour::EDGE });
    d.fill(Rect::new(key.x + 1, key.y + 1, key.w - 2, 1), colour::DIM);
    d.fill(
        Rect::new(key.x + 1, key.bottom() - 2, key.w - 2, 1),
        colour::PANEL,
    );
    if key.w > 100 {
        for x in [key.x + 6, key.right() - 15] {
            for i in [0, 4, 8] {
                d.fill(Rect::new(x + i, key.y + 5, 2, key.h - 10), colour::BACKDROP);
            }
        }
        d.frame(l.radar.inset(-3), colour::RAISED);
        d.frame(l.radar.inset(-2), colour::OUTLINE);
    }
    d.text_centred(key, "Options", colour::TEXT);
}
