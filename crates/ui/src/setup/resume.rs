//! A saved room changes who is connected, never the setup or the armies.
//! Separate controls avoid offering a normal setup edit by accident.

use super::{MAX_SLOTS, RoomFrame, Setup, SetupHit, SetupRules, SlotKind};
use crate::{
    draw::{DrawList, colour},
    font,
    geom::{Point, Rect, SafeArea},
    widget::{self, ScrollMetrics, Targets},
};

/// Original and current participants, indexed by lobby row.
pub struct SavedSeats<'a> {
    /// Ready marks, current names, room actions and chat.
    pub room: &'a RoomFrame,
    /// The original setup. All choices stay fixed.
    pub setup: &'a Setup,
    /// Colour swatches from the restored rules.
    pub rules: &'a SetupRules,
    /// Map name.
    pub map: &'a str,
    /// Completed simulation ticks.
    pub tick: u32,
    /// Names on the file, mapped back to lobby rows.
    pub original: [Option<&'a str>; MAX_SLOTS],
    /// Explicitly approved empty seats.
    pub idle: [bool; MAX_SLOTS],
    /// Member chosen for a host reassignment.
    pub selected: Option<usize>,
    /// True for campaign mission saves where human seats are fixed and
    /// `Move`, `Swap`, `Claim`, and `Set idle` controls are disabled (`#631`).
    pub locked_mission_seats: bool,
}

impl SavedSeats<'_> {
    fn actions(&self, row: usize) -> Vec<(SetupHit, &'static str)> {
        if self.locked_mission_seats {
            return Vec::new();
        }
        let f = self.room;
        let occupied = f.names[row].is_some();
        let mut actions = Vec::new();
        if let Some(from) = self.selected {
            if from == row {
                actions.push((SetupHit::Assign(row), "Cancel"));
            } else {
                actions.push((
                    SetupHit::Seat(from, row),
                    if occupied { "Swap" } else { "Move here" },
                ));
            }
        } else if occupied {
            if f.host {
                actions.push((SetupHit::Assign(row), "Move"));
            }
        } else {
            if let Some(from) = f.mine {
                actions.push((SetupHit::Seat(from, row), "Claim"));
            }
            if f.host {
                let idle = self.idle[row];
                actions.push((
                    SetupHit::Idle(row, !idle),
                    if idle { "Wait" } else { "Set idle" },
                ));
            }
        }
        actions
    }

    /// The same action targets serve pointer, touch and keyboard input.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics, Option<Rect>) {
        let frame = self.room;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        let screen = Rect::new(0, 0, size.0, size.1);
        d.fill(screen, colour::BACKDROP);
        let area = safe.clamp_to(size).inset_rect(screen);
        let width = area.w.min(696);
        let height = area.h.min(684);
        let panel = Rect::new(
            area.x + (area.w - width) / 2,
            area.y + (area.h - height) / 2,
            width,
            height,
        );
        let top = widget::panel_scaled(
            &mut d,
            panel,
            Some(&frame.title),
            if width < 436 || height < 300 { 1 } else { 2 },
        );
        let narrow = width < 490;
        let short = height < 330;
        let pad = if narrow { 8 } else { 14 };
        let w = width - 2 * pad - 5;
        let x = panel.x + pad;
        let row_h = if narrow { 100 } else { 60 };
        let btn_h = if short { 32 } else { 42 };
        let note = frame
            .note
            .as_ref()
            .map(|(s, _)| font::wrap(s, w))
            .unwrap_or_default();
        let footer = panel.bottom() - btn_h - 16 - 13 * note.len() as i32;
        let viewport = Rect::new(x, top, w, (footer - top).max(1));
        let hint = if self.locked_mission_seats {
            if frame.host {
                "Mission seats are fixed. Wait for all players to join and choose Ready before resuming."
            } else {
                "Mission seats are fixed. Choose Ready when you are ready to resume."
            }
        } else if self.selected.is_some() {
            "Choose a destination. Swap exchanges the two players. Cancel keeps the current seats."
        } else if frame.host {
            "Wait for players, move them, or set empty armies idle. Idle armies stay in the game and receive no orders."
        } else {
            "Claim an open army or ask the host to move you. Choose Ready when you have the right seat."
        };
        let lines = font::lines_med(hint, w - 10);
        let show_options = !self.setup.mod_options.is_empty();
        let seats_h = 49
            + lines.len() as i32 * 18
            + row_h * self.setup.players().count() as i32
            + if show_options { 50 } else { 0 };
        let chat_h = if frame.chat.is_some() {
            (viewport.h - seats_h).max(106)
        } else {
            0
        };
        let metrics = ScrollMetrics {
            viewport,
            content_h: seats_h + chat_h,
        };
        let scroll = metrics.clamp(scroll);
        let mut y = top + 8 - scroll;
        let mut body = DrawList::new();
        // A long map title must leave the saved tick visible even when
        // text_left_med falls back to the small face.
        let tick = format!("   /   Tick {}", self.tick);
        let map = font::fit(self.map, w - 6 - font::text_width(&tick) - font::SPACING);
        body.text_left_med(
            Rect::new(x, y, w, 22),
            &format!("{map}{tick}"),
            colour::TEXT,
        );
        y += 25;
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
        if show_options {
            let button = Rect::new(x, y, w, 44);
            widget::button(
                &mut body,
                button,
                "Mod options",
                hot(button) && hot(viewport),
                true,
            );
            t.push_scrolled(button, viewport, SetupHit::ModOptions);
            y += 50;
        }
        for line in lines {
            body.text_left_med(Rect::new(x, y, w, 18), line, colour::DIM);
            y += 18;
        }
        y += 8;
        for (i, s) in self.setup.players() {
            let mine = frame.mine == Some(i);
            let host = frame.host_row == Some(i);
            let ai = s.kind == SlotKind::Ai;
            let name = frame.names[i].as_deref();
            let saved = self.original[i].unwrap_or("Player");
            let r = Rect::new(x, y, w, row_h - 6);
            let focus = self.selected == Some(i);
            body.fill(r, if focus { colour::EDGE } else { colour::RAISED });
            if mine {
                body.frame(r, colour::ACCENT);
            }
            let swatch = s
                .colour
                .and_then(|c| self.rules.colours.get(usize::from(c)))
                .copied()
                .unwrap_or(colour::DIM);
            body.fill(Rect::new(x + 3, y + 3, 4, r.h - 6), swatch);
            let status = if ai {
                "Computer"
            } else if self.idle[i] {
                "Idle"
            } else if host {
                "Host"
            } else if frame.ready[i] {
                "Ready"
            } else if name.is_some() {
                "Joined"
            } else {
                "Open"
            };
            let ink = if frame.ready[i] || host {
                colour::GOOD
            } else if name.is_none() && !ai {
                colour::ACCENT
            } else {
                colour::TEXT
            };
            let text_w = if narrow || self.locked_mission_seats {
                w - 22
            } else {
                w - 206
            };
            let player = name.unwrap_or("No player");
            let title = if ai {
                status.into()
            } else {
                format!(
                    "{}{}   /   {status}",
                    if mine { "You - " } else { "" },
                    player
                )
            };
            body.text_left_med(Rect::new(x + 12, y + 4, text_w, 20), &title, ink);
            let team = s
                .team
                .map_or_else(|| "Solo".into(), |n| format!("Team {n}"));
            let army = format!("Army {}   /   {team}", i + 1);
            let owner = format!("Saved as {saved}");
            let detail = format!("{army}   /   {owner}");
            if font::text_width(&detail) <= text_w - 4 {
                body.text_left(Rect::new(x + 12, y + 26, text_w, 18), &detail, colour::TEXT);
            } else {
                // Both names matter when reclaiming an army. Use the space
                // above the action buttons for a second line.
                body.text_left(Rect::new(x + 12, y + 22, text_w, 12), &army, colour::TEXT);
                body.text_left(Rect::new(x + 12, y + 34, text_w, 12), &owner, colour::TEXT);
            }
            if !ai {
                let actions = self.actions(i);
                let bw = if narrow { (w - 30) / 2 } else { 86 };
                let begin = if narrow {
                    x + 12
                } else {
                    r.right() - 8 - actions.len() as i32 * (bw + 5)
                };
                for (j, (action, label)) in actions.into_iter().enumerate() {
                    let b = Rect::new(
                        begin + j as i32 * (bw + 5),
                        y + if narrow { 47 } else { 7 },
                        bw,
                        40,
                    );
                    widget::button_scaled(
                        &mut body,
                        b,
                        label,
                        hot(b) && hover.is_some_and(|p| viewport.contains(p)),
                        true,
                        1,
                    );
                    t.push_scrolled(b, viewport, action);
                }
            }
            y += row_h;
        }
        let chat = frame.chat.as_ref().and_then(|chat| {
            let r = Rect::new(x, y, w, chat_h - 4);
            let field = crate::chat::view(&mut body, r, &chat.lines, &chat.input, chat.typing)
                .intersect(&viewport);
            (!field.is_empty()).then_some(field)
        });
        d.clipped(viewport, body);
        widget::scrollbar_metrics(
            &mut d,
            Rect::new(viewport.right() + 2, top, 4, viewport.h),
            metrics,
            scroll,
        );
        d.fill(Rect::new(x, footer, w, 1), colour::EDGE);
        let ink = if frame.note.as_ref().is_some_and(|(_, bad)| *bad) {
            colour::BAD
        } else {
            colour::ACCENT
        };
        for (i, line) in note.iter().enumerate() {
            d.text_left(Rect::new(x, footer + 2 + i as i32 * 13, w, 13), line, ink);
        }
        let n = if frame.invite { 3 } else { 2 };
        let bw = (w - (n - 1) * 6) / n;
        let button = |col| Rect::new(x + col * (bw + 6), panel.bottom() - 8 - btn_h, bw, btn_h);
        let back = button(0);
        widget::button_quiet(&mut d, back, "Leave", hot(back), true);
        t.push(back, SetupHit::Back);
        if frame.invite {
            let invite = button(1);
            widget::button(&mut d, invite, "Invite", hot(invite), true);
            t.push(invite, SetupHit::Invite);
        }
        let go = button(n - 1);
        let enabled = frame.go_enabled && (self.locked_mission_seats || self.selected.is_none());
        widget::button_primary(&mut d, go, &frame.go, hot(go), enabled, 1);
        if enabled {
            t.push(go, SetupHit::Start_);
        }
        (d, t, metrics, chat)
    }
}
