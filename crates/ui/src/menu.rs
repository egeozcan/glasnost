//! The main menu (our own layout).

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::widget::{self, Targets};

/// A main-menu target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuHit {
    /// Open the skirmish setup.
    Skirmish,
    /// Open the multiplayer screen (host or join a room on a relay).
    Multiplayer,
    /// Choose the game folder again.
    Install,
    /// Open the settings screen.
    Settings,
    /// Leave the program.
    Quit,
}

/// The line under the title.
pub const DISCLAIMER: &str =
    "An independent engine. Not affiliated with or endorsed by any publisher.";

/// Draws the main menu. `status` is a line about the mounted install (or a
/// problem); `can_quit` hides Quit where leaving is not ours (the web).
pub fn view(
    size: (i32, i32),
    status: &str,
    ready: bool,
    can_quit: bool,
    hover: Option<Point>,
) -> (DrawList, Targets<MenuHit>) {
    view_safe(size, SafeArea::ZERO, status, ready, can_quit, hover)
}

/// Draws the main menu respecting device `safe` insets on compact viewports.
pub fn view_safe(
    size: (i32, i32),
    safe: SafeArea,
    status: &str,
    ready: bool,
    can_quit: bool,
    hover: Option<Point>,
) -> (DrawList, Targets<MenuHit>) {
    if geom::is_compact(size) {
        return view_compact(size, safe.clamp_to(size), status, ready, can_quit, hover);
    }
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
    // A band of diagonal hatching behind the title: part of our own look.
    let band = Rect::new(0, h / 6, w, 44);
    d.fill(band, colour::PANEL);
    d.hatch(band, 12, 11, colour::RAISED);
    d.fill(Rect::new(0, band.bottom(), w, 1), colour::ACCENT);
    d.text_centred(
        Rect::new(0, band.y, w, band.h),
        "G L A S N O S T",
        colour::ACCENT,
    );
    d.text_centred(
        Rect::new(0, band.bottom() + 6, w, 12),
        DISCLAIMER,
        colour::DIM,
    );

    let bw = 180;
    let x = (w - bw) / 2;
    let mut y = h / 2 - 40;
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let mut buttons = vec![
        (MenuHit::Skirmish, "Skirmish", ready),
        (MenuHit::Multiplayer, "Multiplayer", ready),
        (MenuHit::Install, "Game folder", true),
        (MenuHit::Settings, "Settings", true),
    ];
    if can_quit {
        buttons.push((MenuHit::Quit, "Quit", true));
    }
    for (hit, label, enabled) in buttons {
        let r = Rect::new(x, y, bw, 24);
        widget::button(&mut d, r, label, hot(r), enabled);
        if enabled {
            t.push(r, hit);
        }
        y += 32;
    }
    // Keep the diagnostic visible even when a long local filename takes
    // up the first line. Four lines fit below Quit at the minimum size.
    let lines = font::wrap(status, w - 2);
    let count = lines.len().min(4) as i32;
    for (i, line) in lines.iter().take(4).enumerate() {
        d.text_centred(
            Rect::new(0, h - 30 - 14 * (count - 1 - i as i32), w, 14),
            line,
            if ready { colour::TEXT } else { colour::BAD },
        );
    }
    (d, t)
}

fn view_compact(
    size: (i32, i32),
    safe: SafeArea,
    status: &str,
    ready: bool,
    can_quit: bool,
    hover: Option<Point>,
) -> (DrawList, Targets<MenuHit>) {
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let portrait = geom::is_portrait(size);
    let inner = safe.inset_rect(Rect::new(0, 0, w, h));

    let band_y = if portrait {
        safe.top + ((inner.h / 14).clamp(8, 36))
    } else {
        safe.top
    };
    let band_h = if portrait { 52 } else { 38 };
    let band = Rect::new(0, band_y, w, band_h);
    d.fill(band, colour::PANEL);
    d.hatch(band, 12, 11, colour::RAISED);
    d.fill(Rect::new(0, band.bottom(), w, 1), colour::ACCENT);
    d.text_centred_scaled(
        Rect::new(inner.x, band.y, inner.w, band.h),
        "GLASNOST",
        colour::ACCENT,
        2,
    );

    let disc_w = (inner.w - 24).max(80);
    let disc_lines = font::wrap(DISCLAIMER, disc_w);
    let mut disc_y = band.bottom() + 8;
    for line in &disc_lines {
        d.text_centred(
            Rect::new(inner.x + 12, disc_y, disc_w, 12),
            line,
            colour::DIM,
        );
        disc_y += 13;
    }

    let mut buttons = vec![
        (MenuHit::Skirmish, "Skirmish", ready, true),
        (MenuHit::Multiplayer, "Multiplayer", ready, false),
        (MenuHit::Install, "Game folder", true, false),
        (MenuHit::Settings, "Settings", true, false),
    ];
    if can_quit {
        buttons.push((MenuHit::Quit, "Quit", true, false));
    }

    let status_lines = font::wrap(status, disc_w);
    let status_h = (status_lines.len().max(1) as i32) * 13 + 12;
    let status_top = (inner.bottom() - status_h).max(disc_y + 20);
    let avail_h = (status_top - disc_y - 12).max(40);

    if portrait {
        let bw = (inner.w - 32).clamp(160, 340);
        let x = inner.x + (inner.w - bw) / 2;
        let count = buttons.len() as i32;
        let gap = 10;
        let bh = ((avail_h - gap * (count - 1)) / count).clamp(36, 48);
        let total = count * bh + (count - 1) * gap;
        let mut y = disc_y + 8 + ((avail_h - total) / 2).max(0);
        let scale = if bh >= 38 && bw >= 180 { 2 } else { 1 };
        for (hit, label, enabled, primary) in buttons {
            let r = Rect::new(x, y, bw, bh);
            if primary && enabled {
                widget::button_primary(&mut d, r, label, hot(r), true, scale);
            } else {
                widget::button_scaled(&mut d, r, label, hot(r), enabled, scale);
            }
            if enabled {
                t.push(r, hit);
            }
            y += bh + gap;
        }
    } else {
        // Landscape compact: 2-column touch grid inside safe area.
        let cols = 2;
        let rows = buttons.len().div_ceil(cols) as i32;
        let gap = 10;
        let bw = ((inner.w - 32 - gap) / 2).clamp(140, 240);
        let bh = ((avail_h - gap * (rows - 1)) / rows).clamp(36, 44);
        let grid_w = bw * 2 + gap;
        let gx = inner.x + (inner.w - grid_w) / 2;
        let total_h = rows * bh + (rows - 1) * gap;
        let gy = disc_y + 6 + ((avail_h - total_h) / 2).max(0);
        let scale = if bh >= 36 && bw >= 160 { 2 } else { 1 };
        for (i, (hit, label, enabled, primary)) in buttons.into_iter().enumerate() {
            let col = (i % cols) as i32;
            let row = (i / cols) as i32;
            let r = Rect::new(gx + col * (bw + gap), gy + row * (bh + gap), bw, bh);
            if primary && enabled {
                widget::button_primary(&mut d, r, label, hot(r), true, scale);
            } else {
                widget::button_scaled(&mut d, r, label, hot(r), enabled, scale);
            }
            if enabled {
                t.push(r, hit);
            }
        }
    }

    let status_ink = if ready { colour::TEXT } else { colour::BAD };
    for (i, line) in status_lines.iter().enumerate() {
        d.text_centred(
            Rect::new(inner.x + 12, status_top + 4 + i as i32 * 13, disc_w, 12),
            line,
            status_ink,
        );
    }
    (d, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_rules_filename_still_leaves_room_for_the_error() {
        let status = format!(
            "the rules did not resolve: {}.jsonc:2:7: unknown ID Ghost",
            "W".repeat(90)
        );
        let (draw, _) = view((640, 480), &status, false, true, None);
        assert!(draw.texts().join(" ").contains("unknown ID Ghost"));
    }

    #[test]
    fn buttons_hit_and_skirmish_waits_for_an_install() {
        let (d, t) = view((640, 480), "ready", true, true, None);
        assert!(d.texts().contains(&DISCLAIMER));
        for want in [
            MenuHit::Skirmish,
            MenuHit::Multiplayer,
            MenuHit::Install,
            MenuHit::Settings,
            MenuHit::Quit,
        ] {
            let r = t.rect_of(&want).unwrap();
            assert_eq!(t.hit(r.centre()), Some(want));
        }
        let (_, t) = view((640, 480), "no install", false, false, None);
        assert!(t.rect_of(&MenuHit::Skirmish).is_none());
        assert!(t.rect_of(&MenuHit::Multiplayer).is_none());
        assert!(t.rect_of(&MenuHit::Quit).is_none());
        assert!(t.rect_of(&MenuHit::Install).is_some());
        assert!(t.rect_of(&MenuHit::Settings).is_some());
    }

    #[test]
    fn compact_portrait_and_landscape_fit_all_buttons_with_touch_heights() {
        for size in [(360, 700), (393, 733), (480, 933), (667, 320), (852, 333)] {
            let (d, t) = view(size, "Install ready: 42 maps.", true, false, None);
            assert!(d.texts().contains(&"GLASNOST"), "{size:?}");
            let mut seen = Vec::new();
            for want in [
                MenuHit::Skirmish,
                MenuHit::Multiplayer,
                MenuHit::Install,
                MenuHit::Settings,
            ] {
                let r = t.rect_of(&want).expect("button present");
                assert!(
                    r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                    "{size:?} {want:?} {r:?}"
                );
                assert!(r.h >= 36, "{size:?} {want:?} touch height {}", r.h);
                assert_eq!(t.hit(r.centre()), Some(want));
                for prev in &seen {
                    assert!(
                        r.intersect(prev).is_empty(),
                        "{size:?} overlap {r:?} {prev:?}"
                    );
                }
                seen.push(r);
            }
        }
    }
}
