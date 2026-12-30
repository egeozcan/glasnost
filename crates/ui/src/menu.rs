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
    /// Open the local mod manager.
    Mod,
    /// Open a saved match or a replay file.
    Files,
    /// Edit the list, cancel the draft or apply it.
    Manage(crate::mods::Action),
    /// Leave the program.
    Quit,
}

/// Availability and identity of local content on the main menu.
#[derive(Clone, Copy, Default)]
pub enum ModMenu<'a> {
    /// No install, or a run with explicit standalone overrides.
    #[default]
    Hidden,
    /// The manager is available with no active mods.
    Load,
    /// One or more mods are in use.
    Active {
        /// Manifest name for one package, otherwise the enabled count.
        name: &'a str,
        /// The kinds of content it supplies.
        summary: &'a str,
    },
}

impl ModMenu<'_> {
    fn buttons(self, ready: bool, can_quit: bool) -> Vec<(MenuHit, &'static str, bool)> {
        let mut buttons = vec![
            (MenuHit::Skirmish, "Skirmish", ready),
            (MenuHit::Multiplayer, "Multiplayer", ready),
            (MenuHit::Install, "Game folder", true),
            (MenuHit::Settings, "Settings", true),
        ];
        match self {
            Self::Hidden => {}
            Self::Load | Self::Active { .. } => buttons.push((MenuHit::Mod, "Mods", true)),
        }
        buttons.push((MenuHit::Files, "Saves & replays", ready));
        if can_quit {
            buttons.push((MenuHit::Quit, "Quit", true));
        }
        buttons
    }

    fn badge(self, d: &mut DrawList, area: Rect, top: i32, dense: bool) -> i32 {
        let Self::Active { name, summary } = self else {
            return top;
        };
        let w = (area.w - 8).clamp(1, 352);
        let mut title = format!("Active  /  {name}");
        if font::text_width(&title) > w - 8 {
            title = format!("On  /  {name}");
        }
        // Try shorter separators first. On a particularly narrow screen
        // give the badge another line instead of dropping a content kind.
        let compact = (font::text_width(summary) > w - 8).then(|| summary.replace(" / ", ", "));
        let title = font::lines_small(&title, w - 4);
        let kinds = font::lines_small(compact.as_deref().unwrap_or(summary), w - 4);
        let (pitch, pad) = if dense {
            (font::LINE_HEIGHT, 0)
        } else {
            (13, 3)
        };
        let height = pitch * (title.len() + kinds.len()) as i32 + 2 * pad;
        let r = Rect::new(area.x + (area.w - w) / 2, top, w, height);
        d.fill(r, colour::PANEL);
        d.fill(Rect::new(r.x, top, 2, r.h), colour::GOOD);
        let mut y = top + pad;
        for (lines, ink) in [(title, colour::GOOD), (kinds, colour::TEXT)] {
            for line in lines {
                d.text_centred(Rect::new(r.x, y, w, pitch), line, ink);
                y += pitch;
            }
        }
        r.bottom()
    }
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
    view_safe(
        size,
        SafeArea::ZERO,
        status,
        ready,
        can_quit,
        hover,
        ModMenu::Hidden,
    )
}

/// Draws the main menu respecting device `safe` insets on compact viewports.
pub fn view_safe(
    size: (i32, i32),
    safe: SafeArea,
    status: &str,
    ready: bool,
    can_quit: bool,
    hover: Option<Point>,
    package: ModMenu<'_>,
) -> (DrawList, Targets<MenuHit>) {
    if geom::is_compact(size) {
        return view_compact(
            size,
            safe.clamp_to(size),
            status,
            ready,
            can_quit,
            hover,
            package,
        );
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
    package.badge(&mut d, band, y - 44, false);
    for (hit, label, enabled) in package.buttons(ready, can_quit) {
        let r = Rect::new(x, y, bw, 24);
        widget::button(&mut d, r, label, hot(r), enabled);
        if enabled {
            t.push(r, hit);
        }
        y += if h < 520 { 30 } else { 32 };
    }
    // Keep the diagnostic visible even when a long local filename takes
    // up the first line. Four lines fit below Quit at the minimum size.
    let lines = status_lines(status, w - 2, 4);
    let count = lines.len() as i32;
    for (i, line) in lines.iter().enumerate() {
        d.text_centred(
            Rect::new(0, h - 30 - 14 * (count - 1 - i as i32), w, 14),
            line,
            if ready { colour::TEXT } else { colour::BAD },
        );
    }
    (d, t)
}

// File names and IDs can wrap across several lines. Keep the action and
// the cause at opposite ends of a long diagnostic, marking any omission.
fn status_lines(status: &str, width: i32, room: i32) -> Vec<String> {
    let limit = room.clamp(1, 6) as usize;
    let mut lines = font::wrap(status, width);
    // A rules error may need several lines for the cause alone. Reserve
    // them before shortening the location so we keep the explanation
    // as well as the name of the missing record.
    let mut tail = limit / 2;
    if lines.len() > limit
        && let Some((location, cause)) = status.rsplit_once(": ")
    {
        let reason = font::wrap(cause, width);
        if reason.len() > tail && reason.len() < limit {
            tail = reason.len();
            lines = font::wrap(location, width);
            lines.extend(reason);
        }
    }
    if lines.len() > limit {
        let head = limit - tail;
        lines.drain(head..lines.len() - tail);
        let last = &mut lines[head - 1];
        *last = font::fit(&format!("{last} ..."), width);
    }
    lines
}

fn view_compact(
    size: (i32, i32),
    safe: SafeArea,
    status: &str,
    ready: bool,
    can_quit: bool,
    hover: Option<Point>,
    package: ModMenu<'_>,
) -> (DrawList, Targets<MenuHit>) {
    let (w, h) = size;
    let mut d = DrawList::new();
    let mut t = Targets::new();
    d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
    let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
    let inner = safe.inset_rect(Rect::new(0, 0, w, h));
    let portrait = geom::is_portrait(size) && inner.h >= 450;
    let short = inner.h < 300;
    // Keep file actions touch-sized alongside the mod badge and Quit.
    let dense = inner.h < 240 && !matches!(package, ModMenu::Hidden);

    // On a short portrait screen keep the full-width buttons but use the
    // smaller title band to leave four lines for the cause of an error.
    let tall = portrait && inner.h >= 500;
    let band_y = if tall {
        safe.top + ((inner.h / 14).clamp(8, 36))
    } else {
        safe.top
    };
    let band_h = if dense && inner.h < 196 {
        0
    } else if tall {
        52
    } else if short {
        26
    } else {
        38
    };
    let band = Rect::new(0, band_y, w, band_h);
    if band.h > 0 {
        d.fill(band, colour::PANEL);
        d.hatch(band, 12, 11, colour::RAISED);
        d.fill(Rect::new(0, band.bottom(), w, 1), colour::ACCENT);
        d.text_centred_scaled(
            Rect::new(inner.x, band.y, inner.w, band.h),
            "GLASNOST",
            colour::ACCENT,
            2,
        );
    }

    let disc_w = (inner.w - 24).max(80);
    // When the title band is gone, leave a full line for the disclaimer
    // and up to three for the badge before shrinking any buttons.
    let disclaimer = if band.h == 0 && font::text_width(DISCLAIMER) > disc_w {
        "No publisher affiliation or endorsement."
    } else {
        DISCLAIMER
    };
    let disc_lines = font::wrap(disclaimer, disc_w);
    let pitch = if dense { font::LINE_HEIGHT } else { 13 };
    let mut disc_y = band.bottom()
        + if dense {
            0
        } else if short {
            3
        } else {
            8
        };
    for line in &disc_lines {
        d.text_centred(
            Rect::new(inner.x + 12, disc_y, disc_w, pitch),
            line,
            colour::DIM,
        );
        disc_y += pitch;
    }

    let buttons = package.buttons(ready, can_quit);
    let header = disc_y + if dense { 0 } else { 4 };
    let top = package.badge(&mut d, inner, header, dense);
    let gap = if short { 4 } else { 10 };
    let cols = if portrait {
        1
    } else if dense && buttons.len() > 6 {
        4
    } else if dense {
        3
    } else {
        2
    };
    // Keep Settings on the right, and fit Mods, Files and Quit in the
    // last row on landscape phones. This keeps all three touch-sized.
    let split_footer = cols == 2 && buttons.len() == 7 && inner.h < 365;
    let rows = if split_footer {
        3
    } else {
        buttons.len().div_ceil(cols) as i32
    };
    let padding = if dense { 2 } else { 6 };
    let status_pad = if dense { 0 } else { 4 };
    let target_h = if dense { 44 } else { 36 };
    let min_buttons = rows * target_h + (rows - 1) * gap + 2 * padding;
    let room = (inner.bottom() - top - min_buttons - 2 * status_pad) / 13;
    let status_lines = status_lines(status, disc_w, room);
    let status_h = (status_lines.len().max(1) as i32) * 13 + 2 * status_pad;
    let status_top = inner.bottom() - status_h;
    let avail_h = (status_top - top - 2 * padding).max(40);
    let (bw, max_h) = if portrait {
        ((inner.w - 32).clamp(160, 340), 48)
    } else {
        let n = cols as i32;
        (((inner.w - 16 - (n - 1) * gap) / n).clamp(1, 240), 44)
    };
    let bh = ((avail_h - gap * (rows - 1)) / rows).clamp(1, max_h);
    let grid_w = cols as i32 * (bw + gap) - gap;
    let gx = inner.x + (inner.w - grid_w) / 2;
    // Centre the four permanent actions and append Mod and Quit below.
    // Keep touch targets still as the folder loads or the status wraps,
    // moving the grid only when the badge or extra rows need the space.
    let height = |n: i32| n * (bh + gap) - gap;
    let footer = inner.bottom() - (13 + 2 * status_pad); // One status line.
    let preferred = (header + footer - height(4_usize.div_ceil(cols.min(3)) as i32)) / 2;
    let gy = preferred.clamp(
        top + padding,
        (status_top - height(rows) - padding).max(top + padding),
    );
    let scale = if bh >= 36 && bw >= 160 { 2 } else { 1 };
    for (i, (hit, label, enabled)) in buttons.into_iter().enumerate() {
        // On very short phones the first three labels need a wider
        // column. The four short labels share the second row.
        let (gx, bw, col, row) = if split_footer && i >= 4 {
            (gx, (grid_w - 2 * gap) / 3, i as i32 - 4, 2)
        } else if cols == 4 && i < 3 {
            (gx, (grid_w - 2 * gap) / 3, i as i32, 0)
        } else if cols == 4 {
            (gx, bw, i as i32 - 3, 1)
        } else {
            (gx, bw, (i % cols) as i32, (i / cols) as i32)
        };
        let r = Rect::new(gx + col * (bw + gap), gy + row * (bh + gap), bw, bh);
        let label = if hit == MenuHit::Files && bw < 132 {
            "Files"
        } else {
            label
        };
        let scale = if 2 * font::text_width(label) + 10 <= bw {
            scale
        } else {
            1
        };
        if hit == MenuHit::Skirmish && enabled {
            widget::button_primary(&mut d, r, label, hot(r), true, scale);
        } else {
            widget::button_scaled(&mut d, r, label, hot(r), enabled, scale);
        }
        if enabled {
            t.push(r, hit);
        }
    }

    let status_ink = if ready { colour::TEXT } else { colour::BAD };
    for (i, line) in status_lines.iter().enumerate() {
        d.text_centred(
            Rect::new(
                inner.x + 12,
                status_top + status_pad + i as i32 * 13,
                disc_w,
                12,
            ),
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
    fn a_package_keeps_its_identity_and_control_through_errors_and_small_layouts() {
        let name = "W".repeat(32);
        let summary = "Rules / Gameplay Lua / Lua AI / Maps / Generators / Art";
        let package = ModMenu::Active {
            name: &name,
            summary,
        };
        let status = "Could not remove mod. Please try again. ".repeat(8);
        for size in [
            (640, 480),
            (960, 600),
            (320, 175),
            (320, 280),
            (360, 180),
            (480, 208),
            (360, 480),
            (393, 733),
            (667, 320),
            (852, 333),
        ] {
            let safe = if geom::is_compact(size) {
                SafeArea {
                    top: 10,
                    bottom: 12,
                    left: 6,
                    right: 6,
                }
            } else {
                SafeArea::ZERO
            };
            let (d, t) = view_safe(size, safe, &status, true, true, None, package);
            let texts = d.texts();
            assert!(
                texts.iter().any(|t| t.contains(&name)),
                "{size:?} {texts:?}"
            );
            assert!(texts.contains(&summary) && texts.contains(&"Mods"));
            let m = t.rect_of(&MenuHit::Mod).unwrap();
            assert_eq!(t.hit(m.centre()), Some(MenuHit::Mod));
            let bottom = t.rect_of(&MenuHit::Quit).unwrap().bottom();
            for primitive in &d.prims {
                if let crate::draw::Prim::Text { text, y, .. } = primitive {
                    if text.starts_with("Could") {
                        assert!(*y >= bottom, "{size:?} {bottom} {y}");
                    }
                    if text == summary {
                        assert!(*y + 10 <= t.rect_of(&MenuHit::Skirmish).unwrap().y);
                    }
                }
            }
            if geom::is_compact(size) {
                assert!(m.h >= 36, "{size:?} {m:?}");
                assert!(bottom <= size.1 - safe.bottom);
            }
        }
    }

    #[test]
    fn all_active_content_kinds_fit_the_badge_on_an_inset_phone() {
        let name = "W".repeat(32);
        let summary = "Rules / Gameplay Lua / Lua AI / Maps / Generators / Art";
        for side in [12, 24, 40] {
            let safe = SafeArea {
                left: side,
                right: side,
                top: 21,
                bottom: 32,
            };
            for size in [(320, 480), (320, 208)] {
                for title in ["2 mods", &name] {
                    let package = ModMenu::Active {
                        name: title,
                        summary,
                    };
                    let (draw, targets) = view_safe(size, safe, "Ready", true, true, None, package);
                    let copy = draw.texts().join(" ");
                    for part in summary.split(" / ").chain([
                        title,
                        "Mods",
                        "Multiplayer",
                        "Game folder",
                        "Ready",
                    ]) {
                        assert!(copy.contains(part), "{part} missing in {copy}");
                    }
                    let area = safe.inset_rect(Rect::new(0, 0, size.0, size.1));
                    for (rect, hit) in &targets.list {
                        assert_eq!(*rect, rect.intersect(&area), "{hit:?}");
                        assert!(rect.h >= 44, "{size:?} {side} {hit:?} {rect:?} {copy}");
                    }
                }
            }
        }
    }

    #[test]
    fn primary_touch_targets_stay_put_when_the_mod_picker_appears() {
        for size in [(393, 852), (852, 393)] {
            let targets = |package, status| {
                view_safe(size, SafeArea::ZERO, status, true, false, None, package).1
            };
            let before = targets(ModMenu::Hidden, "Choose a folder");
            let ready = targets(ModMenu::Load, "Ready");
            let active = targets(
                ModMenu::Active {
                    name: "Dawn",
                    summary: "Rules / Lua AI",
                },
                "Ready for Skirmish. Choose Lua for the mod opponent. Extra maps start with Mod.",
            );
            for hit in [
                MenuHit::Skirmish,
                MenuHit::Multiplayer,
                MenuHit::Install,
                MenuHit::Settings,
            ] {
                assert_eq!(
                    before.rect_of(&hit),
                    ready.rect_of(&hit),
                    "{size:?} {hit:?}"
                );
                assert_eq!(
                    ready.rect_of(&hit),
                    active.rect_of(&hit),
                    "{size:?} {hit:?}"
                );
            }
            assert_eq!(ready.rect_of(&MenuHit::Mod), active.rect_of(&MenuHit::Mod));
        }
    }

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
