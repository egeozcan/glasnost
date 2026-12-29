//! Drawing helpers for the interface's widgets: panels, buttons and choice
//! boxes (our own look). Hit-testing is done by the screens, which keep the
//! rectangle of every target they draw.

use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect, SafeArea};

/// Widgets laid out by a screen: a rectangle per target, topmost last, and
/// the keyboard's focus stops in focus order.
#[derive(Clone, Debug)]
pub struct Targets<T> {
    /// The rectangles and their targets.
    pub list: Vec<(Rect, T)>,
    /// The focus stops, in the order the keyboard moves through them.
    pub stops: Vec<Stop<T>>,
}

/// A keyboard focus stop: one widget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop<T> {
    /// The widget's rectangle (where the focus mark goes).
    pub rect: Rect,
    /// What activating it does.
    pub main: T,
    /// A choice box's previous and next steps (Left and Right).
    pub sides: Option<(T, T)>,
}

impl<T: Clone> Targets<T> {
    /// No targets.
    pub fn new() -> Self {
        Self {
            list: Vec::new(),
            stops: Vec::new(),
        }
    }

    /// Adds a target that is also a focus stop.
    pub fn push(&mut self, rect: Rect, t: T) {
        self.list.push((rect, t.clone()));
        self.push_focus(rect, t);
    }

    /// Keeps a full keyboard stop even when its pointer target is hidden.
    pub(crate) fn push_focus(&mut self, rect: Rect, t: T) {
        self.stops.push(Stop {
            rect,
            main: t,
            sides: None,
        });
    }

    /// Adds a target the pointer reaches but the keyboard focus skips.
    pub fn push_hit(&mut self, rect: Rect, t: T) {
        self.list.push((rect, t));
    }

    /// Adds a pointer-only target clipped to `viewport` (dropped when scrolled
    /// completely out of view).
    pub fn push_hit_clipped(&mut self, rect: Rect, viewport: Rect, t: T) {
        let vis = rect.intersect(&viewport);
        if !vis.is_empty() {
            self.list.push((vis, t));
        }
    }

    /// Adds a scrollable target: pointer hits are clipped to `viewport` so
    /// controls scrolled behind a sticky bar cannot be tapped, while keyboard
    /// focus still knows the stop and its logical rectangle for auto-scrolling.
    pub fn push_scrolled(&mut self, rect: Rect, viewport: Rect, t: T) {
        let vis = rect.intersect(&viewport);
        if !vis.is_empty() {
            self.list.push((vis, t.clone()));
        }
        self.push_focus(rect, t);
    }

    /// Adds a choice box's two halves inside a scrollable `viewport`.
    pub fn push_choice_scrolled(
        &mut self,
        prev_rect: Rect,
        prev: T,
        next_rect: Rect,
        next: T,
        viewport: Rect,
    ) {
        let vp = prev_rect.intersect(&viewport);
        if !vp.is_empty() {
            self.list.push((vp, prev.clone()));
        }
        let vn = next_rect.intersect(&viewport);
        if !vn.is_empty() {
            self.list.push((vn, next.clone()));
        }
        let x = prev_rect.x.min(next_rect.x);
        let y = prev_rect.y.min(next_rect.y);
        let r = prev_rect.right().max(next_rect.right());
        let b = prev_rect.bottom().max(next_rect.bottom());
        self.stops.push(Stop {
            rect: Rect::new(x, y, r - x, b - y),
            main: next.clone(),
            sides: Some((prev, next)),
        });
    }

    /// Adds a choice box's two halves ([`choice`]) as one focus stop:
    /// activating it steps to the next value, Left and Right step either
    /// way.
    pub fn push_choice(&mut self, prev_rect: Rect, prev: T, next_rect: Rect, next: T) {
        self.list.push((prev_rect, prev.clone()));
        self.list.push((next_rect, next.clone()));
        let x = prev_rect.x.min(next_rect.x);
        let y = prev_rect.y.min(next_rect.y);
        let r = prev_rect.right().max(next_rect.right());
        let b = prev_rect.bottom().max(next_rect.bottom());
        self.stops.push(Stop {
            rect: Rect::new(x, y, r - x, b - y),
            main: next.clone(),
            sides: Some((prev, next)),
        });
    }

    /// The topmost target under `p`.
    pub fn hit(&self, p: Point) -> Option<T> {
        self.list
            .iter()
            .rev()
            .find(|(r, _)| r.contains(p))
            .map(|(_, t)| t.clone())
    }

    /// The rectangle of the first target equal to `t`.
    pub fn rect_of(&self, t: &T) -> Option<Rect>
    where
        T: PartialEq,
    {
        self.list.iter().find(|(_, x)| x == t).map(|(r, _)| *r)
    }
}

impl<T: Clone> Default for Targets<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// A keyboard navigation step (the client's keys choose them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    /// The next stop.
    Next,
    /// The previous stop.
    Prev,
    /// A choice's previous value; elsewhere the previous stop.
    Left,
    /// A choice's next value; elsewhere the next stop.
    Right,
    /// Activate the focused stop.
    Activate,
}

/// Where the keyboard focus is on a screen: the focused stop's target,
/// kept across frames so that it stays on its widget while the screen
/// changes around it. The mark shows only after a keyboard step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus<T> {
    /// The focused stop's main target.
    pub at: Option<T>,
    /// Whether the mark is drawn (after a key; a pointer press hides it).
    pub shown: bool,
}

impl<T> Default for Focus<T> {
    fn default() -> Self {
        Self {
            at: None,
            shown: false,
        }
    }
}

impl<T: Clone + PartialEq> Focus<T> {
    /// No focus.
    pub fn new() -> Self {
        Self::default()
    }

    /// The focused stop's place in `t`, when it is still there.
    fn index(&self, t: &Targets<T>) -> Option<usize> {
        let at = self.at.as_ref()?;
        t.stops.iter().position(|s| &s.main == at)
    }

    /// Takes a step on the screen whose targets are `t`. Returns the target
    /// to act on, when the step activates one: [`Nav::Activate`] on the
    /// focused stop, or Left and Right on a choice. The first step with
    /// nothing focused only focuses a stop.
    pub fn nav(&mut self, t: &Targets<T>, n: Nav) -> Option<T> {
        let len = t.stops.len();
        if len == 0 {
            self.at = None;
            return None;
        }
        self.shown = true;
        let i = self.index(t);
        let step = |d: usize| match i {
            Some(i) => (i + d) % len,
            None if d == 1 => 0,
            None => len - 1,
        };
        let to = match (n, i) {
            (Nav::Activate, Some(i)) => return Some(t.stops[i].main.clone()),
            (Nav::Left | Nav::Right, Some(i)) if t.stops[i].sides.is_some() => {
                let (a, b) = t.stops[i].sides.clone().expect("checked");
                return Some(if n == Nav::Left { a } else { b });
            }
            (Nav::Next | Nav::Right | Nav::Activate, _) => step(1),
            (Nav::Prev | Nav::Left, _) => step(len - 1),
        };
        self.at = Some(t.stops[to].main.clone());
        None
    }

    /// Focuses the stop whose main target is `x`, if `t` has one.
    pub fn set(&mut self, t: &Targets<T>, x: &T) -> bool {
        if t.stops.iter().any(|s| &s.main == x) {
            self.at = Some(x.clone());
            self.shown = true;
            true
        } else {
            false
        }
    }

    /// The focused stop's main target, while it is on the screen.
    pub fn target(&self, t: &Targets<T>) -> Option<T> {
        self.index(t).map(|i| t.stops[i].main.clone())
    }

    /// The rectangle the mark goes around, while shown.
    pub fn rect(&self, t: &Targets<T>) -> Option<Rect> {
        self.index(t)
            .filter(|_| self.shown)
            .map(|i| t.stops[i].rect)
    }

    /// Draws the focus mark: a two-pixel outline just outside the focused
    /// widget, in the focus colour (our own look, unlike the amber hover).
    pub fn mark(&self, d: &mut DrawList, t: &Targets<T>) {
        if let Some(r) = self.rect(t) {
            d.frame(r.inset(-2), colour::FOCUS);
            d.frame(r.inset(-3), colour::FOCUS);
        }
    }
}

/// Scroll bounds reported by a compact scrollable screen, so the client can
/// clamp scroll offsets, handle wheel/touch drags and auto-reveal keyboard
/// focus stops.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollMetrics {
    /// The visible scroll viewport in logical UI pixels.
    pub viewport: Rect,
    /// Total height of the scrollable content in logical UI pixels.
    pub content_h: i32,
}

impl ScrollMetrics {
    /// The largest valid vertical scroll offset.
    pub fn max_scroll(self) -> i32 {
        (self.content_h - self.viewport.h).max(0)
    }

    /// Clamps `scroll` to `0 ..= max_scroll()`.
    pub fn clamp(self, scroll: i32) -> i32 {
        scroll.clamp(0, self.max_scroll())
    }

    /// True when content exceeds the viewport height and can scroll.
    pub fn overflows(self) -> bool {
        self.max_scroll() > 0
    }
}

/// A panel with an optional title strip.
pub fn panel(d: &mut DrawList, r: Rect, title: Option<&str>) {
    panel_scaled(d, r, title, 1);
}

/// A panel whose optional title strip scales its text by `text_scale` (1 or 2).
/// Returns the y coordinate directly below the title bar (or `r.y + 1` with no title).
pub fn panel_scaled(d: &mut DrawList, r: Rect, title: Option<&str>, text_scale: i32) -> i32 {
    panel_safe(d, r, SafeArea::ZERO, title, text_scale)
}

/// Full-bleed panel whose title bar bleeds to `r.y` while placing title text
/// cleanly below `safe.top` and between `safe.left` / `safe.right`.
pub fn panel_safe(
    d: &mut DrawList,
    r: Rect,
    safe: SafeArea,
    title: Option<&str>,
    text_scale: i32,
) -> i32 {
    d.fill(r, colour::PANEL);
    d.frame(r, colour::EDGE);
    if let Some(t) = title {
        let strip_h = if text_scale >= 2 { 30 } else { 18 };
        let top = safe.top.max(0);
        let strip_bg = Rect::new(r.x + 1, r.y + 1, (r.w - 2).max(0), top + strip_h);
        d.fill(strip_bg, colour::RAISED);
        d.fill(
            Rect::new(r.x + 1, strip_bg.bottom(), (r.w - 2).max(0), 1),
            colour::ACCENT,
        );
        let text_r = Rect::new(
            r.x + 1 + safe.left.max(0),
            r.y + 1 + top,
            (r.w - 2 - safe.left.max(0) - safe.right.max(0)).max(0),
            strip_h,
        );
        d.text_left_scaled(text_r, t, colour::ACCENT, text_scale);
        strip_bg.bottom() + 1
    } else {
        r.y + 1 + safe.top.max(0)
    }
}

/// A push button. `hot` when hovered or active; disabled buttons are dim.
pub fn button(d: &mut DrawList, r: Rect, label: &str, hot: bool, enabled: bool) {
    button_scaled(d, r, label, hot, enabled, 1);
}

/// A push button with text drawn at `text_scale` (1 or 2). Disabled buttons
/// omit the amber corner notch so they read unmistakably as inactive.
pub fn button_scaled(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    hot: bool,
    enabled: bool,
    text_scale: i32,
) {
    d.fill(
        r,
        if !enabled {
            colour::PANEL
        } else if hot {
            colour::HOT
        } else {
            colour::RAISED
        },
    );
    d.frame(
        r,
        if hot && enabled {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    // A notch in the top-left corner for active buttons: part of our own look.
    if enabled {
        let notch = if text_scale >= 2 { 5 } else { 3 };
        d.fill(Rect::new(r.x, r.y, notch, 1), colour::ACCENT);
        d.fill(Rect::new(r.x, r.y, 1, notch), colour::ACCENT);
    }
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    if text_scale == 1 && r.h >= 30 {
        d.text_centred_med(r, label, ink);
    } else {
        d.text_centred_scaled(r, label, ink, text_scale);
    }
}

/// A quieter secondary button (for Back / Leave / Reset / Cancel) that leaves
/// primary actions visually dominant.
pub fn button_quiet(d: &mut DrawList, r: Rect, label: &str, hot: bool, enabled: bool) {
    d.fill(
        r,
        if hot && enabled {
            colour::HOT
        } else {
            colour::PANEL
        },
    );
    d.frame(
        r,
        if hot && enabled {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    if r.h >= 30 {
        d.text_centred_med(r, label, ink);
    } else {
        d.text_centred(r, label, ink);
    }
}

/// A primary call-to-action button with crisp amber outline when enabled.
pub fn button_primary(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    hot: bool,
    enabled: bool,
    text_scale: i32,
) {
    button_scaled(d, r, label, hot, enabled, text_scale);
    if enabled {
        d.frame(r, colour::ACCENT);
    }
}

/// A touch-friendly colour choice stepper that renders an inline colour swatch
/// (or a 4-quadrant multicolour swatch when `swatch` is `None` for Random)
/// beside the colour name.
pub fn choice_swatch_touch(
    d: &mut DrawList,
    r: Rect,
    value: &str,
    swatch: Option<Rgba>,
    enabled: bool,
    text_scale: i32,
) -> (Rect, Rect) {
    d.fill(r, colour::RAISED);
    d.frame(r, colour::EDGE);
    let cap_w = (r.h.min(r.w / 4)).clamp(16, 30);
    let left_cap = Rect::new(r.x + 1, r.y + 1, cap_w, (r.h - 2).max(0));
    let right_cap = Rect::new(r.right() - 1 - cap_w, r.y + 1, cap_w, (r.h - 2).max(0));
    if enabled {
        d.fill(left_cap, colour::PANEL);
        d.fill(right_cap, colour::PANEL);
        d.fill(
            Rect::new(left_cap.right(), r.y + 1, 1, (r.h - 2).max(0)),
            colour::EDGE,
        );
        d.fill(
            Rect::new(right_cap.x - 1, r.y + 1, 1, (r.h - 2).max(0)),
            colour::EDGE,
        );
    }
    let arrow_ink = if enabled { colour::ACCENT } else { colour::DIM };
    d.text_centred_scaled(left_cap, "<", arrow_ink, text_scale);
    d.text_centred_scaled(right_cap, ">", arrow_ink, text_scale);
    let mid = Rect::new(
        left_cap.right() + 4,
        r.y,
        (right_cap.x - left_cap.right() - 8).max(0),
        r.h,
    );
    let sq = 14.min((r.h - 8).max(8));
    let gap = 5;
    let use_med = text_scale == 1 && r.h >= 30 && sq + gap + font::text_width_med(value) <= mid.w;
    let tw = if use_med {
        font::text_width_med(value)
    } else {
        font::text_width(value) * text_scale.max(1)
    };
    let total = (sq + gap + tw).min(mid.w);
    let sx = mid.x + (mid.w - total).max(0) / 2;
    let sy = mid.y + (mid.h - sq) / 2;
    let sw_r = Rect::new(sx, sy, sq, sq);
    match swatch {
        Some(rgb) => {
            d.fill(sw_r, rgb);
            d.frame(sw_r, colour::OUTLINE);
        }
        None => {
            // Multicolour 2x2 swatch for Random so it is never mistaken for a chosen colour.
            let hw = sq / 2;
            let hh = sq / 2;
            d.fill(Rect::new(sx, sy, hw, hh), [220, 70, 70, 255]);
            d.fill(Rect::new(sx + hw, sy, sq - hw, hh), [80, 160, 235, 255]);
            d.fill(Rect::new(sx, sy + hh, hw, sq - hh), [90, 200, 100, 255]);
            d.fill(
                Rect::new(sx + hw, sy + hh, sq - hw, sq - hh),
                [235, 190, 60, 255],
            );
            d.frame(sw_r, colour::OUTLINE);
        }
    }
    let text_x = sw_r.right() + gap;
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    let val_r = Rect::new(text_x, mid.y, (mid.right() - text_x).max(0), mid.h);
    if use_med {
        d.text_left_med(val_r, value, ink);
    } else {
        d.text_left_scaled(val_r, value, ink, text_scale);
    }
    let half = r.w / 2;
    (
        Rect::new(r.x, r.y, half, r.h),
        Rect::new(r.x + half, r.y, r.w - half, r.h),
    )
}

/// A touch-friendly choice box with visible `<` and `>` end caps, returning
/// the previous and next hit rectangles (each covering half the value box for
/// forgiving finger taps).
pub fn choice_touch(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    value: &str,
    enabled: bool,
    text_scale: i32,
) -> (Rect, Rect) {
    let split = if label.is_empty() { 0 } else { r.w * 2 / 5 };
    let label_r = Rect::new(r.x, r.y, split, r.h);
    let value_r = Rect::new(r.x + split, r.y, r.w - split, r.h);
    if !label.is_empty() {
        if text_scale == 1 && r.h >= 30 {
            d.text_left_med(label_r, label, colour::DIM);
        } else {
            d.text_left_scaled(label_r, label, colour::DIM, text_scale);
        }
    }
    d.fill(value_r, colour::RAISED);
    d.frame(value_r, colour::EDGE);
    let cap_w = (r.h.min(value_r.w / 4)).clamp(14, 28);
    let left_cap = Rect::new(value_r.x + 1, value_r.y + 1, cap_w, value_r.h - 2);
    let right_cap = Rect::new(
        value_r.right() - 1 - cap_w,
        value_r.y + 1,
        cap_w,
        value_r.h - 2,
    );
    if enabled {
        d.fill(left_cap, colour::PANEL);
        d.fill(right_cap, colour::PANEL);
        d.fill(
            Rect::new(left_cap.right(), value_r.y + 1, 1, value_r.h - 2),
            colour::EDGE,
        );
        d.fill(
            Rect::new(right_cap.x - 1, value_r.y + 1, 1, value_r.h - 2),
            colour::EDGE,
        );
    }
    let arrow_ink = if enabled { colour::ACCENT } else { colour::DIM };
    d.text_centred_scaled(left_cap, "<", arrow_ink, text_scale);
    d.text_centred_scaled(right_cap, ">", arrow_ink, text_scale);
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    let mid = Rect::new(
        left_cap.right() + 2,
        value_r.y,
        (right_cap.x - left_cap.right() - 4).max(0),
        value_r.h,
    );
    if text_scale == 1 && value_r.h >= 30 {
        d.text_centred_med(mid, value, ink);
    } else {
        d.text_centred_scaled(mid, value, ink, text_scale);
    }
    let half = value_r.w / 2;
    (
        Rect::new(value_r.x, value_r.y, half, value_r.h),
        Rect::new(value_r.x + half, value_r.y, value_r.w - half, value_r.h),
    )
}

/// A touch-friendly checkbox row filling `r`.
pub fn checkbox_touch(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    on: bool,
    hot: bool,
    enabled: bool,
    text_scale: i32,
) {
    d.fill(
        r,
        if hot && enabled {
            colour::HOT
        } else {
            colour::PANEL
        },
    );
    d.frame(
        r,
        if hot && enabled {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let sq = if r.h >= 28 { 16 } else { 12 };
    let box_r = Rect::new(r.x + 8, r.y + (r.h - sq) / 2, sq, sq);
    d.fill(box_r, colour::RAISED);
    d.frame(
        box_r,
        if on || (hot && enabled) {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    if on {
        d.fill(box_r.inset(3), colour::ACCENT);
    }
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    let text_x = box_r.right() + 6;
    let label_r = Rect::new(text_x, r.y, (r.right() - text_x - 4).max(0), r.h);
    if text_scale == 1 && r.h >= 30 {
        d.text_left_med(label_r, label, ink);
    } else {
        d.text_left_scaled(label_r, label, ink, text_scale);
    }
}

/// A stacked one-line text field (label above a full-width input box) for
/// narrow mobile viewports. Returns the input box rectangle.
pub fn text_field_stacked(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    value: &str,
    focused: bool,
    hot: bool,
    text_scale: i32,
) -> Rect {
    let label_h = if r.h >= 54 { 16 } else { 12 };
    let label_r = Rect::new(r.x, r.y, r.w, label_h);
    if label_h >= 16 {
        d.text_left_med(label_r, label, colour::DIM);
    } else {
        d.text_left_scaled(label_r, label, colour::DIM, 1);
    }
    let box_r = Rect::new(r.x, r.y + label_h + 2, r.w, (r.h - label_h - 2).max(20));
    d.fill(box_r, if focused { colour::HOT } else { colour::RAISED });
    d.frame(
        box_r,
        if focused || hot {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let inner_r = Rect::new(box_r.x + 4, box_r.y, (box_r.w - 8).max(0), box_r.h);
    if text_scale == 1 && box_r.h >= 30 {
        let shown = font::tail_fit_med(value, (box_r.w - 14).max(0), focused);
        d.text_left_med_fit(inner_r, &shown, colour::TEXT);
    } else {
        let sc = text_scale.max(1);
        let inner_w = ((box_r.w - 14) / sc).max(0);
        let shown = tail_fit(value, inner_w, focused);
        d.text_left_scaled(inner_r, &shown, colour::TEXT, sc);
    }
    box_r
}

/// A search field with text drawn at `text_scale` (1 or 2; touch-sized fields
/// with `r.h >= 30` and `text_scale == 1` render in the native 7×10 medium face).
pub fn search_field_scaled(
    d: &mut DrawList,
    r: Rect,
    value: &str,
    placeholder: &str,
    focused: bool,
    hot: bool,
    text_scale: i32,
) -> Rect {
    if text_scale <= 1 && r.h < 30 {
        return search_field(d, r, value, placeholder, focused, hot);
    }
    d.fill(r, if focused { colour::HOT } else { colour::RAISED });
    d.frame(
        r,
        if focused || hot {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let inner = Rect::new(r.x + 4, r.y, (r.w - 8).max(0), r.h);
    if text_scale <= 1 {
        let avail = (r.w - 14).max(0);
        if value.is_empty() && !focused {
            d.text_left_med_fit(inner, placeholder, colour::DIM);
        } else {
            let shown = font::tail_fit_med(value, avail, focused);
            d.text_left_med_fit(inner, &shown, colour::TEXT);
        }
    } else {
        let sc = text_scale.max(1);
        let avail = ((r.w - 14) / sc).max(0);
        if value.is_empty() && !focused {
            d.text_left_scaled(inner, &font::fit(placeholder, avail), colour::DIM, sc);
        } else {
            d.text_left_scaled(inner, &tail_fit(value, avail, focused), colour::TEXT, sc);
        }
    }
    r
}

/// Draws a sleek vertical scrollbar indicator inside `track` using
/// [`ScrollMetrics`], preventing argument-order mixups.
pub fn scrollbar_metrics(d: &mut DrawList, track: Rect, metrics: ScrollMetrics, scroll: i32) {
    scrollbar(d, track, scroll, metrics.viewport.h, metrics.content_h);
}

/// Draws a sleek vertical scrollbar indicator inside `track` when `content_h`
/// exceeds `viewport_h`.
pub fn scrollbar(d: &mut DrawList, track: Rect, scroll: i32, viewport_h: i32, content_h: i32) {
    if content_h <= viewport_h || track.w <= 0 || track.h <= 4 {
        return;
    }
    d.fill(track, colour::BACKDROP);
    let th = ((i64::from(track.h) * i64::from(viewport_h)) / i64::from(content_h)).max(16) as i32;
    let th = th.min(track.h);
    let max_scroll = (content_h - viewport_h).max(1);
    let span = track.h - th;
    let ty = track.y
        + ((i64::from(span) * i64::from(scroll.clamp(0, max_scroll))) / i64::from(max_scroll))
            as i32;
    d.fill(
        Rect::new(track.x + 1, ty, (track.w - 2).max(1), th),
        colour::EDGE,
    );
}

/// Draws subtle translucent fade bands at the top and/or bottom of a scroll
/// viewport when off-screen content lies past that edge.
pub fn scroll_fades(d: &mut DrawList, metrics: ScrollMetrics, scroll: i32) {
    let max_s = metrics.max_scroll();
    if max_s <= 0 || metrics.viewport.h < 24 {
        return;
    }
    let vp = metrics.viewport;
    let scroll = scroll.clamp(0, max_s);
    if scroll > 0 {
        for (i, alpha) in [(0, 175u8), (4, 110), (8, 55)] {
            d.fill(Rect::new(vp.x, vp.y + i, vp.w, 4), [14, 16, 20, alpha]);
        }
    }
    if scroll < max_s {
        for (i, alpha) in [(4, 175u8), (8, 110), (12, 55)] {
            d.fill(
                Rect::new(vp.x, vp.bottom() - i, vp.w, 4),
                [14, 16, 20, alpha],
            );
        }
    }
}

/// A choice box: a label on the left and the current value between arrow
/// marks on the right. Returns the rectangles of the "previous" and "next"
/// halves of the value box.
pub fn choice(d: &mut DrawList, r: Rect, label: &str, value: &str, enabled: bool) -> (Rect, Rect) {
    // Without a label (a table cell) the value takes the whole width.
    // design: readable text and display scale (lead's request 2026-11-10)
    let split = if label.is_empty() { 0 } else { r.w * 2 / 5 };
    let label_r = Rect::new(r.x, r.y, split, r.h);
    let value_r = Rect::new(r.x + split, r.y, r.w - split, r.h);
    d.text_left(label_r, label, colour::DIM);
    d.fill(value_r, colour::RAISED);
    d.frame(value_r, colour::EDGE);
    let ink = if enabled { colour::TEXT } else { colour::DIM };
    d.text_left(value_r, "<", colour::ACCENT);
    let arrow = Rect::new(value_r.right() - 9, value_r.y, 9, value_r.h);
    d.text_left(arrow, ">", colour::ACCENT);
    d.text_centred(
        Rect::new(value_r.x + 8, value_r.y, value_r.w - 16, value_r.h),
        value,
        ink,
    );
    let half = value_r.w / 2;
    (
        Rect::new(value_r.x, value_r.y, half, value_r.h),
        Rect::new(value_r.x + half, value_r.y, value_r.w - half, value_r.h),
    )
}

/// A one-line text field: a label on the left, the text in a box on the
/// right, with a caret when `focused`. Returns the box. Text too wide for
/// the box shows its end.
pub fn text_field(
    d: &mut DrawList,
    r: Rect,
    label: &str,
    value: &str,
    focused: bool,
    hot: bool,
) -> Rect {
    let split = r.w * 2 / 5;
    let label_r = Rect::new(r.x, r.y, split, r.h);
    let box_r = Rect::new(r.x + split, r.y, r.w - split, r.h);
    d.text_left(label_r, label, colour::DIM);
    d.fill(box_r, if focused { colour::HOT } else { colour::RAISED });
    d.frame(
        box_r,
        if focused || hot {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let shown = tail_fit(value, box_r.w - 12, focused);
    d.text_left(
        Rect::new(box_r.x + 3, box_r.y, box_r.w - 6, box_r.h),
        &shown,
        colour::TEXT,
    );
    box_r
}

/// A one-line text field without a label: the text in the box `r`, or
/// `placeholder` dimmed while the text is empty and the field not focused,
/// with a caret when `focused`. Returns the box (design: map picker
/// (lead's request 2026-11-13)).
pub fn search_field(
    d: &mut DrawList,
    r: Rect,
    value: &str,
    placeholder: &str,
    focused: bool,
    hot: bool,
) -> Rect {
    d.fill(r, if focused { colour::HOT } else { colour::RAISED });
    d.frame(
        r,
        if focused || hot {
            colour::ACCENT
        } else {
            colour::EDGE
        },
    );
    let inner = Rect::new(r.x + 3, r.y, r.w - 6, r.h);
    if value.is_empty() && !focused {
        d.text_left(inner, &font::fit(placeholder, r.w - 12), colour::DIM);
    } else {
        d.text_left(inner, &tail_fit(value, r.w - 12, focused), colour::TEXT);
    }
    r
}

/// The end of `s` that fits in `width` pixels, with a caret when `caret`.
///
/// design: render (#126): one pass, dropping characters from the front
/// of the advances' sum until the rest and the caret fit; a text measures
/// as its advances' sum less one spacing.
pub fn tail_fit(s: &str, width: i32, caret: bool) -> String {
    let caret = if caret { "_" } else { "" };
    let mut w: i32 = s.chars().chain(caret.chars()).map(font::advance).sum();
    let measured = |w: i32| if w > 0 { w - font::SPACING } else { 0 };
    for (start, c) in s.char_indices() {
        if measured(w) <= width {
            return s[start..].to_owned() + caret;
        }
        w -= font::advance(c);
    }
    caret.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topmost_target_wins() {
        let mut t = Targets::new();
        t.push(Rect::new(0, 0, 100, 100), 1);
        t.push(Rect::new(10, 10, 10, 10), 2);
        assert_eq!(t.hit(Point::new(15, 15)), Some(2));
        assert_eq!(t.hit(Point::new(50, 50)), Some(1));
        assert_eq!(t.hit(Point::new(150, 50)), None);
        assert_eq!(t.rect_of(&2), Some(Rect::new(10, 10, 10, 10)));
    }

    #[test]
    fn the_focus_moves_through_the_stops_and_activates_them() {
        let mut t = Targets::new();
        t.push_hit(Rect::new(0, 0, 500, 500), 0);
        t.push(Rect::new(10, 10, 10, 10), 1);
        t.push_choice(Rect::new(10, 30, 5, 10), 2, Rect::new(15, 30, 5, 10), 3);
        t.push(Rect::new(10, 50, 10, 10), 4);
        // The pointer-only target is no stop; the choice is one stop.
        assert_eq!(t.stops.len(), 3);
        assert_eq!(t.stops[1].rect, Rect::new(10, 30, 10, 10));
        let mut f = Focus::new();
        assert_eq!(f.rect(&t), None);
        // The first activation only focuses.
        assert_eq!(f.nav(&t, Nav::Activate), None);
        assert_eq!(f.at, Some(1));
        assert_eq!(f.nav(&t, Nav::Activate), Some(1));
        assert_eq!(f.nav(&t, Nav::Next), None);
        assert_eq!(f.rect(&t), Some(Rect::new(10, 30, 10, 10)));
        assert_eq!(f.nav(&t, Nav::Left), Some(2));
        assert_eq!(f.nav(&t, Nav::Right), Some(3));
        assert_eq!(f.nav(&t, Nav::Activate), Some(3));
        // Left and Right elsewhere move, and the order wraps.
        f.nav(&t, Nav::Next);
        assert_eq!(f.at, Some(4));
        f.nav(&t, Nav::Right);
        assert_eq!(f.at, Some(1));
        f.nav(&t, Nav::Prev);
        assert_eq!(f.at, Some(4));
        // A focused target that left the screen starts the order again.
        let mut fewer = Targets::new();
        fewer.push(Rect::new(0, 0, 4, 4), 7);
        assert_eq!(f.target(&fewer), None);
        f.nav(&fewer, Nav::Next);
        assert_eq!(f.target(&fewer), Some(7));
        let mut d = DrawList::new();
        f.mark(&mut d, &fewer);
        assert_eq!(d.prims.len(), 2);
    }

    #[test]
    fn choice_halves_cover_the_value_box() {
        let mut d = DrawList::new();
        let (a, b) = choice(&mut d, Rect::new(0, 0, 200, 20), "Credits", "10000", true);
        assert_eq!(a.right(), b.x);
        assert_eq!(b.right(), 200);
        assert_eq!(a.x, 80);
        assert!(d.texts().contains(&"10000"));
    }

    /// A table cell's choice box has no label and uses its whole width, so
    /// a short column shows its value whole (design: readable text and
    /// display scale, lead's request 2026-11-10).
    #[test]
    fn a_choice_without_a_label_uses_its_whole_width() {
        let mut d = DrawList::new();
        let (a, b) = choice(&mut d, Rect::new(10, 0, 70, 16), "", "Closed", true);
        assert_eq!((a.x, b.right()), (10, 80));
        assert!(d.texts().contains(&"Closed"), "{:?}", d.texts());
        for value in ["Random", "Team 4", "Start 8", "Slot 8"] {
            let mut d = DrawList::new();
            choice(&mut d, Rect::new(0, 0, 70, 16), "", value, true);
            assert!(d.texts().contains(&value), "{value}: {:?}", d.texts());
        }
    }

    #[test]
    fn a_text_field_shows_the_end_of_long_text_and_a_caret() {
        let mut d = DrawList::new();
        let b = text_field(&mut d, Rect::new(0, 0, 200, 16), "Name", "abc", true, false);
        assert_eq!(b, Rect::new(80, 0, 120, 16));
        assert!(d.texts().contains(&"abc_"));
        let long = "x".repeat(200);
        let t = tail_fit(&long, 50, false);
        assert!(font::text_width(&t) <= 50 && t.len() > 3);
        assert!(long.ends_with(&t));
    }

    /// The text field's cut as it was before render perf RP3 (#126): the
    /// whole tail built and measured again for every character dropped.
    fn old_tail_fit(s: &str, width: i32, caret: bool) -> String {
        let caret = if caret { "_" } else { "" };
        let chars: Vec<char> = s.chars().collect();
        for start in 0..=chars.len() {
            let t: String = chars[start..].iter().collect::<String>() + caret;
            if font::text_width(&t) <= width {
                return t;
            }
        }
        caret.to_owned()
    }

    /// design: render (#126): the text field shows the same end of every
    /// text, with or without the caret, at every width.
    #[test]
    fn render_perf_126_tail_fit_matches_the_old_one() {
        let pool: Vec<char> = (' '..='~').chain(['é', '\u{1}', '.', ' ']).collect();
        let mut seed = 54_321_u32;
        let mut texts = vec![String::new(), " ".into(), "_".into(), "é".into()];
        for len in 1..40 {
            let s = (0..len)
                .map(|_| {
                    seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    pool[(seed >> 16) as usize % pool.len()]
                })
                .collect();
            texts.push(s);
        }
        for s in &texts {
            for caret in [false, true] {
                for width in -4..=font::text_width(s) + 8 {
                    assert_eq!(
                        tail_fit(s, width, caret),
                        old_tail_fit(s, width, caret),
                        "{s:?} in {width}, caret {caret}"
                    );
                }
            }
        }
    }
}
