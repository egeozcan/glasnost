//! Match files and the observer's replay transport. These controls sit
//! above the game, using the same focus targets as the menus.

use std::borrow::Cow;

use crate::{
    draw::{DrawList, Rgba, colour},
    font,
    geom::{self, Point, Rect, SafeArea},
    widget::{self, ScrollMetrics, Targets},
};

/// Actions on a file dialog or on the replay bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Close the panel or cancel the pending action.
    Back,
    /// Open an existing match file.
    Open,
    /// Write a snapshot with its order history.
    Save,
    /// Write an observer replay.
    Export,
    /// Include the full enabled archives.
    Include,
    /// Look for a missing ZIP.
    Locate,
    /// Supply another ZIP, for example a map.
    Add,
    /// Use the enabled library for a legacy file with no mod list.
    Enabled,
    /// Choose which different versions to try.
    Changes,
    /// Use or omit the changed ZIP at a recorded position.
    ToggleChanged(usize),
    /// Choose a position for the last manually added ZIP.
    Position,
    /// Put the last addition at a missing or skipped position, or at the end.
    Place(Option<usize>),
    /// Reconsider unreadable inclusions after changing other selections.
    RetryIncluded,
    /// Release skipped manual alternatives without clearing the other rows.
    ForgetSkipped,
    /// Remove an additional ZIP.
    Undo,
    /// Restore the saved game.
    Load,
    /// View the journal from tick zero.
    Watch,
    /// Start a new room for the original participants or substitutes.
    Host,
    /// Confirm proceeding with available inputs or reduced verification.
    Continue,
    /// Save before replacing a game.
    SaveFirst,
    /// Leave replay playback.
    Leave,
    /// Page up or down through the details.
    Page(i32),
    /// Seek preview, committed on release.
    Timeline,
    /// Play or pause the recording.
    Play,
    /// Jump to an endpoint.
    Edge(bool),
    /// Skip one tick in either direction.
    Step(i32),
    /// Skip several seconds in either direction.
    Jump(i32),
    /// Change the presentation rate.
    Rate(i32),
    /// Toggle a bookmark.
    Mark,
    /// Previous or next bookmark.
    Bookmark(bool),
    /// Expand the controls.
    More,
    /// Show keyboard and camera help.
    Help,
    /// Stop a long seek.
    CancelSeek,
    /// The bar absorbs hits on the spaces between controls.
    Bar,
}

/// A self-contained, scrolling summary with a fixed action area.
pub struct Panel {
    /// Short heading.
    pub title: &'static str,
    /// Details, warnings and dependency lines.
    pub lines: Vec<(String, Rgba)>,
    /// Include current mods, if this match has shareable archives.
    pub include: Option<bool>,
    /// First action is the primary one. Back is always explicit.
    pub buttons: Vec<(Hit, Cow<'static, str>)>,
}

impl Panel {
    /// A summary without a default action.
    pub fn new(title: &'static str) -> Self {
        Self {
            title,
            lines: vec![],
            include: None,
            buttons: vec![],
        }
    }

    /// A normal line, wrapped at the available width.
    pub fn line(&mut self, text: impl Into<String>) {
        self.lines.push((text.into(), colour::TEXT));
    }

    /// An informational or warning line in the corresponding colour.
    pub fn note(&mut self, text: impl Into<String>, ink: Rgba) {
        self.lines.push((text.into(), ink));
    }

    /// Add a control in keyboard order.
    pub fn button(&mut self, hit: Hit, label: impl Into<Cow<'static, str>>) {
        self.buttons.push((hit, label.into()));
    }

    /// Responsive file dialog. The summary can be paged without a wheel.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<Hit>, ScrollMetrics) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        let screen = Rect::new(0, 0, size.0, size.1);
        let area = safe.clamp_to(size).inset_rect(screen);
        let mut width = (area.w - 16).clamp(120, 544);
        if area.w < 360 {
            width = area.w - 4;
        }
        let pad = if width >= 440 { 16 } else { 8 };
        let narrow = width < 436;
        let short = area.h < 330;
        let header = if short { 24 } else { 36 };
        let gap = if short { 4 } else { 7 };
        let height = if short {
            30
        } else if geom::is_compact(size) {
            42
        } else {
            34
        };
        let cols = if narrow { 2 } else { 3 }.min(self.buttons.len()).max(1);
        let rows = self.buttons.len().div_ceil(cols) as i32;
        let actions = (height + gap) * (rows + i32::from(self.include.is_some())) + gap;
        let line_width = width - 2 * pad - 12;
        let lines: Vec<_> = self
            .lines
            .iter()
            .flat_map(|(s, ink)| {
                font::wrap(s, line_width - 8)
                    .into_iter()
                    .map(|line| (line, *ink))
            })
            .collect();
        let pitch = if short { 14 } else { 17 };
        let content = lines.len() as i32 * pitch + 8;
        let ph = (header + content + actions + 2 * gap).clamp(120, (area.h - 6).max(120));
        let panel = Rect::new(
            area.x + (area.w - width) / 2,
            area.y + (area.h - ph) / 2,
            width,
            ph,
        );
        d.fill(screen, [0, 0, 0, 166]);
        d.fill(panel, colour::PANEL);
        d.frame(panel, colour::EDGE);
        let title = Rect::new(panel.x + 1, panel.y + 1, width - 2, header - 1);
        d.fill(title, colour::RAISED);
        d.fill(
            Rect::new(title.x, title.bottom(), title.w, 1),
            colour::ACCENT,
        );
        d.text_left_med(
            Rect::new(title.x + pad, title.y, title.w - 2 * pad - 64, title.h),
            self.title,
            colour::ACCENT,
        );
        let x = panel.x + pad;
        let mut y = panel.bottom() - actions + gap;
        let vp = Rect::new(
            x,
            title.bottom() + gap,
            width - 2 * pad,
            (y - title.bottom() - 2 * gap).max(1),
        );
        let metrics = ScrollMetrics {
            viewport: vp,
            content_h: content,
        };
        let scroll = metrics.clamp(scroll);
        let mut body = DrawList::new();
        for (i, (line, ink)) in lines.iter().enumerate() {
            let r = Rect::new(x, vp.y + 4 + i as i32 * pitch - scroll, line_width, pitch);
            if i == 0 && font::text_width_med(line) <= r.w - 6 {
                body.text_left_med(r, line, *ink);
            } else {
                body.text_left(r, line, *ink);
            }
        }
        d.clipped(vp, body);
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
        if metrics.overflows() {
            widget::scrollbar_metrics(
                &mut d,
                Rect::new(vp.right() - 5, vp.y, 5, vp.h),
                metrics,
                scroll,
            );
            for (i, label, step, enabled) in [
                (0, "Up", -1, scroll > 0),
                (1, "Dn", 1, scroll < metrics.max_scroll()),
            ] {
                let b = Rect::new(title.right() - 70 + i * 34, title.y + 2, 31, title.h - 4);
                widget::button(&mut d, b, label, hot(b), enabled);
                if enabled {
                    t.push(b, Hit::Page(step));
                }
            }
        }
        if let Some(include) = self.include {
            let r = Rect::new(x, y, vp.w, height);
            widget::checkbox_touch(&mut d, r, "Include current mods", include, hot(r), true, 1);
            t.push(r, Hit::Include);
            y += height + gap;
        }
        for (i, &(hit, ref label)) in self.buttons.iter().enumerate() {
            let count = cols.min(self.buttons.len() - (i / cols) * cols) as i32;
            let w = (vp.w - (count - 1) * gap) / count;
            let r = Rect::new(
                x + (i % cols) as i32 * (w + gap),
                y + (i / cols) as i32 * (height + gap),
                w,
                height,
            );
            if i == 0 && hit != Hit::Back {
                widget::button_primary(&mut d, r, label, hot(r), true, 1);
            } else if hit == Hit::Back {
                widget::button_quiet(&mut d, r, label, hot(r), true);
            } else {
                widget::button(&mut d, r, label, hot(r), true);
            }
            t.push(r, hit);
        }
        (d, t, metrics)
    }
}

/// Display time uses the opening pace. Speed orders inside the recording
/// remain simulation inputs, independent of this clock and the viewer rate.
pub fn elapsed(tick: i32, period_ms: i64) -> String {
    duration(i64::from(tick) * period_ms / 1000)
}

/// The actual clock carried by a save uses the results screen's units.
pub fn played(clock_units: i64) -> String {
    duration(crate::end::played_seconds(clock_units))
}

fn duration(seconds: i64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{:02}:{:02}", seconds / 60, seconds % 60)
    }
}

/// Map a pointer to a completed-tick boundary, including the last pixel.
pub fn scrub(track: Rect, x: i32, end: i32) -> i32 {
    let n = i64::from((track.w - 1).max(1));
    let offset = i64::from(x.saturating_sub(track.x)).clamp(0, n);
    ((offset * i64::from(end) + n / 2) / n) as i32
}

/// The replay transport reads presentation state only. It never advances
/// a game or converts a click into an order.
pub struct Transport<'a> {
    /// Last completed tick.
    pub tick: i32,
    /// Last tick of the whole recording.
    pub end: i32,
    /// Milliseconds per tick at normal playback speed.
    pub period: i64,
    /// Rate choice from quarter to eight times.
    pub rate: usize,
    /// Advancing without a seek.
    pub playing: bool,
    /// Reveal secondary controls.
    pub expanded: bool,
    /// Prospective tick during drag.
    pub preview: Option<i32>,
    /// Current tick and target while jumping.
    pub seeking: Option<(i32, i32)>,
    /// Ordered tick positions.
    pub bookmarks: &'a [i32],
    /// Persistent provenance or a verified final state.
    pub verification: &'a str,
    /// Latest playback notice.
    pub message: &'a str,
}

impl Transport<'_> {
    /// Lay out above the compact dock or beside the desktop observer bar.
    pub fn view(&self, area: Rect, touch: bool, hover: Option<Point>) -> (DrawList, Targets<Hit>) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        if area.w < 150 || area.h < 52 {
            return (d, t);
        }
        let w = (area.w - 12).min(802);
        let narrow = w < 482;
        let tiny = w < 272;
        let gap = if narrow { 4 } else { 6 };
        let row_h = if touch && area.h >= 208 { 38 } else { 26 };
        let main = if self.seeking.is_some() {
            vec![(Hit::CancelSeek, "Cancel seek")]
        } else if self.end == 0 {
            vec![
                (Hit::Export, "Export"),
                (Hit::Help, "Help"),
                (Hit::Leave, "Exit"),
            ]
        } else {
            let play = if self.playing {
                "Pause"
            } else if self.tick == self.end {
                "Again"
            } else {
                "Play"
            };
            let mut row = vec![
                (Hit::Play, play),
                (Hit::Jump(-10), "-10s"),
                (Hit::Jump(10), "+10s"),
            ];
            if !tiny {
                row.extend([(Hit::Rate(-1), "Slower"), (Hit::Rate(1), "Faster")]);
            }
            if !narrow {
                row.extend([
                    (Hit::Step(-1), "-1 tick"),
                    (Hit::Step(1), "+1 tick"),
                    (
                        Hit::Mark,
                        if self.bookmarks.contains(&self.tick) {
                            "Unmark"
                        } else {
                            "Mark"
                        },
                    ),
                ]);
            }
            row.push((Hit::More, if self.expanded { "Less" } else { "More" }));
            if !narrow {
                row.push((Hit::Help, "Help"));
            }
            row
        };
        let rate = ["0.25x", "0.5x", "1x", "2x", "4x", "8x"][self.rate];
        // An open observer list can leave only a strip between the drawer
        // and the menu. Keep the primary action and verification available.
        // Closing the list restores the expanded controls as they were.
        let expanded_rows = if tiny {
            5
        } else if narrow {
            4
        } else {
            3
        };
        let reserved = 52 + 22; // bar header, timeline, margins and a separate notice
        if area.h < reserved + expanded_rows * (15 + gap) {
            let bar = Rect::new(area.x + (area.w - w) / 2, area.bottom() - 49, w, 46);
            d.fill(bar, [20, 24, 29, 245]);
            t.push_hit(bar, Hit::Bar);
            let action = Rect::new(bar.x + 4, bar.y + 4, 68, 38);
            let (hit, label) = main[0];
            let label = if hit == Hit::CancelSeek {
                "Cancel"
            } else {
                label
            };
            let hot = hover.is_some_and(|p| action.contains(p));
            widget::button_primary(&mut d, action, label, hot, true, 1);
            t.push(action, hit);
            let x = action.right() + 4;
            let info = Rect::new(x, bar.y + 4, bar.right() - x - 4, 18);
            let time = format!(
                "{}   Tick {}   {rate}",
                elapsed(self.tick, self.period),
                self.tick
            );
            let notice = if self.verification.is_empty() {
                self.message
            } else {
                self.verification
            };
            d.text_left(info, &font::fit(&time, info.w - 6), colour::ACCENT);
            d.text_left(
                Rect::new(x, info.bottom(), info.w, 18),
                &font::fit(notice, info.w - 6),
                colour::TEXT,
            );
            return (d, t);
        }
        let mut rows = vec![main];
        if self.expanded && self.seeking.is_none() && self.end > 0 {
            if narrow {
                rows.push(vec![
                    (Hit::Step(-1), "-1 tick"),
                    (Hit::Step(1), "+1 tick"),
                    (
                        Hit::Mark,
                        if self.bookmarks.contains(&self.tick) {
                            "Unmark"
                        } else {
                            "Mark"
                        },
                    ),
                    (Hit::Help, "Help"),
                ]);
            }
            if tiny {
                rows.push(vec![(Hit::Rate(-1), "Slower"), (Hit::Rate(1), "Faster")]);
            }
            rows.push(vec![
                (Hit::Edge(false), "Start"),
                (Hit::Bookmark(false), "< Mark"),
                (Hit::Bookmark(true), "Mark >"),
                (Hit::Edge(true), "End"),
            ]);
            rows.push(vec![(Hit::Export, "Export"), (Hit::Leave, "Exit replay")]);
        }
        let rows_n = rows.len() as i32;
        let row_h = row_h.min((area.h - reserved) / rows_n - gap);
        let height = 46 + (row_h + gap) * rows_n;
        let bar = Rect::new(
            area.x + (area.w - w) / 2,
            area.bottom() - height - 5,
            w,
            height,
        );
        d.fill(bar, [20, 24, 29, 245]);
        d.frame(bar, colour::EDGE);
        t.push_hit(bar, Hit::Bar);
        let track = Rect::new(bar.x + 10, bar.y + 18, bar.w - 20, 23);
        let pointer = hover
            .filter(|&p| self.end > 0 && track.contains(p))
            .map(|p| scrub(track, p.x, self.end));
        let time_at = self.tick;
        let status = if let Some((at, to)) = self.seeking {
            format!(
                "SEEKING   {}  /  {}",
                elapsed(at, self.period),
                elapsed(to, self.period)
            )
        } else if self.end == 0 {
            "Opening only   /   Tick 0".into()
        } else if tiny {
            format!(
                "{}   T{}   {}",
                elapsed(time_at, self.period),
                time_at,
                rate
            )
        } else {
            format!(
                "REPLAY   {} / {}   Tick {}   {rate}",
                elapsed(time_at, self.period),
                elapsed(self.end, self.period),
                time_at
            )
        };
        let header = Rect::new(bar.x + 8, bar.y + 2, bar.w - 16, 17);
        let use_med = !narrow && font::text_width_med(&status) <= header.w - 8;
        let used = if use_med {
            d.text_left_med(header, &status, colour::ACCENT);
            font::text_width_med(&status)
        } else {
            d.text_left(header, &status, colour::ACCENT);
            font::text_width(&status)
        } + 16;
        // Scrubbing previews the destination without replacing the clock
        // or the actual tick position, even on a narrow phone.
        let preview = self
            .preview
            .or(pointer)
            .map(|tick| format!("Jump to {}   /   Tick {tick}", elapsed(tick, self.period)));
        let notice = match (
            self.verification,
            preview.as_deref().unwrap_or(self.message),
        ) {
            ("", text) | (text, "") => Cow::Borrowed(text),
            (status, feedback) => Cow::Owned(format!("{status}   /   {feedback}")),
        };
        if !notice.is_empty() {
            let room = header.w - used;
            if font::text_width(&notice) <= room - 8 {
                d.text_left(
                    Rect::new(header.x + used, header.y, room, header.h),
                    &notice,
                    colour::TEXT,
                );
            } else {
                let note = Rect::new(bar.x, bar.y - 22, w, 20);
                d.fill(note, colour::PANEL);
                d.text_centred(note, &font::fit(&notice, w - 6), colour::TEXT);
            }
        }
        let x_at = |tick: i32| {
            track.x + (i64::from(tick) * i64::from(track.w - 1) / i64::from(self.end.max(1))) as i32
        };
        let mid = track.y + track.h / 2;
        d.fill(Rect::new(track.x, mid - 2, track.w, 5), colour::EDGE);
        let head = x_at(self.tick);
        d.fill(
            Rect::new(track.x, mid - 2, head - track.x + 1, 5),
            colour::ACCENT,
        );
        for &tick in self.bookmarks {
            d.fill(Rect::new(x_at(tick) - 1, mid - 8, 3, 7), colour::FOCUS);
        }
        if let Some(tick) = self.preview.or(pointer) {
            d.fill(Rect::new(x_at(tick) - 1, mid - 7, 3, 15), colour::FOCUS);
        }
        d.fill(Rect::new(head - 3, mid - 6, 7, 13), colour::TEXT);
        if self.end > 0 {
            t.push_hit(track, Hit::Timeline);
        }
        let mut y = track.bottom();
        for row in rows {
            let count = row.len() as i32;
            let width = (w - 12 - gap * (count - 1)) / count;
            let mut x = bar.x + (w - width * count - gap * (count - 1)) / 2;
            for (hit, label) in row {
                let r = Rect::new(x, y, width, row_h);
                let hot = hover.is_some_and(|p| r.contains(p));
                let enabled = match hit {
                    Hit::Rate(1) => self.rate < 5,
                    Hit::Rate(-1) => self.rate > 0,
                    Hit::Bookmark(forward) => self.bookmarks.iter().any(|&b| {
                        if forward {
                            b > self.tick
                        } else {
                            b < self.tick
                        }
                    }),
                    Hit::Jump(n) | Hit::Step(n) => {
                        if n > 0 {
                            self.tick < self.end
                        } else {
                            self.tick > 0
                        }
                    }
                    _ => true,
                };
                let label = if font::text_width(label) > width - 6 {
                    match hit {
                        Hit::Step(-1) => "-1",
                        Hit::Step(1) => "+1",
                        Hit::Rate(-1) => "x-",
                        Hit::Rate(1) => "x+",
                        Hit::Mark => "Mark",
                        _ => label,
                    }
                } else {
                    label
                };
                if hit == Hit::Play {
                    widget::button_primary(&mut d, r, label, hot, true, 1);
                } else {
                    widget::button(&mut d, r, label, hot, enabled);
                }
                if enabled {
                    t.push(r, hit);
                }
                x += width + gap;
            }
            y += row_h + gap;
        }
        (d, t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_scrub_endpoints_and_touch_controls_fit() {
        for (w, h) in [(360, 540), (682, 255), (800, 600), (320, 256)] {
            let area = Rect::new(0, 0, w, h);
            let (_, t) = Transport {
                tick: 30,
                end: 100_000_000,
                period: 66,
                rate: 2,
                playing: false,
                expanded: true,
                preview: None,
                seeking: None,
                bookmarks: &[29, 31],
                verification: "",
                message: "",
            }
            .view(area, true, None);
            let r = t.rect_of(&Hit::Timeline).unwrap();
            assert_eq!(scrub(r, r.x, 100_000_000), 0);
            assert_eq!(scrub(r, r.right() - 1, 100_000_000), 100_000_000);
            for (r, hit) in &t.list {
                assert_eq!(*r, r.intersect(&area), "{hit:?}");
                if hit != &Hit::Bar {
                    assert_eq!(t.hit(r.centre()), Some(*hit));
                }
            }
        }
    }

    #[test]
    fn short_observer_drawer_keeps_the_menu_and_verification_in_reach() {
        for size in [(360, 400), (360, 450), (360, 510), (400, 610), (390, 780)] {
            let compact = crate::hud::CompactHud {
                drawer_open: true,
                ..Default::default()
            };
            let (_, area, _, _) = crate::watch::compact_layout(size, compact);
            for expanded in [false, true] {
                let (d, t) = Transport {
                    tick: 772,
                    end: 772,
                    period: 16,
                    rate: 2,
                    playing: false,
                    expanded,
                    preview: None,
                    seeking: None,
                    bookmarks: &[348],
                    verification: "State verified",
                    message: "End of replay",
                }
                .view(area, true, None);
                assert!(d.texts().join(" ").contains("State verified"));
                assert!(t.rect_of(&Hit::Play).is_some());
                for (rect, hit) in &t.list {
                    assert_eq!(*rect, rect.intersect(&area), "{size:?} {hit:?}");
                }
            }
        }
    }

    #[test]
    fn file_dialog_keeps_actions_in_reach_with_long_details() {
        for size in [(360, 700), (852, 280), (800, 600)] {
            let mut p = Panel::new("OPEN MATCH");
            for _ in 0..60 {
                p.line("A long list of mods");
            }
            p.include = Some(false);
            p.button(Hit::Save, "Save game");
            p.button(Hit::Export, "Export replay");
            p.button(Hit::Open, "Load file");
            p.button(Hit::Back, "Back");
            let (_, t, m) = p.view(size, SafeArea::ZERO, None, 0);
            assert!(m.overflows());
            for (r, hit) in &t.list {
                assert!(r.y >= 0 && r.bottom() <= size.1);
                assert_eq!(t.hit(r.centre()), Some(*hit));
            }
        }
    }
}
