//! The local map generator inside the skirmish picker. The client owns the
//! draft and the async work. Drawing a frame never runs or parses a script.

use crate::draw::{DrawList, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};
use crate::mappick::{self, Shown};
use crate::setup::SetupHit;
use crate::widget::{self, ScrollMetrics, Targets};

/// Controls on the generator screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenHit {
    /// Enter from the installed map picker.
    Open,
    /// Step through scripts.
    Design(i32),
    /// Change start count.
    Starts(i32),
    /// Change field size.
    Size(i32),
    /// Change terrain set.
    Theater(i32),
    /// Change custom biome override (`"Auto"` or a loaded biome).
    Biome(i32),
    /// Focus the seed field.
    Seed,
    /// Empty the seed field.
    ClearSeed,
    /// Choose a new map seed and preview it.
    Reroll,
    /// Generate a draft.
    Preview,
    /// Commit the displayed draft and return to setup.
    Use,
    /// Return to the picker without changing its selection.
    Back,
}

/// Borrowed data of a generation recipe and its most recent result.
pub struct GeneratorView<'a> {
    /// Name of the mounted pack.
    pub pack: &'a str,
    /// Selected script.
    pub name: &'a str,
    /// What to expect in play.
    pub description: &'a str,
    /// Player start count.
    pub starts: u8,
    /// Square map side.
    pub size: i32,
    /// Theater display name.
    pub theater: &'a str,
    /// Optional custom biome override display label (`"Auto"` or a biome name).
    pub biome: Option<&'a str>,
    /// Edited decimal digits, possibly empty.
    pub seed: &'a str,
    /// The seed field has focus.
    pub typing: bool,
    /// Only show the seed editor while the touch keyboard is up.
    pub keyboard: bool,
    /// A valid draft exists for the current recipe.
    pub ready: bool,
    /// An error for this recipe, if any.
    pub error: Option<&'a str>,
    /// Draft preview and start markers.
    pub shown: Shown<'a>,
}

fn hit(g: GenHit) -> SetupHit {
    SetupHit::Generate(g)
}

impl GeneratorView<'_> {
    /// Draw the panel. Keep final actions pinned and allow a short viewport
    /// to scroll independently of the map list under it.
    pub fn view(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        hover: Option<Point>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        let full = Rect::new(0, 0, size.0, size.1);
        d.fill(full, colour::BACKDROP);
        let room = safe.clamp_to(size).inset_rect(full);
        let wide = room.w >= 552;
        let w = if wide { (room.w - 16).min(860) } else { room.w };
        let pad = if wide { 12 } else { 8 };
        let left_w = if wide {
            (w * 2 / 5).clamp(236, 294)
        } else {
            w - 2 * pad
        };
        let right_w = if wide { w - 3 * pad - left_w } else { left_w };
        let row_h = if wide && room.h < 400 { 34 } else { 40 };
        let control_rows = if self.biome.is_some() { 7 } else { 6 };
        let controls_h = control_rows * row_h + (control_rows - 1) * 6;
        let lines = font::wrap(self.description, (right_w - 12) * 2 / 3);
        let summary = format!("{} starts   /   {}", self.starts, self.theater);
        let title_h =
            if font::text_width_med(self.name) + font::text_width_med(&summary) + 16 > right_w {
                46
            } else {
                26
            };
        let caption_h = title_h + 24 + 16 * lines.len() as i32;
        // On wide but short phones fit the full map with narrower margins
        // inside its box before resorting to scrolling.
        let mut image_h = right_w / 2 + 4;
        if wide {
            image_h = image_h.min((room.h - 32 - 56 - 2 * pad - caption_h).max(130));
        }
        let error = self
            .error
            .map(|reason| font::wrap(reason, (right_w - 20) * 2 / 3));
        if let Some(reason) = &error {
            image_h = image_h.max(36 + 18 * reason.len() as i32);
        }
        let preview_h = image_h + caption_h;
        let content_h = if wide {
            controls_h.max(preview_h)
        } else {
            preview_h + pad + controls_h
        };
        let h = (32 + 2 * pad + content_h + 56).min(room.h);
        let outer = Rect::new(room.x + (room.w - w) / 2, room.y + (room.h - h) / 2, w, h);
        let y = widget::panel_scaled(&mut d, outer, Some("GENERATE MAP"), 2);
        let hot = |rect: Rect| hover.is_some_and(|p| rect.contains(p));
        if w >= 300 {
            d.text_right_med(
                Rect::new(outer.x + w / 2, outer.y + 1, w / 2 - pad, 30),
                self.pack,
                colour::DIM,
            );
        }
        let x = outer.x + pad;
        if self.keyboard {
            let seed = Rect::new(x, y + 6, w - 2 * pad, 40);
            self.seed_row(&mut d, &mut t, seed, outer, hover);
            if outer.bottom() - seed.bottom() >= 26 {
                d.text_left_med(
                    Rect::new(x, seed.bottom() + 4, seed.w, 18),
                    "Enter a number from 0 to 4294967295",
                    colour::DIM,
                );
            }
            return (d, t, ScrollMetrics::default());
        }

        let foot = outer.bottom() - 56;
        let vp = Rect::new(x, y + pad, w - 2 * pad, (foot - y - 2 * pad).max(0));
        let metrics = ScrollMetrics {
            viewport: vp,
            content_h,
        };
        let scroll = metrics.clamp(scroll);
        let mut body = DrawList::new();
        let top = vp.y - scroll;
        let (px, cy) = if wide {
            (x + left_w + pad, top + (content_h - controls_h) / 2)
        } else {
            (x, top + preview_h + pad)
        };
        let row = |i: i32| Rect::new(x, cy + (row_h + 6) * i, left_w, row_h);
        self.controls(&mut body, &mut t, row, vp, hover);
        let py = top + if wide { (content_h - preview_h) / 2 } else { 0 };
        let image = Rect::new(px, py + title_h, right_w, image_h);
        body.text_left_med(Rect::new(px, py, right_w, 20), self.name, colour::ACCENT);
        body.text_right_med(
            Rect::new(px, image.y - 26, right_w, 20),
            &summary,
            colour::DIM,
        );
        self.preview(&mut body, image, &lines, error.as_deref());
        d.clipped(vp, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        if metrics.overflows() {
            widget::scrollbar_metrics(
                &mut d,
                Rect::new(vp.right() + 1, vp.y, pad - 3, vp.h),
                metrics,
                scroll,
            );
        }

        d.fill(Rect::new(outer.x + 1, foot, w - 2, 1), colour::EDGE);
        let bw = ((vp.w - 12) / 3).min(136);
        let back = Rect::new(x, foot + 8, bw, 40);
        let use_map = Rect::new(vp.right() - bw, back.y, bw, 40);
        let preview = Rect::new(use_map.x - bw - 6, back.y, bw, 40);
        widget::button_quiet(&mut d, back, "Back", hot(back), true);
        widget::button(&mut d, preview, "Preview", hot(preview), true);
        widget::button_primary(&mut d, use_map, "Use map", hot(use_map), self.ready, 1);
        t.push(preview, hit(GenHit::Preview));
        if self.ready {
            t.push(use_map, hit(GenHit::Use));
        }
        t.push(back, hit(GenHit::Back));
        (d, t, metrics)
    }

    fn seed_row(
        &self,
        d: &mut DrawList,
        t: &mut Targets<SetupHit>,
        r: Rect,
        viewport: Rect,
        hover: Option<Point>,
    ) {
        let hot = |rect: Rect| hover.is_some_and(|p| rect.contains(p));
        let clear = Rect::new(r.right() - r.h, r.y, r.h, r.h);
        let input = Rect::new(r.x + 46, r.y, clear.x - r.x - 52, r.h);
        d.text_left_med(Rect::new(r.x, r.y, 46, r.h), "Seed", colour::DIM);
        widget::search_field_scaled(
            d,
            input,
            self.seed,
            "0 to 4294967295",
            self.typing,
            hot(input),
            1,
        );
        t.push_scrolled(input, viewport, hit(GenHit::Seed));
        widget::button(d, clear, "X", hot(clear), !self.seed.is_empty());
        if !self.seed.is_empty() {
            t.push_scrolled(clear, viewport, hit(GenHit::ClearSeed));
        }
    }

    fn controls(
        &self,
        body: &mut DrawList,
        t: &mut Targets<SetupHit>,
        row: impl Fn(i32) -> Rect,
        vp: Rect,
        hover: Option<Point>,
    ) {
        let hot = |rect: Rect| hover.is_some_and(|p| rect.contains(p));
        type Step = fn(i32) -> GenHit;
        let choices: [(&str, &str, Step); 4] = [
            ("Design", self.name, GenHit::Design),
            ("Starts", &self.starts.to_string(), GenHit::Starts),
            (
                "Size",
                &format!("{} x {}", self.size, self.size),
                GenHit::Size,
            ),
            ("Theater", self.theater, GenHit::Theater),
        ];
        for (i, (label, value, step)) in choices.into_iter().enumerate() {
            let (a, b) = widget::choice_touch(body, row(i as i32), label, value, true, 1);
            t.push_choice_scrolled(a, hit(step(-1)), b, hit(step(1)), vp);
        }
        let mut next_row = 4;
        if let Some(biome) = self.biome {
            let (a, b) = widget::choice_touch(body, row(next_row), "Biome", biome, true, 1);
            t.push_choice_scrolled(a, hit(GenHit::Biome(-1)), b, hit(GenHit::Biome(1)), vp);
            next_row += 1;
        }
        self.seed_row(body, t, row(next_row), vp, hover);
        widget::button(
            body,
            row(next_row + 1),
            "Reroll",
            hot(row(next_row + 1)),
            true,
        );
        t.push_scrolled(row(next_row + 1), vp, hit(GenHit::Reroll));
    }

    fn preview(
        &self,
        body: &mut DrawList,
        image: Rect,
        lines: &[String],
        error: Option<&[String]>,
    ) {
        let (px, right_w) = (image.x, image.w);
        if let Some(lines) = error {
            body.fill(image, colour::BACKDROP);
            body.frame(image, colour::BAD);
            let y = image.y + ((image.h - 20 - 18 * lines.len() as i32) / 2).max(4);
            body.text_centred_med(
                Rect::new(px, y, right_w, 18),
                "Cannot generate map",
                colour::BAD,
            );
            for (i, line) in lines.iter().enumerate() {
                body.text_centred_med(
                    Rect::new(px, y + 20 + i as i32 * 18, right_w, 18),
                    line,
                    colour::TEXT,
                );
            }
        } else {
            mappick::draw_preview(
                body,
                image,
                &self.shown,
                "Choose Preview to see this layout",
            );
        }
        let legend = [
            ("Water", [67, 161, 185, 255]),
            ("Ore", [255, 218, 39, 255]),
            ("Gems", [246, 111, 229, 255]),
        ];
        for (i, (label, ink)) in legend.into_iter().enumerate() {
            let x = px + right_w / 2 + (i as i32 - 1) * 70 - 24;
            body.fill(Rect::new(x, image.bottom() + 9, 8, 8), ink);
            body.text_left_med(
                Rect::new(x + 10, image.bottom() + 4, 56, 18),
                label,
                colour::DIM,
            );
        }
        for (i, line) in lines.iter().enumerate() {
            body.text_left_med(
                Rect::new(px, image.bottom() + 24 + 16 * i as i32, right_w, 16),
                line,
                colour::TEXT,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> GeneratorView<'static> {
        GeneratorView {
            pack: "Free Pack",
            name: "Wild Bloom",
            description: "Irregular wetlands. Explore trails between deposits and islands.",
            starts: 8,
            size: 104,
            theater: "Temperate",
            biome: None,
            seed: "4294967295",
            typing: false,
            keyboard: false,
            ready: true,
            error: None,
            shown: Shown::NONE,
        }
    }

    #[test]
    fn sticky_actions_and_scrolled_controls_fit_the_safe_area() {
        let safe = SafeArea {
            top: 16,
            right: 12,
            bottom: 24,
            left: 18,
        };
        for size in [
            (320, 280),
            (360, 620),
            (390, 844),
            (640, 480),
            (844, 390),
            (1366, 768),
        ] {
            let room = safe.inset_rect(Rect::new(0, 0, size.0, size.1));
            let (.., top, metrics) = panel().view(size, safe, None, 0);
            let (_, bottom, _) = panel().view(size, safe, None, metrics.max_scroll());
            for action in [GenHit::Back, GenHit::Preview, GenHit::Use] {
                let r = top.rect_of(&hit(action)).unwrap();
                assert_eq!(bottom.rect_of(&hit(action)), Some(r));
                assert!(r.y >= metrics.viewport.bottom());
            }
            for t in [&top, &bottom] {
                for (r, action) in &t.list {
                    assert_eq!(r.intersect(&room), *r);
                    assert_eq!(t.hit(r.centre()), Some(*action));
                }
            }
            assert!(bottom.rect_of(&hit(GenHit::Reroll)).is_some());
        }
    }

    #[test]
    fn long_mod_designs_leave_room_for_the_preview_summary() {
        use crate::draw::Prim;

        let mut v = panel();
        v.name = "Mod WWWWWWWWWWWWWWWWWWWWWWWW";
        for size in [(320, 480), (640, 480)] {
            let (d, _, _) = v.view(size, SafeArea::ZERO, None, 0);
            let top = |label: &str| {
                d.prims
                    .iter()
                    .find_map(|p| {
                        let Prim::Clip { list, .. } = p else {
                            return None;
                        };
                        list.prims.iter().find_map(|p| match p {
                            Prim::TextMed { text, y, .. } if text == label => Some(*y),
                            _ => None,
                        })
                    })
                    .expect("full preview label")
            };
            assert!(top(v.name) + font::MED_CAP_HEIGHT <= top("8 starts   /   Temperate"));
        }
    }

    #[test]
    fn invalid_draft_has_a_reason_and_no_use_action() {
        let mut v = panel();
        v.ready = false;
        v.error = Some("Map operation 4 failed. Brush radius must be 0 to 92.");
        let (d, t, _) = v.view((320, 480), SafeArea::ZERO, None, 0);
        let text = d.texts().join(" ");
        assert!(text.contains("Cannot generate map"));
        assert!(text.contains(v.error.unwrap()));
        assert!(t.rect_of(&hit(GenHit::Use)).is_none());
        assert!(!t.stops.iter().any(|s| s.main == hit(GenHit::Use)));
        assert!(t.rect_of(&hit(GenHit::Preview)).is_some());
        assert!(t.rect_of(&hit(GenHit::Back)).is_some());
    }

    #[test]
    fn biome_control_renders_and_hits_when_available() {
        let mut v = panel();
        v.biome = Some("Volcanic");
        let (d, t, _) = v.view((640, 480), SafeArea::ZERO, None, 0);
        let text = d.texts().join(" ");
        assert!(text.contains("Biome"), "{text}");
        assert!(text.contains("Volcanic"), "{text}");
        assert!(t.rect_of(&hit(GenHit::Biome(-1))).is_some());
        assert!(t.rect_of(&hit(GenHit::Biome(1))).is_some());
        assert!(t.rect_of(&hit(GenHit::Reroll)).is_some());
    }
}
