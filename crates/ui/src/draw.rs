//! A GPU-independent list of 2D drawing primitives. Screens and the HUD
//! describe themselves as a [`DrawList`]; the renderer's 2D batch turns the
//! list into draws.

use crate::font;
use crate::geom::{Rect, Scale};

/// An 8-bit RGBA colour.
pub type Rgba = [u8; 4];

/// A primitive, drawn in list order (later ones on top).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prim {
    /// A filled rectangle; alpha below 255 blends over what is under it.
    Fill {
        /// The rectangle.
        rect: Rect,
        /// Its colour.
        rgba: Rgba,
    },
    /// A one-pixel outline just inside `rect`.
    Frame {
        /// The rectangle.
        rect: Rect,
        /// Its colour.
        rgba: Rgba,
    },
    /// A line of text in the interface font, top-left at `x, y`.
    Text {
        /// Left column.
        x: i32,
        /// Top row of the glyph box.
        y: i32,
        /// The text (one line).
        text: String,
        /// Ink colour.
        rgba: Rgba,
        /// When some, a one-pixel outline in this colour drawn under the
        /// ink at the eight neighbouring offsets (text over the
        /// battlefield).
        outline: Option<Rgba>,
        /// Pixels outside are not drawn.
        clip: Rect,
    },
    /// A line of text in the crisp 7×10 medium interface font, top-left at
    /// `x, y` (1:1 logical pixels, uniform 1 px strokes).
    TextMed {
        /// Left column.
        x: i32,
        /// Top row of the glyph box.
        y: i32,
        /// The text (one line).
        text: String,
        /// Ink colour.
        rgba: Rgba,
        /// Pixels outside are not drawn.
        clip: Rect,
    },
    /// A palette-indexed sprite frame, top-left at `x, y`.
    Sprite {
        /// The sprite, as the client registered it.
        id: u32,
        /// The frame.
        frame: u32,
        /// Left column.
        x: i32,
        /// Top row.
        y: i32,
        /// Pixels outside are not drawn.
        clip: Rect,
    },
    /// An RGBA image (such as the rendered map or the radar) stretched to
    /// `rect`.
    Image {
        /// The image, as the client registered it.
        id: u32,
        /// Where it goes.
        rect: Rect,
    },
    /// A line between two pixels (both included).
    Line {
        /// Start.
        from: (i32, i32),
        /// End.
        to: (i32, i32),
        /// Its colour.
        rgba: Rgba,
    },
    /// Diagonal 45° hatching (slope −1) clipped strictly to `rect`: every pixel
    /// `(x, y)` inside `rect` where `((x - rect.x) + (y - rect.y)).rem_euclid(step) == phase`.
    Hatch {
        /// The clipped destination rectangle.
        rect: Rect,
        /// Spacing in logical pixels between consecutive diagonal lines (`> 0`).
        step: i32,
        /// Phase remainder in `0..step`.
        phase: i32,
        /// Its colour.
        rgba: Rgba,
    },
    /// A list in logical pixels drawn at an interface scale (each of its
    /// primitives is clipped in logical pixels, then scaled).
    Layer {
        /// The scale.
        scale: Scale,
        /// The primitives.
        list: DrawList,
    },
    /// A list whose primitives are clipped to `rect` (for scrollable views).
    Clip {
        /// The clip rectangle.
        rect: Rect,
        /// The primitives.
        list: DrawList,
    },
}

/// Medium text percentage (150% -> symmetric 11px tall capitals between 1× and 2×).
pub const TEXT_MED_PCT: i32 = 150;

/// A list of primitives.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawList {
    /// The primitives in drawing order.
    pub prims: Vec<Prim>,
}

impl DrawList {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a filled rectangle.
    pub fn fill(&mut self, rect: Rect, rgba: Rgba) {
        if !rect.is_empty() {
            self.prims.push(Prim::Fill { rect, rgba });
        }
    }

    /// Adds a one-pixel outline.
    pub fn frame(&mut self, rect: Rect, rgba: Rgba) {
        if !rect.is_empty() {
            self.prims.push(Prim::Frame { rect, rgba });
        }
    }

    /// Adds text clipped to `clip`.
    pub fn text(&mut self, x: i32, y: i32, text: impl Into<String>, rgba: Rgba, clip: Rect) {
        self.prims.push(Prim::Text {
            x,
            y,
            text: text.into(),
            rgba,
            outline: None,
            clip,
        });
    }

    /// Adds text clipped to `clip` with a one-pixel [`colour::OUTLINE`]
    /// around its ink, for text over the battlefield, which stays readable
    /// over any ground.
    // design: readable text and display scale (lead's request 2026-11-10)
    pub fn text_outlined(
        &mut self,
        x: i32,
        y: i32,
        text: impl Into<String>,
        rgba: Rgba,
        clip: Rect,
    ) {
        self.prims.push(Prim::Text {
            x,
            y,
            text: text.into(),
            rgba,
            outline: Some(colour::OUTLINE),
            clip,
        });
    }

    /// Adds text centred in `rect` (cut with ".." when too wide).
    pub fn text_centred(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let (x, y, t) = centred(rect, text);
        self.text(x, y, t, rgba, rect);
    }

    /// Adds text centred in `rect` at percentage scale `pct` (e.g. `100`, `150`,
    /// `200`; `150` produces crisp symmetric 11 px tall glyphs on our 5×7 font).
    pub fn text_centred_pct(&mut self, rect: Rect, text: &str, rgba: Rgba, pct: i32) {
        let pct = pct.max(100);
        if pct == 100 {
            self.text_centred(rect, text, rgba);
            return;
        }
        let avail = ((rect.w - 4) * 100 / pct).max(0);
        let t = font::fit(text, avail);
        let tw = (font::text_width(&t) * pct + 50) / 100;
        let th = (7 * pct + 50) / 100;
        let tx = rect.x + (rect.w - tw) / 2;
        let ty = (rect.y + (rect.h - th) / 2).max(rect.y);
        let clip_w = ((rect.right() - tx) * 100 / pct).max(0) + 1;
        let clip_h = ((rect.bottom() - ty) * 100 / pct).max(0) + 1;
        let mut inner = DrawList::new();
        inner.text(0, 0, t, rgba, Rect::new(0, 0, clip_w, clip_h));
        self.prims.push(Prim::Layer {
            scale: Scale {
                percent: pct,
                at: crate::geom::Point::new(tx, ty),
                ui: (clip_w, clip_h),
            },
            list: inner,
        });
    }

    /// Adds medium 7×10 text clipped to `clip`.
    pub fn text_med(&mut self, x: i32, y: i32, text: impl Into<String>, rgba: Rgba, clip: Rect) {
        self.prims.push(Prim::TextMed {
            x,
            y,
            text: text.into(),
            rgba,
            clip,
        });
    }

    /// Adds text centred in `rect` in the native 7×10 medium bitmap face when
    /// `rect` is tall enough (`>= 18`) and the text fits cleanly without
    /// truncation; otherwise falls back to the 5×7 face.
    pub fn text_centred_med(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let w = font::text_width_med(text);
        if rect.h >= 18 && w <= rect.w - 4 {
            let x = rect.x + (rect.w - w) / 2;
            let y = rect.y + (rect.h - font::MED_CAP_HEIGHT) / 2;
            self.text_med(x, y, text, rgba, rect);
        } else {
            self.text_centred(rect, text, rgba);
        }
    }

    /// Adds text centred in `rect`, drawn at whole-number scale `factor` (1 or
    /// 2+; crisp pixel-exact enlargement for touch headers and buttons).
    pub fn text_centred_scaled(&mut self, rect: Rect, text: &str, rgba: Rgba, factor: i32) {
        self.text_centred_pct(rect, text, rgba, factor.max(1) * 100);
    }

    /// [`DrawList::text_centred`] with an outline ([`DrawList::text_outlined`]).
    pub fn text_centred_outlined(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let (x, y, t) = centred(rect, text);
        self.text_outlined(x, y, t, rgba, rect);
    }

    /// Adds text left-aligned in `rect` with a small margin, vertically
    /// centred.
    pub fn text_left(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let (x, y, t) = left(rect, text);
        self.text(x, y, t, rgba, rect);
    }

    /// Adds text left-aligned in `rect` at percentage scale `pct`.
    pub fn text_left_pct(&mut self, rect: Rect, text: &str, rgba: Rgba, pct: i32) {
        let pct = pct.max(100);
        if pct == 100 {
            self.text_left(rect, text, rgba);
            return;
        }
        let (margin, avail) = scaled_left_space(rect.w, pct);
        let t = font::fit(text, avail);
        let th = (7 * pct + 50) / 100;
        let tx = rect.x + margin;
        let ty = (rect.y + (rect.h - th) / 2).max(rect.y);
        let clip_w = ((rect.right() - tx) * 100 / pct).max(0) + 1;
        let clip_h = ((rect.bottom() - ty) * 100 / pct).max(0) + 1;
        let mut inner = DrawList::new();
        inner.text(0, 0, t, rgba, Rect::new(0, 0, clip_w, clip_h));
        self.prims.push(Prim::Layer {
            scale: Scale {
                percent: pct,
                at: crate::geom::Point::new(tx, ty),
                ui: (clip_w, clip_h),
            },
            list: inner,
        });
    }

    /// Adds text left-aligned in `rect` in the native 7×10 medium bitmap face
    /// when `rect` is tall enough (`>= 16`). If the text fits in medium it
    /// draws uncut; if it overflows medium only, falls back to 5×7 if 5×7 fits
    /// uncut, otherwise truncates cleanly in medium.
    pub fn text_left_med(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let avail = (rect.w - 6).max(0);
        if rect.h >= 16 {
            if font::text_width_med(text) <= avail {
                let y = rect.y + (rect.h - font::MED_CAP_HEIGHT) / 2;
                self.text_med(rect.x + 4, y, text, rgba, rect);
                return;
            }
            if font::text_width(text) <= avail {
                self.text_left(rect, text, rgba);
                return;
            }
            let cut = font::fit_med(text, avail);
            let y = rect.y + (rect.h - font::MED_CAP_HEIGHT) / 2;
            self.text_med(rect.x + 4, y, cut, rgba, rect);
        } else {
            self.text_left(rect, text, rgba);
        }
    }

    /// Adds text left-aligned in `rect` unconditionally in the native 7×10
    /// medium bitmap face (cutting with `".."` when wider than `rect`), for
    /// pre-trimmed input fields and headlines.
    pub fn text_left_med_fit(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let cut = font::fit_med(text, (rect.w - 6).max(0));
        let y = rect.y + (rect.h - font::MED_CAP_HEIGHT) / 2;
        self.text_med(rect.x + 4, y, cut, rgba, rect);
    }

    /// Adds text right-aligned in `rect` in the native 7×10 medium bitmap face
    /// when `rect` is tall enough (`>= 16`) and the text fits cleanly.
    pub fn text_right_med(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let w = font::text_width_med(text);
        if rect.h >= 16 && w <= rect.w - 6 {
            let x = rect.right() - w - 4;
            let y = rect.y + (rect.h - font::MED_CAP_HEIGHT) / 2;
            self.text_med(x, y, text, rgba, rect);
        } else {
            let t = font::fit(text, rect.w - 4);
            self.text(
                rect.right() - font::text_width(&t) - 3,
                rect.y + (rect.h - 7) / 2,
                t,
                rgba,
                rect,
            );
        }
    }

    /// Use double size only when the full left-aligned text fits both margins.
    pub(crate) fn left_text_scale(width: i32, text: &str) -> i32 {
        let (_, available) = scaled_left_space(width, 200);
        if font::text_width(text) <= available {
            2
        } else {
            1
        }
    }

    /// Adds text left-aligned in `rect` at whole-number scale `factor`.
    pub fn text_left_scaled(&mut self, rect: Rect, text: &str, rgba: Rgba, factor: i32) {
        self.text_left_pct(rect, text, rgba, factor.max(1) * 100);
    }

    /// [`DrawList::text_left`] with an outline ([`DrawList::text_outlined`]).
    pub fn text_left_outlined(&mut self, rect: Rect, text: &str, rgba: Rgba) {
        let (x, y, t) = left(rect, text);
        self.text_outlined(x, y, t, rgba, rect);
    }

    /// Adds a sprite frame.
    pub fn sprite(&mut self, id: u32, frame: u32, x: i32, y: i32, clip: Rect) {
        self.prims.push(Prim::Sprite {
            id,
            frame,
            x,
            y,
            clip,
        });
    }

    /// Adds an RGBA image.
    pub fn image(&mut self, id: u32, rect: Rect) {
        if !rect.is_empty() {
            self.prims.push(Prim::Image { id, rect });
        }
    }

    /// Adds a line.
    pub fn line(&mut self, from: (i32, i32), to: (i32, i32), rgba: Rgba) {
        self.prims.push(Prim::Line { from, to, rgba });
    }

    /// Adds diagonal 45° hatching clipped strictly to `rect`.
    pub fn hatch(&mut self, rect: Rect, step: i32, phase: i32, rgba: Rgba) {
        if !rect.is_empty() && step > 0 {
            self.prims.push(Prim::Hatch {
                rect,
                step,
                phase: phase.rem_euclid(step),
                rgba,
            });
        }
    }

    /// Appends another list on top of this one.
    pub fn extend(&mut self, other: DrawList) {
        self.prims.extend(other.prims);
    }

    /// Adds `list`, laid out in logical pixels, drawn at `scale`; without
    /// scaling its primitives are appended as they are.
    pub fn scaled(&mut self, scale: Scale, list: DrawList) {
        if scale.is_one() {
            self.extend(list);
        } else if !list.prims.is_empty() {
            self.prims.push(Prim::Layer { scale, list });
        }
    }

    /// Adds `list` clipped to `rect`.
    pub fn clipped(&mut self, rect: Rect, list: DrawList) {
        if !rect.is_empty() && !list.prims.is_empty() {
            self.prims.push(Prim::Clip { rect, list });
        }
    }

    /// Every text string in the list, in order, scaled and clipped layers
    /// included (for tests).
    pub fn texts(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for p in &self.prims {
            match p {
                Prim::Text { text, .. } | Prim::TextMed { text, .. } => out.push(text.as_str()),
                Prim::Layer { list, .. } | Prim::Clip { list, .. } => out.extend(list.texts()),
                _ => {}
            }
        }
        out
    }
}

/// Left inset in screen pixels and remaining width in unscaled font pixels.
fn scaled_left_space(width: i32, pct: i32) -> (i32, i32) {
    let margin = (4 * pct + 50) / 100;
    let available = ((width - margin - 2) * 100 / pct).max(0);
    (margin, available)
}

/// Where text centred in `rect` goes, and the text cut to fit.
fn centred(rect: Rect, text: &str) -> (i32, i32, String) {
    let t = font::fit(text, rect.w - 2);
    let x = rect.x + (rect.w - font::text_width(&t)) / 2;
    let y = rect.y + (rect.h - 7) / 2;
    (x, y, t)
}

/// Where text left-aligned in `rect` goes, and the text cut to fit.
fn left(rect: Rect, text: &str) -> (i32, i32, String) {
    let t = font::fit(text, rect.w - 4);
    let y = rect.y + (rect.h - 7) / 2;
    (rect.x + 3, y, t)
}

/// The interface colour scheme: graphite panels with amber accents (our own
/// design).
pub mod colour {
    use super::Rgba;

    /// Screen background.
    pub const BACKDROP: Rgba = [18, 20, 24, 255];
    /// Panel background.
    pub const PANEL: Rgba = [34, 37, 43, 255];
    /// Raised panel or idle button.
    pub const RAISED: Rgba = [52, 56, 64, 255];
    /// Hovered or active button.
    pub const HOT: Rgba = [78, 70, 44, 255];
    /// Panel and button edges.
    pub const EDGE: Rgba = [96, 102, 112, 255];
    /// Accent (titles, selection).
    pub const ACCENT: Rgba = [232, 176, 64, 255];
    /// Body text.
    pub const TEXT: Rgba = [214, 218, 224, 255];
    /// Dim text: at least 4.5 : 1 against [`RAISED`] and [`PANEL`].
    // design: readable text and display scale (lead's request 2026-11-10)
    pub const DIM: Rgba = [160, 166, 176, 255];
    /// Good (power surplus, legal placement, victory).
    pub const GOOD: Rgba = [96, 200, 112, 255];
    /// Bad (power shortage, illegal placement, defeat).
    pub const BAD: Rgba = [220, 80, 72, 255];
    /// Darkening veil over unavailable cameos.
    pub const VEIL: Rgba = [0, 0, 0, 150];
    /// The keyboard focus mark (a cool colour apart from the amber hover).
    pub const FOCUS: Rgba = [96, 208, 255, 255];
    /// The outline around text over the battlefield.
    // design: readable text and display scale (lead's request 2026-11-10)
    pub const OUTLINE: Rgba = [0, 0, 0, 255];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_rectangles_are_dropped_and_texts_listed() {
        let mut d = DrawList::new();
        d.fill(Rect::new(0, 0, 0, 5), colour::PANEL);
        d.text_centred(Rect::new(0, 0, 100, 20), "Hello", colour::TEXT);
        assert_eq!(d.prims.len(), 1);
        assert_eq!(d.texts(), vec!["Hello"]);
        match &d.prims[0] {
            Prim::Text { x, .. } => assert_eq!(*x, (100 - font::text_width("Hello")) / 2),
            p => panic!("{p:?}"),
        }
    }

    /// The WCAG contrast ratio of two opaque colours, times 100.
    fn contrast(a: Rgba, b: Rgba) -> u32 {
        fn lum(c: Rgba) -> f64 {
            let ch = |v: u8| {
                let s = f64::from(v) / 255.0;
                if s <= 0.040_45 {
                    s / 12.92
                } else {
                    ((s + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
        }
        let (x, y) = (lum(a), lum(b));
        let (hi, lo) = if x > y { (x, y) } else { (y, x) };
        ((hi + 0.05) / (lo + 0.05) * 100.0) as u32
    }

    /// Text colours read on every surface they are drawn on (design:
    /// readable text and display scale, lead's request 2026-11-10): at
    /// least 4.5 : 1, the usual floor for small text.
    #[test]
    fn text_colours_contrast_with_their_backgrounds() {
        for bg in [colour::BACKDROP, colour::PANEL, colour::RAISED, colour::HOT] {
            for ink in [colour::TEXT, colour::ACCENT] {
                assert!(contrast(ink, bg) >= 450, "{ink:?} on {bg:?}");
            }
        }
        for bg in [colour::BACKDROP, colour::PANEL, colour::RAISED] {
            assert!(contrast(colour::DIM, bg) >= 450, "dim on {bg:?}");
        }
    }

    #[test]
    fn outlined_text_lists_once_with_its_outline() {
        let mut d = DrawList::new();
        d.text_centred_outlined(Rect::new(0, 0, 100, 20), "Hello", colour::TEXT);
        d.text_left_outlined(Rect::new(0, 20, 100, 20), "There", colour::TEXT);
        assert_eq!(d.texts(), vec!["Hello", "There"]);
        let mut plain = DrawList::new();
        plain.text_centred(Rect::new(0, 0, 100, 20), "Hello", colour::TEXT);
        match (&d.prims[0], &plain.prims[0]) {
            (
                Prim::Text {
                    x, y, outline: o, ..
                },
                Prim::Text {
                    x: px,
                    y: py,
                    outline: None,
                    ..
                },
            ) => {
                assert_eq!((x, y), (px, py), "the outline does not move the text");
                assert_eq!(*o, Some(colour::OUTLINE));
            }
            p => panic!("{p:?}"),
        }
    }
}
