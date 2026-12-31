//! design: watch mode. Only the battlefield image changes resolution. All
//! inputs and overlays cross the same boundary between the two pixel grids.

use super::{Point, Rect, Session, local_area_rect, watch};

const LEVELS: [i32; 7] = [100, 80, 67, 50, 40, 33, 25];
const MAX_PIXELS: i64 = 12_000_000;

#[derive(Clone, Copy)]
pub(super) struct Zoom {
    percent: i32,
    side: i32,
    last_map: Option<Rect>,
    /// Fractions of world pixels left after a scroll, in display-width
    /// and display-height units respectively.
    pub carry: (i32, i32),
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            percent: 100,
            side: 8192,
            last_map: None,
            carry: (0, 0),
        }
    }
}

fn extent(n: i32, percent: i32) -> i32 {
    ((i64::from(n.max(1)) * 100 + i64::from(percent / 2)) / i64::from(percent))
        .min(i64::from(i32::MAX)) as i32
}

impl Zoom {
    pub(super) fn side(self) -> i32 {
        self.side
    }

    pub(super) fn size(self, r: Rect) -> (i32, i32) {
        (extent(r.w, self.percent), extent(r.h, self.percent))
    }

    /// Keep a useful last step on large screens even when the next preset
    /// would be too large. The ordinary 1:1 view is always available.
    fn limit(self, r: Rect, map: (i32, i32)) -> (i32, &'static str) {
        let fits = |p| {
            let (w, h) = (extent(r.w, p), extent(r.h, p));
            w.max(h) <= self.side && i64::from(w) * i64::from(h) <= MAX_PIXELS
        };
        let mut last = 100;
        for p in LEVELS.into_iter().skip(1) {
            if !fits(p) {
                return (((p + 1)..last).find(|&q| fits(q)).unwrap_or(last), "Limit");
            }
            if extent(r.w, p) >= map.0 && extent(r.h, p) >= map.1 {
                return (p, "Map fits");
            }
            last = p;
        }
        (last, "Min")
    }

    fn next(self, step: watch::Action, min: i32) -> i32 {
        match step {
            watch::Action::ZoomOut => LEVELS
                .into_iter()
                .find(|&p| p < self.percent)
                .unwrap_or(min)
                .max(min),
            watch::Action::ZoomIn => LEVELS
                .into_iter()
                .rev()
                .find(|&p| p > self.percent)
                .unwrap_or(100),
            watch::Action::ResetZoom => 100,
            _ => self.percent,
        }
    }
}

/// Pixel centres, as in the compositor's nearest-neighbour image sampling.
/// The inverse gives the screen pixel containing a projected world point.
fn sample(x: i32, from: i32, to: i32) -> i32 {
    ((2 * i64::from(x) + 1) * i64::from(to)).div_euclid(2 * i64::from(from.max(1))) as i32
}

#[derive(Clone, Copy)]
pub(super) struct Grid {
    display: Rect,
    pub(super) raster: Rect,
}

impl Grid {
    pub(super) fn at(self, p: Point) -> Point {
        let (d, r) = (self.display, self.raster);
        Point::new(sample(p.x - d.x, d.w, r.w), sample(p.y - d.y, d.h, r.h))
    }

    pub(super) fn screen(self, x: i32, y: i32) -> (i32, i32) {
        let (d, r) = (self.display, self.raster);
        (d.x + sample(x, r.w, d.w), d.y + sample(y, r.h, d.h))
    }

    /// A hundred one-pixel events move as far as one hundred-pixel
    /// event. Keep the rounding error until the camera is repositioned.
    pub(super) fn pan(self, delta: (i32, i32), carry: &mut (i32, i32)) -> (i32, i32) {
        let (d, r) = (self.display, self.raster);
        let axis = |px: i32, from: i32, to: i32, rest: &mut i32| {
            let width = i64::from(from.max(1));
            let n = i64::from(px) * i64::from(to) + i64::from(*rest);
            let step = (n + width / 2).div_euclid(width);
            *rest = (n - step * width) as i32;
            step.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
        };
        (
            axis(delta.0, d.w, r.w, &mut carry.0),
            axis(delta.1, d.h, r.h, &mut carry.1),
        )
    }

    /// First display pixel whose centre samples at or after each edge.
    pub(super) fn crop(self, region: Rect) -> Rect {
        let edge = |x: i32, from: i32, to: i32| {
            ((2 * i64::from(x) * i64::from(to) + i64::from(from) - 1) / (2 * i64::from(from)))
                as i32
        };
        let (d, r) = (self.display, self.raster);
        let x = |v| edge(v, r.w, d.w) + d.x;
        let y = |v| edge(v, r.h, d.h) + d.y;
        let (l, t) = (x(region.x), y(region.y));
        Rect::new(l, t, x(region.right()) - l, y(region.bottom()) - t)
    }
}

impl Session {
    pub(super) fn map_grid(&self) -> Grid {
        let display = self.map_rect();
        let (w, h) = self.zoom.size(display);
        Grid {
            display,
            raster: Rect::new(0, 0, w, h),
        }
    }

    fn zoom_limit(&self) -> (i32, &'static str) {
        let f = self.loaded.map.footprint;
        let (_, _, w, h) = local_area_rect(f.width, f.local);
        self.zoom.limit(self.map_rect(), (w, h))
    }

    pub(super) fn zoom_panel(&self) -> watch::Zoom {
        let (min, reason) = self.zoom_limit();
        watch::Zoom {
            percent: self.zoom.percent,
            stop: (self.zoom.percent == min).then_some(reason),
        }
    }

    /// A new device can have a smaller limit than the last one, or a layout
    /// switch (desktop <-> compact) can widen the effective map rectangle.
    #[cfg(test)]
    pub(crate) fn watch_texture_limit(&mut self, side: u32) {
        self.sync_watch_texture_limit(Some(side));
    }

    /// Updates watch zoom against `side` when a GPU device limit is known, or
    /// preserves the retained `self.zoom.side` when `side` is `None` while
    /// still refitting watch zoom if the map rectangle changed.
    pub(crate) fn sync_watch_texture_limit(&mut self, side: Option<u32>) {
        let next_side = side.map_or(self.zoom.side, |s| i32::try_from(s).unwrap_or(i32::MAX));
        let rect = self.map_rect();
        if self.play.watching() && (self.zoom.side != next_side || self.zoom.last_map != Some(rect))
        {
            self.zoom.side = next_side;
            self.zoom.last_map = Some(rect);
            self.fit_watch_zoom();
            self.set_centre(self.centre);
        }
    }

    #[cfg(test)]
    pub(crate) fn watch_zoom_side(&self) -> i32 {
        self.zoom.side
    }

    pub(super) fn fit_watch_zoom(&mut self) {
        if self.zoom.percent != 100 {
            self.zoom.percent = self.zoom.percent.max(self.zoom_limit().0);
            self.forget_picks();
        }
    }

    pub(super) fn change_zoom(&mut self, action: watch::Action, anchor: Option<Point>) {
        let next = self.zoom.next(action, self.zoom_limit().0);
        if self.zoom.percent == next {
            return;
        }
        let before = anchor.map(|p| self.world_point(p));
        self.zoom.percent = next;
        let mut c = self.centre;
        if let Some((p, a)) = anchor.zip(before) {
            let b = self.world_point(p);
            c = (c.0 + a.0 - b.0, c.1 + a.1 - b.1);
        }
        // spec: S-0101 F5 (zoom requests are limited like every other move)
        self.set_centre(c);
        self.forget_picks();
        self.name_tip.off();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_fits_a_last_step_on_large_and_limited_devices() {
        let r = Rect::new(0, 0, 3672, 2160);
        let large = (9000, 9000);
        for (side, expected) in [(8192, 82), (4096, 90), (3672, 100), (2048, 100)] {
            let zoom = Zoom {
                side,
                ..Zoom::default()
            };
            let (min, why) = zoom.limit(r, large);
            assert_eq!((min, why), (expected, "Limit"));
            assert_eq!(zoom.next(watch::Action::ZoomOut, min), min);
            let zoom = Zoom {
                percent: min,
                ..zoom
            };
            assert_eq!(zoom.next(watch::Action::ZoomOut, min), min);
            assert_eq!(zoom.next(watch::Action::ZoomIn, min), 100);
        }
        assert_eq!(Zoom::default().limit(r, (1500, 800)), (82, "Limit"));
        assert_eq!(
            Zoom::default().limit(Rect::new(0, 0, 800, 600), (600, 400)),
            (80, "Map fits")
        );
    }

    #[test]
    fn projection_picking_and_black_bands_agree_to_the_pixel() {
        let display = Rect::new(0, 0, 817, 631);
        for percent in LEVELS.into_iter().chain([82, 91]) {
            let (w, h) = Zoom {
                percent,
                ..Zoom::default()
            }
            .size(display);
            let grid = Grid {
                display,
                raster: Rect::new(0, 0, w, h),
            };
            for i in 0..display.w {
                let p = Point::new(i, i % display.h);
                let a = grid.at(p);
                assert_eq!(grid.screen(a.x, a.y), (p.x, p.y));
                assert_eq!(a.x, (2 * i + 1) * w / (2 * display.w));
            }
            for i in 0..=w {
                let x = grid.crop(Rect::new(0, 0, i, h)).right();
                assert!(x == display.w || grid.at(Point::new(x, 0)).x >= i);
                assert!(x == 0 || grid.at(Point::new(x - 1, 0)).x < i);
            }
            assert_eq!(
                grid.pan((i32::MIN, i32::MAX), &mut (0, 0)),
                (i32::MIN, i32::MAX)
            );
            let mut carry = (0, 0);
            let mut total = (0, 0);
            for _ in 0..103 {
                let d = grid.pan((-1, 1), &mut carry);
                total.0 += d.0;
                total.1 += d.1;
            }
            assert_eq!(total, grid.pan((-103, 103), &mut (0, 0)));
            assert_eq!(grid.pan((103, -103), &mut carry), (-total.0, -total.1));
            assert_eq!(carry, (0, 0));
        }
    }
}
