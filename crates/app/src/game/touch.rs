//! Touch and touchpad scrolling: our own input additions, not behaviour of
//! the original (design: touch and touchpad scrolling (lead's request
//! 2026-11-10)).
//!
//! - [`Touches`] turns a touch screen's contacts (an iPad, a touch laptop)
//!   into gestures: one finger dragged past [`SLOP`] pans the view with the
//!   finger, or on the sidebar scrolls the icon strip by rows; a touch that
//!   ends within the slop is a left click; two fingers tapped together are
//!   a right click at their midpoint.
//! - [`Strip`] turns pixels into icon-strip rows, so a swipe steps one row
//!   per row height rather than one row per event.
//! - [`Carry`] keeps the fraction of a touchpad's pixel deltas between
//!   events.
//! - [`WheelDelta::from_pixels`] tells a browser's wheel notch, which
//!   Chromium reports in pixels, from a touchpad swipe.
//!
//! The client ([`super::client::Client::touch`] and
//! [`super::client::Client::pixel_wheel`]) carries the gestures out: a pan
//! through `Session::pan` (S-0101 F5's limit, and no pan where edge
//! scrolling is suppressed, S-0201 claim 14), rows through S-0411 claim
//! 18's wheel step, clicks through the mouse's own path. Nothing here
//! reaches the simulation. Touches work whatever the setting; with
//! touchpad scrolling off a pixel delta is one wheel step, as before.

use glasnost_ui::geom::Point;

use super::play::Button;

/// How far, in view pixels, the distance between two fingers must change to
/// step a pinch-to-zoom gesture.
pub const PINCH_STEP_PX: i32 = 28;

/// How far, in view pixels, a finger may move from where it touched down
/// and still be a tap; past it, a drag.
// design: touch and touchpad scrolling (lead's request 2026-11-10): a slop of about 10 view pixels
pub const SLOP: i32 = 10;

/// The longest a two-finger tap may take, from the first finger down to
/// the last finger up, milliseconds.
// design: touch and touchpad scrolling (lead's request 2026-11-10): a two-finger tap within about 300 ms
pub const TWO_FINGER_TAP_MS: i64 = 300;

/// How long after the last touch event the window still drops mouse
/// events, milliseconds: a system that also sends mouse events made from
/// the touches (Windows does) must not click or move the pointer twice.
// design: touch and touchpad scrolling (lead's request 2026-11-10): emulated mouse events after a touch are dropped
pub const MOUSE_QUIET_MS: i64 = 500;

/// Where a gesture started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    /// The battlefield view of a running game: a drag pans the view.
    Map,
    /// The game's sidebar: a vertical drag scrolls the icon strip.
    Bar,
    /// A compact scrollable screen (setup, settings, multiplayer, end): a
    /// vertical drag scrolls the view pixel-by-pixel with the finger.
    Scroll,
    /// Anything else (the main menu, the options menu): a drag does nothing,
    /// taps click.
    Other,
}

/// A touch event's phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// A finger touched down.
    Start,
    /// A finger moved.
    Move,
    /// A finger lifted.
    End,
    /// The system took the touch away (no gesture follows).
    Cancel,
}

/// The pixel sizes, in CSS pixels, of one notch of a mouse wheel as
/// Chromium reports it in pixel mode (`deltaMode` 0).
// design: touch and touchpad scrolling (lead's request 2026-11-10): a browser's wheel notch is 100 or 120 CSS pixels
pub const WHEEL_NOTCHES: [f64; 2] = [100.0, 120.0];

/// A host wheel event's delta, positive for content moving right and down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WheelDelta {
    /// A vertical delta in lines (a notched wheel).
    Lines(f64),
    /// A delta in screen pixels (a touchpad, or a smooth wheel).
    Pixels(f64, f64),
}

impl WheelDelta {
    /// A host pixel delta `d` in physical pixels, at the window's `scale`
    /// (device pixels per CSS pixel). In a browser (`web`), a delta with no
    /// horizontal part whose vertical part is a whole, non-zero number of
    /// [`WHEEL_NOTCHES`] (in CSS pixels) is a mouse wheel's notch, so it is
    /// [`WheelDelta::Lines`]; anything else, and every native pixel delta
    /// (winit's touchpads on Wayland and macOS), is
    /// [`WheelDelta::Pixels`]. A touchpad swipe that happens to move
    /// exactly 100 or 120 CSS pixels straight up or down in one event is
    /// read as a notch: one strip row, or no pan.
    pub fn from_pixels(d: (f64, f64), scale: f64, web: bool) -> Self {
        // design: touch and touchpad scrolling (lead's request 2026-11-10): in a browser a vertical whole-notch pixel delta is a wheel notch, not a swipe
        let css = if scale > 0.0 {
            d.1.abs() / scale
        } else {
            d.1.abs()
        };
        let notch = WHEEL_NOTCHES.iter().any(|n| {
            let k = (css / n).round();
            // A hundredth of a pixel covers the scaling's rounding.
            k >= 1.0 && (css - k * n).abs() < 0.01
        });
        if web && d.0 == 0.0 && notch {
            WheelDelta::Lines(d.1)
        } else {
            WheelDelta::Pixels(d.0, d.1)
        }
    }
}

/// What a touch event asks of the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Move the view centre by this many screen pixels (the content moves
    /// the opposite way, with the finger).
    Pan((i32, i32)),
    /// Scroll the icon strip by this many rows, signed as S-0411 claim
    /// 18's wheel delta: positive moves the strip's content down (toward
    /// its first row).
    Rows(i32),
    /// Scroll a compact scrollable screen vertically by this many logical
    /// pixels (positive scrolls down, revealing content further below).
    Scroll(i32),
    /// A two-finger pinch gesture: step `+1` (zoom in) or `-1` (zoom out)
    /// anchored at the midpoint between the two contacts.
    Pinch(i32, Point),
    /// A press and release of a button at a screen pixel.
    Click(Button, Point),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Contact {
    id: u64,
    start: Point,
    at: Point,
    down: bool,
    down_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// No finger down.
    Idle,
    /// One finger: a tap until it passes the slop, then a drag.
    One { region: Region, dragging: bool },
    /// Two fingers: a tap if both lift soon within the slop, or a pinch if
    /// their distance changes by [`PINCH_STEP_PX`].
    Two {
        since: i64,
        spoilt: bool,
        last_dist: i32,
    },
    /// Nothing more comes of these fingers; wait until all are up.
    Spent,
}

/// The touch-gesture recogniser.
#[derive(Clone, Debug)]
pub struct Touches {
    contacts: Vec<Contact>,
    mode: Mode,
    strip: Strip,
    last_event: Option<i64>,
    last_click_ms: Option<i64>,
    scroll_vel: f32,
    scroll_sample: Option<(i32, i64)>,
    pending_fling: Option<f32>,
}

impl Default for Touches {
    fn default() -> Self {
        Self::new()
    }
}

fn contact_dist(a: Point, b: Point) -> i32 {
    let dx = i64::from(a.x) - i64::from(b.x);
    let dy = i64::from(a.y) - i64::from(b.y);
    ((dx * dx + dy * dy) as f64).sqrt().round() as i32
}

fn contact_midpoint(a: Point, b: Point) -> Point {
    let mid = |u: i32, v: i32| (i64::from(u) + i64::from(v)).div_euclid(2) as i32;
    Point::new(mid(a.x, b.x), mid(a.y, b.y))
}

fn past_slop(a: Point, b: Point) -> bool {
    // Exact for every pair of points (#153).
    let (dx, dy) = (
        i128::from(b.x) - i128::from(a.x),
        i128::from(b.y) - i128::from(a.y),
    );
    let slop = i128::from(SLOP);
    dx * dx + dy * dy > slop * slop
}

impl Touches {
    /// No finger down.
    pub fn new() -> Self {
        Self {
            contacts: Vec::new(),
            mode: Mode::Idle,
            strip: Strip::default(),
            last_event: None,
            last_click_ms: None,
            scroll_vel: 0.0,
            scroll_sample: None,
            pending_fling: None,
        }
    }

    /// Takes any fling scroll velocity (view pixels/second, positive = scroll
    /// down) emitted when a [`Region::Scroll`] drag ended.
    pub fn take_fling_velocity(&mut self) -> Option<f32> {
        self.pending_fling.take()
    }

    /// How long the last one-finger tap was held, in milliseconds.
    pub fn last_click_duration_ms(&self) -> Option<i64> {
        self.last_click_ms
    }

    /// Whether a finger is down.
    pub fn active(&self) -> bool {
        self.contacts.iter().any(|c| c.down)
    }

    /// A new contact owns the gesture only if no other finger is down.
    /// A repeated ID starts over after a lost end event.
    pub(super) fn starts_gesture(&self, id: u64) -> bool {
        !self.contacts.iter().any(|c| c.down && c.id != id)
    }

    /// Ignore the rest of a gesture while keeping emulated mouse events
    /// quiet until the fingers have actually lifted.
    pub(super) fn discard_gesture(&mut self) {
        if self.active() {
            self.mode = Mode::Spent;
        }
    }

    /// Keeps emulated mouse events quiet during direct touch gestures
    /// handled outside [`Touches::event`] (such as radar drag or touch
    /// box-select).
    pub(super) fn keep_mouse_quiet(&mut self, now_ms: i64) {
        self.last_event = Some(now_ms);
    }

    /// Whether mouse events at host time `now_ms` are dropped: a finger is
    /// down, or the last touch event was less than [`MOUSE_QUIET_MS`] ago.
    pub fn mouse_quiet(&self, now_ms: i64) -> bool {
        self.active() || self.last_event.is_some_and(|t| now_ms - t < MOUSE_QUIET_MS)
    }

    /// One touch event: contact `id` at screen pixel `p` at host time
    /// `now_ms`. `region` is where `p` lies; only a first finger's start
    /// reads it. `pitch` is the icon strip's row height in screen pixels.
    pub fn event(
        &mut self,
        phase: Phase,
        id: u64,
        p: Point,
        now_ms: i64,
        region: Region,
        pitch: i32,
    ) -> Option<Gesture> {
        self.last_event = Some(now_ms);
        match phase {
            Phase::Start => {
                self.start(id, p, now_ms, region);
                None
            }
            Phase::Move => self.moved(id, p, now_ms, pitch),
            Phase::End => self.end(id, p, now_ms),
            Phase::Cancel => {
                self.contacts.clear();
                self.mode = Mode::Idle;
                self.scroll_vel = 0.0;
                self.scroll_sample = None;
                self.pending_fling = None;
                None
            }
        }
    }

    fn start(&mut self, id: u64, p: Point, now_ms: i64, region: Region) {
        self.scroll_vel = 0.0;
        self.pending_fling = None;
        if self.starts_gesture(id) {
            self.contacts.clear();
        } else {
            // Spent gestures only need live IDs. A two-finger tap still
            // needs both start positions after the first finger lifts.
            self.contacts
                .retain(|c| c.id != id && (self.mode != Mode::Spent || c.down));
        }
        self.contacts.push(Contact {
            id,
            start: p,
            at: p,
            down: true,
            down_ms: now_ms,
        });
        let first_ms = self.contacts.first().map_or(now_ms, |c| c.down_ms);
        self.mode = match (self.mode, self.contacts.len()) {
            (_, 1) => {
                self.strip = Strip::default();
                self.scroll_sample = Some((p.y, now_ms));
                Mode::One {
                    region,
                    dragging: false,
                }
            }
            // A second finger on a first one that is still a tap: a
            // two-finger tap (or a pinch if they spread/squeeze).
            (
                Mode::One {
                    dragging: false, ..
                },
                2,
            ) => Mode::Two {
                since: first_ms,
                spoilt: false,
                last_dist: contact_dist(self.contacts[0].at, self.contacts[1].at),
            },
            // A finger added to a drag is ignored; the drag goes on.
            (m @ Mode::One { dragging: true, .. }, _) => m,
            // A third finger, or one added to spent fingers: nothing.
            _ => Mode::Spent,
        };
    }

    fn moved(&mut self, id: u64, p: Point, now_ms: i64, pitch: i32) -> Option<Gesture> {
        let first = self.contacts.first().map(|c| c.id);
        let c = self.contacts.iter_mut().find(|c| c.id == id && c.down)?;
        let last = c.at;
        c.at = p;
        let start = c.start;
        match &mut self.mode {
            Mode::One { region, dragging } if first == Some(id) => {
                // Held to the 32-bit range (#153).
                let d = if *dragging {
                    (p.x.saturating_sub(last.x), p.y.saturating_sub(last.y))
                } else if past_slop(start, p) {
                    // The whole way from the touch point, so that what was
                    // under the finger stays under it.
                    *dragging = true;
                    (p.x.saturating_sub(start.x), p.y.saturating_sub(start.y))
                } else {
                    return None;
                };
                match region {
                    // The content follows the finger: the view centre
                    // moves the other way.
                    Region::Map if d != (0, 0) => {
                        Some(Gesture::Pan((d.0.saturating_neg(), d.1.saturating_neg())))
                    }
                    Region::Bar => match self.strip.add(d.1, pitch) {
                        0 => None,
                        n => Some(Gesture::Rows(n)),
                    },
                    Region::Scroll if d.1 != 0 => {
                        if let Some((prev_y, prev_ms)) = self.scroll_sample {
                            let dt = now_ms.saturating_sub(prev_ms);
                            if (1..=120).contains(&dt) {
                                let inst = -(p.y - prev_y) as f32 * 1000.0 / dt as f32;
                                self.scroll_vel = if self.scroll_vel == 0.0 {
                                    inst
                                } else {
                                    self.scroll_vel * 0.4 + inst * 0.6
                                };
                            }
                        }
                        self.scroll_sample = Some((p.y, now_ms));
                        Some(Gesture::Scroll(d.1.saturating_neg()))
                    }
                    _ => None,
                }
            }
            Mode::Two {
                spoilt, last_dist, ..
            } => {
                if past_slop(start, p) {
                    *spoilt = true;
                }
                if self.contacts.len() == 2 && self.contacts[0].down && self.contacts[1].down {
                    let cur = contact_dist(self.contacts[0].at, self.contacts[1].at);
                    let delta = cur - *last_dist;
                    if delta.abs() >= PINCH_STEP_PX {
                        *spoilt = true;
                        *last_dist = cur;
                        return Some(Gesture::Pinch(
                            delta.signum(),
                            contact_midpoint(self.contacts[0].at, self.contacts[1].at),
                        ));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn end(&mut self, id: u64, p: Point, now_ms: i64) -> Option<Gesture> {
        let c = self.contacts.iter_mut().find(|c| c.id == id && c.down)?;
        c.at = p;
        c.down = false;
        let moved = past_slop(c.start, p);
        let start = c.start;
        let held_ms = now_ms.saturating_sub(c.down_ms);
        let all_up = !self.active();
        let out = match self.mode {
            Mode::One {
                dragging: false, ..
            } if all_up && !moved => {
                self.last_click_ms = Some(held_ms);
                Some(Gesture::Click(Button::Left, start))
            }
            Mode::One {
                region: Region::Scroll,
                dragging: true,
            } if all_up => {
                if self
                    .scroll_sample
                    .is_some_and(|(_, t)| now_ms.saturating_sub(t) <= 100)
                    && self.scroll_vel.abs() >= 120.0
                {
                    self.pending_fling = Some(self.scroll_vel.clamp(-2400.0, 2400.0));
                }
                None
            }
            Mode::Two {
                since,
                spoilt,
                last_dist,
            } => {
                let spoilt = spoilt || moved || now_ms - since > TWO_FINGER_TAP_MS;
                self.mode = Mode::Two {
                    since,
                    spoilt,
                    last_dist,
                };
                match (all_up, spoilt, self.contacts.as_slice()) {
                    (true, false, [a, b]) => Some(Gesture::Click(
                        Button::Right,
                        contact_midpoint(a.start, b.start),
                    )),
                    _ => None,
                }
            }
            _ => None,
        };
        if all_up {
            self.contacts.clear();
            self.mode = Mode::Idle;
            self.scroll_vel = 0.0;
            self.scroll_sample = None;
        }
        out
    }
}

/// Pixels to icon-strip rows: one row per `pitch` pixels gathered in one
/// direction; turning back starts the count again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Strip {
    rest: i32,
}

impl Strip {
    /// Adds `dy` pixels (positive: the content moves down) and returns the
    /// whole rows they complete, signed as `dy`. `pitch` is the row height
    /// in screen pixels.
    pub fn add(&mut self, dy: i32, pitch: i32) -> i32 {
        let pitch = pitch.max(1);
        if dy.signum() == -self.rest.signum() {
            self.rest = 0;
        }
        self.rest = self.rest.saturating_add(dy);
        let n = self.rest / pitch;
        self.rest -= n * pitch;
        n
    }
}

/// The fraction of pixel deltas carried between events, so a slow swipe of
/// less than a pixel per event still moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Carry {
    rest: (f64, f64),
}

impl Carry {
    /// Adds a delta and returns its whole pixels (toward zero), keeping the
    /// rest for the next event.
    pub fn take(&mut self, d: (f64, f64)) -> (i32, i32) {
        // Held to ±(2³¹ − 1), so the count's negative is a count too (#153).
        let whole = |v: f64| {
            if v.is_finite() {
                v.trunc().clamp(-f64::from(i32::MAX), f64::from(i32::MAX))
            } else {
                0.0
            }
        };
        // Only the fraction carries, not the pixels a held delta drops.
        let rest = |v: f64| if v.is_finite() { v.fract() } else { 0.0 };
        let x = self.rest.0 + d.0;
        let y = self.rest.1 + d.1;
        self.rest = (rest(x), rest(y));
        (whole(x) as i32, whole(y) as i32)
    }
}

#[test]
fn spent_gesture_bounds_contact_history_until_the_last_release() {
    let p = Point::new(10, 20);
    let mut now = 0;
    let mut event = |t: &mut Touches, phase, id| {
        now += 1;
        t.event(phase, id, p, now, Region::Other, 1)
    };
    for (first, last) in [(1, 2), (2, 1)] {
        let mut t = Touches::new();
        event(&mut t, Phase::Start, 1);
        t.discard_gesture();
        let mut peak = 0;
        for id in 2..=4097 {
            event(&mut t, Phase::Start, id);
            peak = peak.max(t.contacts.len());
            assert_eq!(event(&mut t, Phase::End, id), None);
        }
        assert_eq!(peak, 2);

        // Reuse a released ID, then repeat its Start without an intervening End.
        event(&mut t, Phase::Start, 2);
        event(&mut t, Phase::Start, 2);
        assert_eq!(t.contacts.len(), 2);
        assert_eq!(event(&mut t, Phase::End, first), None);
        assert!(!t.starts_gesture(first));
        assert!(t.starts_gesture(last));
        assert!(t.mouse_quiet(i64::MAX));
        assert_eq!(event(&mut t, Phase::End, last), None);
        assert!(!t.active());
        event(&mut t, Phase::Start, last);
        assert_eq!(
            event(&mut t, Phase::End, last),
            Some(Gesture::Click(Button::Left, p))
        );
    }

    let mut t = Touches::new();
    event(&mut t, Phase::Start, 1);
    t.discard_gesture();
    event(&mut t, Phase::Start, 2);
    assert_eq!(event(&mut t, Phase::Cancel, 2), None);
    assert!(!t.active());
    assert_eq!(event(&mut t, Phase::End, 1), None);
}

#[cfg(test)]
#[path = "touch_tests.rs"]
mod tests;
