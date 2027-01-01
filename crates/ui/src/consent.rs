//! Shared scrollable consent dialog layout used by multiplayer room sharing
//! and remote mod verification.

use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};

/// Sentinel passed to [`Panel::progress`] to draw an active indeterminate bar
/// instead of a fixed percentage.
pub const PROGRESS_INDETERMINATE: u8 = u8::MAX;

/// Visual emphasis for a consent dialog action button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Highlighted primary decision with an accent outline.
    Primary,
    /// Standard secondary decision.
    Secondary,
    /// Quiet decline, cancel or close action.
    Quiet,
}

/// One action button in a [`Panel`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button<'a, Hit> {
    /// Target emitted when this button is activated.
    pub hit: Hit,
    /// Text drawn inside the button.
    pub label: &'a str,
    /// Visual emphasis.
    pub style: Style,
    /// Whether the button can be focused or clicked. Disabled buttons still
    /// render visibly dimmed so the player can see why an action is unavailable.
    pub enabled: bool,
}

/// Scrollable consent dialog specification rendered with touch-friendly 44 px
/// actions, safe-area clamping and clipped hit testing.
pub struct Panel<'a, Hit> {
    /// Uppercase panel heading.
    pub heading: &'a str,
    /// Wrapped detail lines shown above the horizontal separator.
    pub details: Vec<(String, Rgba)>,
    /// Wrapped explanatory or consent copy shown below the separator.
    pub copy: &'a str,
    /// Optional progress bar (`0..=100` for a percentage, or
    /// [`PROGRESS_INDETERMINATE`] for an active indeterminate bar).
    pub progress: Option<u8>,
    /// Vertical stack of 44 px touch-friendly action buttons.
    pub actions: Vec<Button<'a, Hit>>,
}

impl<Hit: Clone> Panel<'_, Hit> {
    /// Renders the consent dialog centred inside `safe`, scrolling the entire
    /// body when content exceeds the available height.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<Hit>, ScrollMetrics) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, size.0, size.1), colour::BACKDROP);
        let width = (size.0 - safe.left - safe.right).clamp(1, 484);
        let inner = (width - 36).max(1);
        let lines = font::lines_med(self.copy, inner);
        let details_lines: Vec<_> = self
            .details
            .iter()
            .flat_map(|(text, ink)| {
                font::lines_med(text, inner)
                    .into_iter()
                    .map(move |line| (line, *ink))
            })
            .collect();
        let has_progress = self.progress.is_some();
        let height = 40
            + 18 * (details_lines.len() + lines.len()) as i32
            + if has_progress { 40 } else { 0 }
            + 50 * self.actions.len() as i32;
        let area_h = (size.1 - safe.top - safe.bottom).max(1);
        let h = (height + 36).min(area_h);
        let outer = Rect::new(
            safe.left + (size.0 - safe.left - safe.right - width) / 2,
            safe.top + (area_h - h) / 2,
            width,
            h,
        );
        let scale = DrawList::left_text_scale(width - 2, self.heading);
        let top = widget::panel_scaled(&mut d, outer, Some(self.heading), scale);
        let viewport = Rect::new(
            outer.x + 1,
            top,
            width - 2,
            (outer.bottom() - top - 1).max(1),
        );
        let metrics = ScrollMetrics {
            viewport,
            content_h: height,
        };
        let scroll = metrics.clamp(scroll);
        let x = outer.x + 16;
        let mut y = top + 10 - scroll;
        let mut body = DrawList::new();
        for (line, ink) in details_lines {
            body.text_left_med(Rect::new(x, y, inner, 18), line, ink);
            y += 18;
        }
        y += 8;
        body.fill(Rect::new(x, y, inner, 1), colour::EDGE);
        y += 9;
        for line in lines {
            body.text_left_med(Rect::new(x, y, inner, 18), line, colour::TEXT);
            y += 18;
        }
        if let Some(progress) = self.progress {
            if progress <= 100 {
                let percent = i32::from(progress);
                body.text_right_med(
                    Rect::new(x, y, inner, 18),
                    &format!("{percent}%"),
                    colour::TEXT,
                );
                body.fill(Rect::new(x, y + 21, inner, 6), colour::RAISED);
                body.fill(
                    Rect::new(x, y + 21, inner * percent / 100, 6),
                    colour::ACCENT,
                );
            } else {
                body.text_right_med(Rect::new(x, y, inner, 18), "Working...", colour::TEXT);
                body.fill(Rect::new(x, y + 21, inner, 6), colour::RAISED);
                let bar_w = (inner / 3).clamp(1, inner);
                let bar_x = x + (inner - bar_w) / 2;
                body.fill(Rect::new(bar_x, y + 21, bar_w, 6), colour::ACCENT);
            }
            y += 40;
        }
        y += 10;
        for action in &self.actions {
            let r = Rect::new(x, y, inner, 44);
            // Keep the focus stop for enabled actions so Tab can reveal them.
            // An exposed strip at either edge must not accept a click without
            // its label.
            let label_area = r.inset(10);
            let visible = label_area.intersect(&viewport) == label_area;
            let active = action.enabled && visible;
            if action.enabled {
                t.push_focus(r, action.hit.clone());
                if visible {
                    t.push_hit_clipped(r, viewport, action.hit.clone());
                }
            }
            let hot = active && hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
            let scale = if font::text_width(action.label) * 2 + 16 <= inner {
                2
            } else {
                1
            };
            match action.style {
                Style::Primary => {
                    widget::button_primary(&mut body, r, action.label, hot, active, scale);
                }
                Style::Secondary => {
                    widget::button_scaled(&mut body, r, action.label, hot, active, scale);
                }
                Style::Quiet => {
                    widget::button_quiet(&mut body, r, action.label, hot, active);
                }
            }
            y += 50;
        }
        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        if metrics.overflows() {
            widget::scrollbar(
                &mut d,
                Rect::new(viewport.right() - 7, top + 2, 6, viewport.h - 4),
                scroll,
                viewport.h,
                height,
            );
        }
        (d, t, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_actions_render_visibly_without_focus_or_hit_targets() {
        let panel = Panel {
            heading: "CONSENT CHECK",
            details: vec![("Item detail".into(), colour::TEXT)],
            copy: "Review carefully before accepting.",
            progress: None,
            actions: vec![
                Button {
                    hit: 1u8,
                    label: "Blocked action",
                    style: Style::Primary,
                    enabled: false,
                },
                Button {
                    hit: 2u8,
                    label: "Secondary",
                    style: Style::Secondary,
                    enabled: true,
                },
                Button {
                    hit: 3u8,
                    label: "Close",
                    style: Style::Quiet,
                    enabled: true,
                },
            ],
        };
        let (draw, targets, metrics) = panel.view((640, 480), SafeArea::ZERO, None, 0);
        assert!(!metrics.overflows());
        let text = draw.texts().concat();
        assert!(text.contains("Blocked action"), "{text}");
        assert!(targets.rect_of(&1).is_none());
        assert!(targets.stops.iter().all(|s| s.main != 1));
        assert_eq!(targets.stops.len(), 2);
        for hit in [2u8, 3u8] {
            let r = targets.rect_of(&hit).unwrap();
            assert_eq!(r.h, 44);
            assert_eq!(targets.hit(r.centre()), Some(hit));
        }
    }

    #[test]
    fn indeterminate_and_percentage_progress_bars_render_cleanly() {
        for (progress, expected) in [
            (Some(42), "42%"),
            (Some(PROGRESS_INDETERMINATE), "Working..."),
        ] {
            let panel = Panel {
                heading: "LOADING",
                details: vec![("https://example.com/mod.zip".into(), colour::TEXT)],
                copy: "Downloading remote archive.",
                progress,
                actions: vec![Button {
                    hit: 0u8,
                    label: "Cancel",
                    style: Style::Quiet,
                    enabled: true,
                }],
            };
            let (draw, targets, _) = panel.view((320, 480), SafeArea::ZERO, None, 0);
            let text = draw.texts().concat();
            assert!(text.contains(expected), "{text}");
            assert!(targets.rect_of(&0).is_some());
        }
    }
}
