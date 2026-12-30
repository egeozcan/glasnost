//! The end screen: every player's result (S-0414 claim 7) and the counts
//! the world keeps.

use glasnost_sim::econ::stats;
use glasnost_sim::econ::victory::{Outcome, Verdict};
use glasnost_sim::world::{HouseId, World};

use crate::draw::{DrawList, colour};
use crate::geom::{self, Point, Rect, SafeArea};
use crate::widget::{self, ScrollMetrics, Targets};

/// Actions still available after the final tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndHit {
    /// Return to the main menu.
    Menu,
    /// Export the complete match.
    Export,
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
        if self.draw || self.rows.iter().any(|r| r.local) {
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
}
