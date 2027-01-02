//! The end screen: every player's result (S-0414 claim 7) and the counts
//! the world keeps.

use glasnost_sim::econ::stats;
use glasnost_sim::econ::victory::{Outcome, Verdict};
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::mod_hud::ObjectiveRow;
use crate::widget::{self, ScrollMetrics, Targets};
use glasnost_sim::mod_hud::ObjectiveStatus;

/// Actions still available after the final tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndHit {
    /// Return to the main menu (or leave a co-op room).
    Menu,
    /// Export the complete match.
    Export,
    /// Retry the current campaign mission (or host a fresh co-op room).
    Retry,
    /// Advance to the next eligible campaign mission.
    NextMission,
    /// Play or stop the campaign result audio cue.
    ToggleCue,
}

/// Terminal agreement state for a campaign mission end screen (`#631`).
// nocite: design #631 co-op terminal agreement presentation state
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CampaignAgreementView {
    /// Solo campaign mission (no network agreement required).
    Solo,
    /// Waiting on all co-op peers to confirm the terminal outcome.
    Pending {
        /// Remaining seconds before the local 120 s timeout expires.
        seconds_left: u32,
        /// Warning that leaving before confirmation forfeits local credit.
        forfeit_warning: String,
    },
    /// Unanimous co-op agreement confirmed by the relay/host.
    Confirmed {
        /// Whether this confirmation unlocked new local progress.
        unlocked: bool,
    },
    /// Co-op agreement did not succeed (timeout, mismatch, abort, surrender, disconnect).
    Unconfirmed {
        /// Human-readable reason why progress was not granted.
        reason: String,
    },
}

/// Campaign-specific end screen projection attached to [`End::campaign`] (`#631`).
// nocite: design #631 campaign end screen presentation model
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignEnd {
    /// Localized mission title.
    pub mission_title: String,
    /// Whether the mission succeeded (all humans won, none surrendered, no controller fault).
    pub succeeded: bool,
    /// Optional localized win/loss narrative result text.
    pub result_text: Option<String>,
    /// Final public mission objectives in declared display order.
    pub objectives: Vec<ObjectiveRow>,
    /// Solo or co-op terminal agreement state.
    pub agreement: CampaignAgreementView,
    /// Whether the Retry / New room action is offered.
    pub can_retry: bool,
    /// Whether a Next mission action is offered (held disabled until confirmed).
    pub can_next: bool,
    /// Optional custom label for the Next button (defaults to `"Next mission"`).
    pub next_label: Option<String>,
    /// Whether this was a co-op campaign match.
    pub is_coop: bool,
    /// Optional result audio cue state: `None` = unavailable, `Some(false)` = stopped, `Some(true)` = playing.
    pub cue_playing: Option<bool>,
}

impl CampaignEnd {
    /// Whether the Next mission button is enabled right now (held while co-op
    /// agreement is `Pending` or `Unconfirmed`).
    pub fn next_enabled(&self) -> bool {
        self.can_next
            && matches!(
                self.agreement,
                CampaignAgreementView::Solo | CampaignAgreementView::Confirmed { .. }
            )
    }
}

/// One player's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndRow {
    /// The house's name.
    pub name: String,
    /// Whether it is the local player's house.
    pub local: bool,
    /// Won (S-0414 claim 7).
    pub won: bool,
    /// The built total (S-0414 claim 20).
    pub built: i32,
    /// Kills (S-0414 claim 21).
    pub kills: i32,
    /// Losses (S-0414 claim 21).
    pub losses: i32,
    /// The displayed score (S-0414 claim 23).
    pub score: i32,
}

/// The end screen's model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct End {
    /// The tick in which the game is over (S-0414 claims 8 and 9).
    pub ticks: i32,
    /// A Deathmatch with no surviving player.
    pub draw: bool,
    /// The result duration's active time in 16-ms clock units, *E* of
    /// S-0414's Formulas.
    pub units: i64,
    /// The rows in house order (S-0414 claim 7).
    pub rows: Vec<EndRow>,
    /// Optional campaign mission result projection (`#631`).
    pub campaign: Option<Box<CampaignEnd>>,
}

/// Shared by the results screen and the saved match preview.
pub(crate) fn played_seconds(units: i64) -> i64 {
    // spec: S-0414 Formulas, result duration (T = min(⌊E/60⌋, 359999))
    (units.max(0) / 60).min(359_999)
}

impl End {
    /// Reads the end screen from the world and its outcome, with `units`
    /// of active play time (S-0414 claim 23).
    pub fn from_world(w: &World, outcome: &Outcome, local: Option<HouseId>, units: i64) -> Self {
        let rows = outcome
            .results
            .iter()
            .map(|&(h, v)| {
                let house = &w.houses[h.0 as usize];
                let st = stats::of(w, h);
                EndRow {
                    name: house.name.clone(),
                    local: Some(h) == local,
                    won: v == Verdict::Win,
                    // spec: S-0414 claim 20 (the built total)
                    built: stats::built_total(w, h),
                    // spec: S-0414 claims 19 and 21 (read after play stops)
                    kills: st.kills,
                    losses: st.losses,
                    // spec: S-0414 claim 23 (the displayed score; b = max(p, 0) before it is fixed)
                    score: st.shown.unwrap_or_else(|| stats::displayed(st.score, None)),
                }
            })
            .collect();
        Self {
            ticks: outcome.over,
            draw: glasnost_sim::deathmatch::active(w)
                && outcome.results.iter().all(|(_, v)| *v == Verdict::Loss),
            units,
            rows,
            campaign: None,
        }
    }

    /// The displayed duration as hours, minutes and seconds (S-0414
    /// claim 23 and Formulas).
    pub fn duration(&self) -> (i64, i64, i64) {
        let t = played_seconds(self.units);
        (t / 3600, (t % 3600) / 60, t % 60) // spec: S-0414 Formulas, result duration
    }

    /// The headline for the local player.
    pub fn headline(&self) -> &'static str {
        if let Some(c) = &self.campaign {
            return if c.succeeded {
                "MISSION COMPLETE"
            } else {
                "MISSION FAILED"
            };
        }
        if self.draw {
            return "DRAW";
        }
        match self.rows.iter().find(|r| r.local) {
            Some(r) if r.won => "VICTORY",
            Some(_) => "DEFEAT",
            None => "GAME OVER",
        }
    }

    /// The line under the title: the local player's [`End::headline`], or
    /// with no local player (a watch game) the winners by name.
    ///
    /// design: watch mode (lead request 2026-11-02, an extra not in the
    /// original): no one is told they won or lost; the winning houses are
    /// named in house order, and a game that ends with no winner (S-0414
    /// claim 6) says so.
    pub fn result_line(&self) -> String {
        if self.campaign.is_some() || self.draw || self.rows.iter().any(|r| r.local) {
            return self.headline().to_string();
        }
        let winners: Vec<&str> = self
            .rows
            .iter()
            .filter(|r| r.won)
            .map(|r| r.name.as_str())
            .collect();
        match winners.as_slice() {
            [] => "No winner".to_string(),
            [one] => format!("Winner: {one}"),
            many => format!("Winners: {}", many.join(", ")),
        }
    }

    /// Draws the screen.
    pub fn view(&self, size: (i32, i32), hover: Option<Point>) -> (DrawList, Targets<EndHit>) {
        let (d, t, _) = self.view_scrolled(size, hover, 0);
        (d, t)
    }

    /// Draws the screen with vertical `scroll` (used on compact viewports),
    /// returning scroll bounds alongside the draw list and targets.
    pub fn view_scrolled(
        &self,
        size: (i32, i32),
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<EndHit>, ScrollMetrics) {
        self.view_safe(size, SafeArea::ZERO, hover, scroll)
    }

    /// Draws the screen with vertical `scroll` and device `safe` insets.
    pub fn view_safe(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<EndHit>, ScrollMetrics) {
        if let Some(campaign) = &self.campaign {
            return if geom::is_compact(size) {
                self.view_campaign_compact(size, safe.clamp_to(size), hover, scroll, campaign)
            } else {
                self.view_campaign_desktop(size, safe.clamp_to(size), hover, scroll, campaign)
            };
        }
        if geom::is_compact(size) {
            return self.view_compact(size, safe.clamp_to(size), hover, scroll);
        }
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(
            (w - 520).max(0) / 2,
            (h - 320).max(0) / 2,
            520.min(w),
            320.min(h),
        );
        widget::panel(&mut d, outer, Some("GAME OVER"));
        let head = self.result_line();
        let ink = match head.as_str() {
            "VICTORY" => colour::GOOD,
            "DEFEAT" | "GAME OVER" => colour::BAD,
            // A watch game's winner line is neither good nor bad news.
            _ => colour::ACCENT,
        };
        d.text_centred(Rect::new(outer.x, outer.y + 24, outer.w, 20), &head, ink);
        let (hh, mm, ss) = self.duration();
        let time = format!("Game time {hh}:{mm:02}:{ss:02} ({} ticks)", self.ticks);
        d.text_centred(
            Rect::new(outer.x, outer.y + 46, outer.w, 14),
            &time,
            colour::DIM,
        );
        let x0 = outer.x + 12;
        let cols = [
            (0, "Player"),
            (150, "Result"),
            (220, "Built"),
            (280, "Kills"),
            (340, "Lost"),
            (400, "Score"),
        ];
        let mut y = outer.y + 70;
        for (cx, name) in cols {
            d.text(x0 + cx, y, name, colour::DIM, outer);
        }
        y += 14;
        for (i, r) in self.rows.iter().enumerate() {
            let row = Rect::new(outer.x + 6, y - 2, outer.w - 12, 14);
            if i % 2 == 0 {
                d.fill(row, colour::RAISED);
            }
            let ink = if r.local {
                colour::ACCENT
            } else {
                colour::TEXT
            };
            let result = if self.draw {
                "Draw"
            } else if r.won {
                "Won"
            } else {
                "Lost"
            };
            let values = [
                (0, r.name.clone()),
                (150, result.into()),
                (220, r.built.to_string()),
                (280, r.kills.to_string()),
                (340, r.losses.to_string()),
                (400, r.score.to_string()),
            ];
            for (cx, v) in values {
                d.text(x0 + cx, y, crate::font::fit(&v, 140), ink, outer);
            }
            y += 16;
        }
        let go = Rect::new(outer.right() - 130, outer.bottom() - 32, 118, 22);
        widget::button(
            &mut d,
            go,
            "Main menu",
            hover.is_some_and(|p| go.contains(p)),
            true,
        );
        t.push(go, EndHit::Menu);
        let replay = Rect::new(outer.x + 12, go.y, 136, go.h);
        widget::button(
            &mut d,
            replay,
            "Export replay",
            hover.is_some_and(|p| replay.contains(p)),
            true,
        );
        t.push(replay, EndHit::Export);
        (d, t, ScrollMetrics::default())
    }

    fn view_compact(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<EndHit>, ScrollMetrics) {
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(0, 0, w, h);
        let header_bottom = widget::panel_safe(&mut d, outer, safe, Some("GAME OVER"), 2);
        let inner_x = 1 + safe.left;
        let inner_span = (w - 2 - safe.left - safe.right).max(120);
        let head = self.result_line();
        let ink = match head.as_str() {
            "VICTORY" => colour::GOOD,
            "DEFEAT" | "GAME OVER" => colour::BAD,
            _ => colour::ACCENT,
        };
        let head_r = Rect::new(
            inner_x + 10,
            header_bottom + 6,
            (inner_span - 20).max(0),
            24,
        );
        d.text_centred_scaled(head_r, &head, ink, 2);
        let (hh, mm, ss) = self.duration();
        let time = format!("Game time {hh}:{mm:02}:{ss:02} ({} ticks)", self.ticks);
        let time_r = Rect::new(
            inner_x + 10,
            head_r.bottom() + 2,
            (inner_span - 20).max(0),
            18,
        );
        d.text_centred_med(time_r, &time, colour::DIM);

        let footer_h = 56 + safe.bottom;
        let vp_y = time_r.bottom() + 8;
        let viewport = Rect::new(inner_x, vp_y, inner_span, (h - vp_y - footer_h).max(40));
        let bar_w = 6;
        let pad = 10;
        let inner_w = (viewport.w - pad * 2 - bar_w).max(120);
        let x0 = viewport.x + pad;
        let card_h = 62;
        let gap = 10;
        let content_h = 4 + (self.rows.len() as i32) * (card_h + gap);
        let metrics = ScrollMetrics {
            viewport,
            content_h,
        };
        let scroll = metrics.clamp(scroll);

        let mut body = DrawList::new();
        let mut y = viewport.y + 4 - scroll;
        for r in &self.rows {
            let card = Rect::new(x0, y, inner_w, card_h);
            body.fill(card, colour::RAISED);
            body.frame(
                card,
                if r.local {
                    colour::ACCENT
                } else {
                    colour::EDGE
                },
            );
            let name_ink = if r.local {
                colour::ACCENT
            } else {
                colour::TEXT
            };
            let (result, res_ink) = if self.draw {
                ("Draw", colour::ACCENT)
            } else if r.won {
                ("Won", colour::GOOD)
            } else {
                ("Lost", colour::BAD)
            };
            body.text_left_med(
                Rect::new(card.x + 8, card.y + 6, (inner_w - 76).max(60), 20),
                &r.name,
                name_ink,
            );
            body.text_right_med(
                Rect::new(card.right() - 68, card.y + 6, 62, 20),
                result,
                res_ink,
            );
            let col_w = (inner_w - 16) / 4;
            for (k, (lbl, val)) in [
                ("Built", r.built),
                ("Kills", r.kills),
                ("Lost", r.losses),
                ("Score", r.score),
            ]
            .into_iter()
            .enumerate()
            {
                let cx = card.x + 8 + k as i32 * col_w;
                body.text_left(Rect::new(cx, card.y + 30, col_w, 12), lbl, colour::DIM);
                body.text_left_med(
                    Rect::new(cx, card.y + 42, col_w, 16),
                    &val.to_string(),
                    colour::TEXT,
                );
            }
            y += card_h + gap;
        }
        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        widget::scrollbar_metrics(
            &mut d,
            Rect::new(
                viewport.right() - bar_w,
                viewport.y + 2,
                bar_w,
                (viewport.h - 4).max(0),
            ),
            metrics,
            scroll,
        );

        let footer = Rect::new(
            1,
            viewport.bottom(),
            (w - 2).max(0),
            (h - viewport.bottom() - 1).max(0),
        );
        d.fill(footer, colour::PANEL);
        d.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::EDGE);
        let go_w = ((inner_span - 28) / 2).min(260);
        let go = Rect::new(inner_x + inner_span / 2 + 4, footer.y + 6, go_w, 44);
        widget::button_primary(
            &mut d,
            go,
            "Main menu",
            hover.is_some_and(|p| go.contains(p)),
            true,
            if go_w >= 160 { 2 } else { 1 },
        );
        t.push(go, EndHit::Menu);
        let replay = Rect::new(go.x - 8 - go_w, go.y, go_w, go.h);
        widget::button_scaled(
            &mut d,
            replay,
            "Export replay",
            hover.is_some_and(|p| replay.contains(p)),
            true,
            1,
        );
        t.push(replay, EndHit::Export);
        (d, t, metrics)
    }

    fn campaign_actions(c: &CampaignEnd) -> Vec<(EndHit, String, bool, bool)> {
        // Tuple: (hit, label, enabled, primary)
        let next_ok = c.next_enabled();
        let mut actions = vec![(EndHit::Export, "Export replay".into(), true, false)];
        if c.can_retry {
            let lbl = if c.is_coop { "New room" } else { "Retry" };
            actions.push((EndHit::Retry, lbl.into(), true, !next_ok && !c.succeeded));
        }
        if c.can_next {
            let lbl = c
                .next_label
                .clone()
                .unwrap_or_else(|| "Next mission".into());
            actions.push((EndHit::NextMission, lbl, next_ok, next_ok));
        }
        let menu_lbl = if c.is_coop { "Leave" } else { "Main menu" };
        let menu_primary = !actions.iter().any(|(_, _, _, p)| *p);
        actions.push((EndHit::Menu, menu_lbl.into(), true, menu_primary));
        actions
    }

    fn agreement_lines(c: &CampaignEnd, width: i32) -> Option<(crate::draw::Rgba, Vec<String>)> {
        match &c.agreement {
            CampaignAgreementView::Solo => None,
            CampaignAgreementView::Pending {
                seconds_left,
                forfeit_warning,
            } => {
                let mut lines = font::wrap(
                    &format!("Confirming co-op result ({seconds_left}s remaining)..."),
                    width,
                );
                if !forfeit_warning.is_empty() {
                    lines.extend(font::wrap(forfeit_warning, width));
                }
                Some((colour::ACCENT, lines))
            }
            CampaignAgreementView::Confirmed { unlocked } => {
                let msg = if *unlocked {
                    "Co-op result confirmed - campaign progress unlocked."
                } else {
                    "Co-op result confirmed."
                };
                Some((colour::GOOD, font::wrap(msg, width)))
            }
            CampaignAgreementView::Unconfirmed { reason } => {
                let msg = format!("Result unconfirmed: {reason}");
                Some((colour::BAD, font::wrap(&msg, width)))
            }
        }
    }

    fn view_campaign_desktop(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
        c: &CampaignEnd,
    ) -> (DrawList, Targets<EndHit>, ScrollMetrics) {
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let area = safe.inset_rect(Rect::new(0, 0, w, h));
        let pw = (area.w - 16).clamp(320, 640);
        let ph = (area.h - 16).clamp(300, 480);
        let outer = Rect::new(
            area.x + (area.w - pw) / 2,
            area.y + (area.h - ph) / 2,
            pw,
            ph,
        );
        let title = if c.succeeded {
            "MISSION COMPLETE"
        } else {
            "MISSION FAILED"
        };
        let top = widget::panel_scaled(&mut d, outer, Some(title), 1);
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));

        if let Some(playing) = c.cue_playing {
            let cue_w = 88;
            let cue_r = Rect::new(outer.right() - cue_w - 4, outer.y + 2, cue_w, 16);
            let lbl = if playing { "Stop audio" } else { "Play audio" };
            widget::button(&mut d, cue_r, lbl, hot(cue_r), true);
            t.push(cue_r, EndHit::ToggleCue);
        }

        let inner_x = outer.x + 12;
        let inner_w = (outer.w - 24).max(120);
        let head_ink = if c.succeeded {
            colour::GOOD
        } else {
            colour::BAD
        };
        let mut hdr_y = top + 6;
        d.text_centred_med(
            Rect::new(inner_x, hdr_y, inner_w, 20),
            &c.mission_title,
            head_ink,
        );
        hdr_y += 22;
        let (hh, mm, ss) = self.duration();
        let time = format!("Game time {hh}:{mm:02}:{ss:02} ({} ticks)", self.ticks);
        d.text_centred(Rect::new(inner_x, hdr_y, inner_w, 13), &time, colour::DIM);
        hdr_y += 17;

        if let Some((ink, lines)) = Self::agreement_lines(c, inner_w - 16) {
            let bh = lines.len() as i32 * 13 + 8;
            let box_r = Rect::new(inner_x, hdr_y, inner_w, bh);
            d.fill(box_r, colour::RAISED);
            d.frame(box_r, ink);
            for (i, line) in lines.iter().enumerate() {
                d.text_left(
                    Rect::new(box_r.x + 6, box_r.y + 4 + i as i32 * 13, box_r.w - 12, 13),
                    line,
                    ink,
                );
            }
            hdr_y = box_r.bottom() + 6;
        }

        let footer_h = 38;
        let footer_top = outer.bottom() - footer_h;
        let bar_w = 6;
        let viewport = Rect::new(
            inner_x,
            hdr_y,
            (inner_w - bar_w - 4).max(100),
            (footer_top - hdr_y - 6).max(40),
        );
        let body_w = viewport.w - 4;

        let result_lines: Vec<String> = c
            .result_text
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| font::wrap(s, body_w - 8))
            .unwrap_or_default();
        let obj_lines: Vec<(ObjectiveStatus, Vec<String>)> = c
            .objectives
            .iter()
            .map(|o| (o.status, font::wrap(&o.label, body_w - 44)))
            .collect();

        let mut content_h = 4;
        if !result_lines.is_empty() {
            content_h += result_lines.len() as i32 * 13 + 10;
        }
        if !obj_lines.is_empty() {
            content_h += 16;
            for (_, lines) in &obj_lines {
                content_h += lines.len().max(1) as i32 * 13 + 4;
            }
            content_h += 6;
        }
        if !self.rows.is_empty() {
            content_h += 16 + 14 + self.rows.len() as i32 * 16 + 6;
        }

        let metrics = ScrollMetrics {
            viewport,
            content_h,
        };
        let scroll = metrics.clamp(scroll);
        let mut body = DrawList::new();
        let mut y = viewport.y + 4 - scroll;

        if !result_lines.is_empty() {
            let box_h = result_lines.len() as i32 * 13 + 6;
            let rb = Rect::new(viewport.x, y, body_w, box_h);
            body.fill(rb, colour::RAISED);
            body.frame(rb, colour::EDGE);
            for (i, line) in result_lines.iter().enumerate() {
                body.text_left(
                    Rect::new(rb.x + 4, rb.y + 3 + i as i32 * 13, rb.w - 8, 13),
                    line,
                    colour::TEXT,
                );
            }
            y = rb.bottom() + 6;
        }

        if !obj_lines.is_empty() {
            body.text_left(
                Rect::new(viewport.x, y, body_w, 14),
                "OBJECTIVES",
                colour::ACCENT,
            );
            y += 16;
            for (status, lines) in &obj_lines {
                let (tag, ink) = match status {
                    ObjectiveStatus::Active => ("[ ]", colour::ACCENT),
                    ObjectiveStatus::Complete => ("[v]", colour::GOOD),
                    ObjectiveStatus::Failed => ("[x]", colour::BAD),
                };
                let rh = lines.len().max(1) as i32 * 13 + 2;
                let row_r = Rect::new(viewport.x, y, body_w, rh);
                body.fill(row_r, colour::RAISED);
                body.text_left(Rect::new(row_r.x + 4, row_r.y + 1, 28, 13), tag, ink);
                let text_ink = if *status == ObjectiveStatus::Failed {
                    colour::DIM
                } else {
                    colour::TEXT
                };
                for (i, line) in lines.iter().enumerate() {
                    body.text_left(
                        Rect::new(
                            row_r.x + 34,
                            row_r.y + 1 + i as i32 * 13,
                            (row_r.w - 38).max(20),
                            13,
                        ),
                        line,
                        text_ink,
                    );
                }
                y += rh + 2;
            }
            y += 6;
        }

        if !self.rows.is_empty() {
            body.text_left(
                Rect::new(viewport.x, y, body_w, 14),
                "SUMMARY",
                colour::ACCENT,
            );
            y += 16;
            let cols = [
                (0, "Player"),
                (150, "Result"),
                (220, "Built"),
                (280, "Kills"),
                (340, "Lost"),
                (400, "Score"),
            ];
            for (cx, name) in cols {
                if cx < body_w - 20 {
                    body.text(viewport.x + cx, y, name, colour::DIM, viewport);
                }
            }
            y += 14;
            for (i, r) in self.rows.iter().enumerate() {
                let row = Rect::new(viewport.x, y - 2, body_w, 14);
                if i % 2 == 0 {
                    body.fill(row, colour::RAISED);
                }
                let ink = if r.local {
                    colour::ACCENT
                } else {
                    colour::TEXT
                };
                let result = if self.draw {
                    "Draw"
                } else if r.won {
                    "Won"
                } else {
                    "Lost"
                };
                for (cx, val) in [
                    (0, r.name.clone()),
                    (150, result.into()),
                    (220, r.built.to_string()),
                    (280, r.kills.to_string()),
                    (340, r.losses.to_string()),
                    (400, r.score.to_string()),
                ] {
                    if cx < body_w - 20 {
                        body.text(
                            viewport.x + cx,
                            y,
                            font::fit(&val, (body_w - cx).min(140)),
                            ink,
                            viewport,
                        );
                    }
                }
                y += 16;
            }
        }

        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        widget::scrollbar_metrics(
            &mut d,
            Rect::new(viewport.right() + 4, viewport.y, bar_w, viewport.h),
            metrics,
            scroll,
        );

        d.fill(Rect::new(inner_x, footer_top, inner_w, 1), colour::EDGE);
        let actions = Self::campaign_actions(c);
        let gap = 8;
        let count = actions.len().max(1) as i32;
        let bw = ((inner_w - gap * (count - 1)) / count).max(60);
        let btn_y = footer_top + 7;
        let btn_h = 24;
        for (i, (hit, label, enabled, primary)) in actions.into_iter().enumerate() {
            let r = Rect::new(inner_x + i as i32 * (bw + gap), btn_y, bw, btn_h);
            if primary {
                widget::button_primary(&mut d, r, &label, hot(r), enabled, 1);
            } else if hit == EndHit::Menu {
                widget::button_quiet(&mut d, r, &label, hot(r), enabled);
            } else {
                widget::button(&mut d, r, &label, hot(r), enabled);
            }
            if enabled {
                t.push(r, hit);
            }
        }
        (d, t, metrics)
    }

    fn view_campaign_compact(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
        c: &CampaignEnd,
    ) -> (DrawList, Targets<EndHit>, ScrollMetrics) {
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(0, 0, w, h);
        let title = if c.succeeded {
            "MISSION COMPLETE"
        } else {
            "MISSION FAILED"
        };
        let short = h - safe.top - safe.bottom < 360;
        let header_bottom =
            widget::panel_safe(&mut d, outer, safe, Some(title), if short { 1 } else { 2 });
        let inner_x = 1 + safe.left;
        let inner_span = (w - 2 - safe.left - safe.right).max(120);
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));

        if let Some(playing) = c.cue_playing {
            let cue_w = if inner_span >= 360 { 92 } else { 68 };
            let cue_h = (header_bottom - (safe.top + 3)).clamp(16, 26);
            let cue_r = Rect::new(inner_x + inner_span - cue_w - 4, safe.top + 2, cue_w, cue_h);
            let lbl = if playing { "Stop" } else { "Audio" };
            widget::button(&mut d, cue_r, lbl, hot(cue_r), true);
            t.push(cue_r, EndHit::ToggleCue);
        }

        let actions = Self::campaign_actions(c);
        let single_row = inner_span >= 420 || actions.len() <= 2;
        let cols = if single_row { actions.len().max(1) } else { 2 };
        let btn_rows = actions.len().div_ceil(cols) as i32;
        let btn_h = if short { 36 } else { 40 };
        let btn_gap = 6;
        let footer_inner_h = btn_rows * btn_h + (btn_rows - 1).max(0) * btn_gap + 12;
        let footer_top = (h - safe.bottom - footer_inner_h).max(header_bottom + 48);

        let bar_w = 5;
        let pad = 8;
        let viewport = Rect::new(
            inner_x,
            header_bottom + 2,
            inner_span,
            (footer_top - header_bottom - 4).max(32),
        );
        let inner_w = (viewport.w - pad * 2 - bar_w).max(100);
        let x0 = viewport.x + pad;

        let agreement = Self::agreement_lines(c, inner_w - 12);
        let result_lines: Vec<String> = c
            .result_text
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| font::wrap(s, inner_w - 12))
            .unwrap_or_default();
        let obj_lines: Vec<(ObjectiveStatus, Vec<String>)> = c
            .objectives
            .iter()
            .map(|o| (o.status, font::wrap(&o.label, inner_w - 40)))
            .collect();

        let (hh, mm, ss) = self.duration();
        let time = format!("Game time {hh}:{mm:02}:{ss:02} ({} ticks)", self.ticks);

        let mut content_h = 4 + 20 + 16 + 6;
        if let Some((_, lines)) = &agreement {
            content_h += lines.len() as i32 * 13 + 14;
        }
        if !result_lines.is_empty() {
            content_h += result_lines.len() as i32 * 13 + 14;
        }
        if !obj_lines.is_empty() {
            content_h += 16;
            for (_, lines) in &obj_lines {
                content_h += lines.len().max(1) as i32 * 13 + 6;
            }
            content_h += 4;
        }
        let card_h = 62;
        let card_gap = 8;
        if !self.rows.is_empty() {
            content_h += 16 + self.rows.len() as i32 * (card_h + card_gap);
        }

        let metrics = ScrollMetrics {
            viewport,
            content_h,
        };
        let scroll = metrics.clamp(scroll);

        let mut body = DrawList::new();
        let mut y = viewport.y + 4 - scroll;
        let head_ink = if c.succeeded {
            colour::GOOD
        } else {
            colour::BAD
        };
        body.text_centred_med(Rect::new(x0, y, inner_w, 20), &c.mission_title, head_ink);
        y += 20;
        body.text_centred(Rect::new(x0, y, inner_w, 16), &time, colour::DIM);
        y += 22;

        if let Some((ink, lines)) = &agreement {
            let bh = lines.len() as i32 * 13 + 8;
            let box_r = Rect::new(x0, y, inner_w, bh);
            body.fill(box_r, colour::RAISED);
            body.frame(box_r, *ink);
            for (i, line) in lines.iter().enumerate() {
                body.text_left(
                    Rect::new(box_r.x + 6, box_r.y + 4 + i as i32 * 13, box_r.w - 12, 13),
                    line,
                    *ink,
                );
            }
            y = box_r.bottom() + 6;
        }

        if !result_lines.is_empty() {
            let bh = result_lines.len() as i32 * 13 + 8;
            let box_r = Rect::new(x0, y, inner_w, bh);
            body.fill(box_r, colour::RAISED);
            body.frame(box_r, colour::EDGE);
            for (i, line) in result_lines.iter().enumerate() {
                body.text_left(
                    Rect::new(box_r.x + 6, box_r.y + 4 + i as i32 * 13, box_r.w - 12, 13),
                    line,
                    colour::TEXT,
                );
            }
            y = box_r.bottom() + 6;
        }

        if !obj_lines.is_empty() {
            body.text_left(Rect::new(x0, y, inner_w, 14), "OBJECTIVES", colour::ACCENT);
            y += 16;
            for (status, lines) in &obj_lines {
                let (tag, ink) = match status {
                    ObjectiveStatus::Active => ("[ ]", colour::ACCENT),
                    ObjectiveStatus::Complete => ("[v]", colour::GOOD),
                    ObjectiveStatus::Failed => ("[x]", colour::BAD),
                };
                let rh = lines.len().max(1) as i32 * 13 + 4;
                let row_r = Rect::new(x0, y, inner_w, rh);
                body.fill(row_r, colour::RAISED);
                body.text_left(Rect::new(row_r.x + 4, row_r.y + 2, 26, 13), tag, ink);
                let text_ink = if *status == ObjectiveStatus::Failed {
                    colour::DIM
                } else {
                    colour::TEXT
                };
                for (i, line) in lines.iter().enumerate() {
                    body.text_left(
                        Rect::new(
                            row_r.x + 32,
                            row_r.y + 2 + i as i32 * 13,
                            (row_r.w - 36).max(20),
                            13,
                        ),
                        line,
                        text_ink,
                    );
                }
                y += rh + 2;
            }
            y += 4;
        }

        if !self.rows.is_empty() {
            body.text_left(Rect::new(x0, y, inner_w, 14), "PLAYERS", colour::ACCENT);
            y += 16;
            for r in &self.rows {
                let card = Rect::new(x0, y, inner_w, card_h);
                body.fill(card, colour::RAISED);
                body.frame(
                    card,
                    if r.local {
                        colour::ACCENT
                    } else {
                        colour::EDGE
                    },
                );
                let name_ink = if r.local {
                    colour::ACCENT
                } else {
                    colour::TEXT
                };
                let (result, res_ink) = if self.draw {
                    ("Draw", colour::ACCENT)
                } else if r.won {
                    ("Won", colour::GOOD)
                } else {
                    ("Lost", colour::BAD)
                };
                body.text_left_med(
                    Rect::new(card.x + 8, card.y + 6, (inner_w - 76).max(60), 20),
                    &r.name,
                    name_ink,
                );
                body.text_right_med(
                    Rect::new(card.right() - 68, card.y + 6, 62, 20),
                    result,
                    res_ink,
                );
                let col_w = (inner_w - 16) / 4;
                for (k, (lbl, val)) in [
                    ("Built", r.built),
                    ("Kills", r.kills),
                    ("Lost", r.losses),
                    ("Score", r.score),
                ]
                .into_iter()
                .enumerate()
                {
                    let cx = card.x + 8 + k as i32 * col_w;
                    body.text_left(Rect::new(cx, card.y + 30, col_w, 12), lbl, colour::DIM);
                    body.text_left_med(
                        Rect::new(cx, card.y + 42, col_w, 16),
                        &val.to_string(),
                        colour::TEXT,
                    );
                }
                y += card_h + card_gap;
            }
        }

        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        widget::scrollbar_metrics(
            &mut d,
            Rect::new(
                viewport.right() - bar_w,
                viewport.y + 2,
                bar_w,
                (viewport.h - 4).max(0),
            ),
            metrics,
            scroll,
        );

        let footer = Rect::new(1, footer_top, (w - 2).max(0), (h - footer_top - 1).max(0));
        d.fill(footer, colour::PANEL);
        d.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::EDGE);
        let fx = inner_x + 8;
        let fw = (inner_span - 16).max(100);
        let total_actions = actions.len();
        for (i, (hit, label, enabled, primary)) in actions.into_iter().enumerate() {
            let row = (i / cols) as i32;
            let col = (i % cols) as i32;
            let row_count = if single_row {
                cols as i32
            } else {
                // On 2-column layout with 3 actions, stretch the final row cleanly.
                let remaining = (total_actions - (i / cols) * cols).min(cols);
                remaining.max(1) as i32
            };
            let bw = ((fw - (row_count - 1) * btn_gap) / row_count).max(48);
            let r = Rect::new(
                fx + col * (bw + btn_gap),
                footer.y + 6 + row * (btn_h + btn_gap),
                bw,
                btn_h,
            );
            let short_lbl = if hit == EndHit::Export && bw < 110 {
                "Export"
            } else {
                label.as_str()
            };
            if primary {
                widget::button_primary(&mut d, r, short_lbl, hot(r), enabled, 1);
            } else if hit == EndHit::Menu {
                widget::button_quiet(&mut d, r, short_lbl, hot(r), enabled);
            } else {
                widget::button_scaled(&mut d, r, short_lbl, hot(r), enabled, 1);
            }
            if enabled {
                t.push(r, hit);
            }
        }
        (d, t, metrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(local_won: bool) -> End {
        End {
            ticks: 900,
            draw: false,
            units: 0,
            rows: vec![
                EndRow {
                    name: "Player".into(),
                    local: true,
                    won: local_won,
                    built: 4,
                    kills: 3,
                    losses: 1,
                    score: 50,
                },
                EndRow {
                    name: "Computer".into(),
                    local: false,
                    won: !local_won,
                    built: 5,
                    kills: 1,
                    losses: 3,
                    score: 20,
                },
            ],
            campaign: None,
        }
    }

    // spec: S-0414 claim 23 and Formulas (60 clock units of 16 ms make one displayed second, truncated; capped at 99:59:59)
    #[test]
    fn claim_23_duration() {
        let mut e = end(true);
        e.units = 59;
        assert_eq!(e.duration(), (0, 0, 0));
        e.units = 60;
        assert_eq!(e.duration(), (0, 0, 1));
        e.units = 60 * 3725;
        assert_eq!(e.duration(), (1, 2, 5));
        e.units = i64::MAX;
        assert_eq!(e.duration(), (99, 59, 59));
    }

    #[test]
    fn deathmatch_draw_has_no_losing_rows() {
        let mut e = end(false);
        e.draw = true;
        e.rows[1].won = false;
        let (screen, _) = e.view((640, 480), None);
        let text = screen.texts();
        assert!(text.contains(&"DRAW"));
        assert_eq!(text.iter().filter(|&&s| s == "Draw").count(), 2);
    }

    #[test]
    fn headline_follows_the_local_result() {
        // spec: S-0414 claim 7 (every player house has a result)
        assert_eq!(end(true).headline(), "VICTORY");
        assert_eq!(end(false).headline(), "DEFEAT");
        let mut e = end(true);
        e.rows[0].local = false;
        assert_eq!(e.headline(), "GAME OVER");
    }

    // design: watch mode (lead request 2026-11-02, an extra not in the original): with no local row the winners are named, or no winner
    #[test]
    fn with_no_local_row_the_winners_are_named() {
        let mut e = end(true);
        assert_eq!(e.result_line(), "VICTORY");
        e.rows[0].local = false;
        assert_eq!(e.result_line(), "Winner: Player");
        e.rows[1].won = true;
        assert_eq!(e.result_line(), "Winners: Player, Computer");
        e.rows[0].won = false;
        e.rows[1].won = false;
        assert_eq!(e.result_line(), "No winner");
        let (d, _) = e.view((800, 600), None);
        let texts = d.texts();
        assert!(texts.contains(&"No winner"));
        assert!(!texts.contains(&"VICTORY") && !texts.contains(&"DEFEAT"));
    }

    #[test]
    fn view_lists_rows_and_a_way_back() {
        let (d, t) = end(true).view((800, 600), None);
        let texts = d.texts();
        assert!(texts.contains(&"Computer"));
        assert!(texts.contains(&"Game time 0:00:00 (900 ticks)"));
        let r = t.list[0].0;
        assert_eq!(t.hit(r.centre()), Some(EndHit::Menu));
        assert!(t.rect_of(&EndHit::Export).is_some());
    }

    #[test]
    fn compact_end_screen_fits_cards_and_main_menu_button() {
        for size in [(360, 700), (393, 733), (852, 333)] {
            let (d, t, _) = end(true).view_scrolled(size, None, 0);
            let texts = d.texts();
            assert!(texts.contains(&"VICTORY"));
            assert!(texts.contains(&"Computer"));
            let r = t.list[0].0;
            assert!(r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1);
            assert!(r.h >= 34);
            assert_eq!(t.hit(r.centre()), Some(EndHit::Menu));
            assert!(t.rect_of(&EndHit::Export).is_some());
        }
    }

    fn campaign_end(agreement: CampaignAgreementView, succeeded: bool, is_coop: bool) -> End {
        let mut e = end(succeeded);
        e.campaign = Some(Box::new(CampaignEnd {
            mission_title: "Harbor Landing".into(),
            succeeded,
            result_text: Some("The coastal radar array has been secured by allied forces.".into()),
            objectives: vec![
                ObjectiveRow {
                    label: "Secure northern dock".into(),
                    status: ObjectiveStatus::Complete,
                },
                ObjectiveRow {
                    label: "Destroy patrol boats".into(),
                    status: if succeeded {
                        ObjectiveStatus::Complete
                    } else {
                        ObjectiveStatus::Failed
                    },
                },
            ],
            agreement,
            can_retry: true,
            can_next: succeeded,
            next_label: Some("Next: Citadel".into()),
            is_coop,
            cue_playing: Some(false),
        }));
        e
    }

    #[test]
    fn campaign_end_renders_solo_pending_confirmed_and_unconfirmed_without_overlap() {
        let cases = [
            (
                campaign_end(CampaignAgreementView::Solo, true, false),
                true,
                "Harbor Landing",
            ),
            (
                campaign_end(
                    CampaignAgreementView::Pending {
                        seconds_left: 85,
                        forfeit_warning: "Leaving now forfeits local campaign credit.".into(),
                    },
                    true,
                    true,
                ),
                false,
                "forfeits local campaign credit",
            ),
            (
                campaign_end(
                    CampaignAgreementView::Confirmed { unlocked: true },
                    true,
                    true,
                ),
                true,
                "progress unlocked",
            ),
            (
                campaign_end(
                    CampaignAgreementView::Unconfirmed {
                        reason: "Peer disconnected before confirmation.".into(),
                    },
                    true,
                    true,
                ),
                false,
                "Peer disconnected",
            ),
        ];

        for (model, expect_next, expect_text) in cases {
            for size in [(1280, 720), (800, 600), (360, 640), (320, 568), (568, 320)] {
                let (d, t, _) = model.view_safe(size, SafeArea::ZERO, None, 0);
                let joined = d.texts().join(" ");
                assert!(
                    joined.contains(expect_text),
                    "{size:?} missing {expect_text} in {joined}"
                );
                assert!(joined.contains("Secure northern dock"), "{size:?}");
                assert!(t.rect_of(&EndHit::Menu).is_some(), "{size:?}");
                assert!(t.rect_of(&EndHit::Export).is_some(), "{size:?}");
                assert!(t.rect_of(&EndHit::Retry).is_some(), "{size:?}");
                assert!(t.rect_of(&EndHit::ToggleCue).is_some(), "{size:?}");
                assert_eq!(
                    t.rect_of(&EndHit::NextMission).is_some(),
                    expect_next,
                    "{size:?} Next enabled mismatch"
                );
                // No overlapping targets and every target stays inside screen bounds.
                for (i, (r, hit)) in t.list.iter().enumerate() {
                    assert!(
                        r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
                        "{size:?} {hit:?} offscreen {r:?}"
                    );
                    assert_eq!(t.hit(r.centre()), Some(*hit), "{size:?} {hit:?}");
                    for (other, other_hit) in &t.list[i + 1..] {
                        assert!(
                            r.intersect(other).is_empty(),
                            "{size:?} {hit:?} {r:?} overlaps {other_hit:?} {other:?}"
                        );
                    }
                }
            }
        }
    }
}
