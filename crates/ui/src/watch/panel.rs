//! design: watch mode. The same strip works from 640 × 480 up. Give the
//! space below the radar to either the comparison or a single profile.

use super::{Action, HouseRow, Profile, Vision, WatchModel, Zoom};
use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{Point, Rect};
use crate::hud::{HudHit, Layout, VIEW_BOX_INK, view_box_lines};
use crate::widget::{self, Targets};

/// Draw the watch sidebar and its keyboard and pointer targets.
pub fn view(
    m: &WatchModel,
    size: (i32, i32),
    radar_image: Option<u32>,
    hover: Option<Point>,
) -> (DrawList, Targets<HudHit>) {
    let l = Layout::new(size);
    let mut panel = Panel {
        d: DrawList::new(),
        t: Targets::new(),
        hover,
        area: Rect::new(
            l.bar.x + 7,
            l.radar.bottom() + 6,
            l.bar.w - 14,
            l.bar.h - l.radar.bottom() - 10,
        ),
    };
    let p = &mut panel;
    p.t.push_hit(l.map, HudHit::Map);
    p.d.fill(l.bar, colour::PANEL);
    p.d.fill(Rect::new(l.bar.x, 0, 1, l.bar.h), colour::ACCENT);
    widget::button(
        &mut p.d,
        l.options,
        "Options",
        hover.is_some_and(|q| l.options.contains(q)),
        true,
    );
    p.t.push(l.options, HudHit::Options);

    let selected = m.profile.as_ref().and_then(|pr| {
        let i = m
            .houses
            .iter()
            .position(|r| r.house == pr.house && !r.defeated)?;
        Some((pr, i, &m.houses[i]))
    });
    let radar = l.radar;
    p.d.fill(radar, colour::BACKDROP);
    p.d.frame(
        Rect::new(radar.x - 1, radar.y - 1, radar.w + 2, radar.h + 2),
        colour::EDGE,
    );
    if let Some(id) = radar_image {
        p.d.image(id, radar);
        // spec: S-0410 claim 11 (the battlefield outline over the radar map)
        if let Some(b) = m.view_box {
            for (a, c) in view_box_lines(b, Point::new(radar.x, radar.y)) {
                p.d.line(a, c, VIEW_BOX_INK);
            }
        }
        if let Some((pr, _, row)) = selected
            && let Some(q) = pr.marker
        {
            let at = Rect::new(radar.x + q.x - 3, radar.y + q.y - 3, 7, 7);
            p.d.frame(at.intersect(&radar), colour::OUTLINE);
            p.d.frame(at.inset(1).intersect(&radar), colour::TEXT);
            p.d.fill(at.inset(2).intersect(&radar), ink(row));
        }
        p.t.push_hit(radar, HudHit::Radar);
    } else {
        p.d.text_centred(radar, "No radar", colour::DIM);
    }

    p.zoom(m.zoom);
    let title = p.row(23, 18);
    p.d.text_left(title, "OBSERVER", colour::ACCENT);
    if selected.is_some_and(|(pr, _, _)| !pr.following) {
        p.d.text_centred(
            Rect::new(title.x + 56, title.y, 42, title.h),
            "Free",
            colour::TEXT,
        );
    }
    let clock = format!("{:02}:{:02}", m.seconds / 60, m.seconds % 60);
    right(&mut p.d, title, &clock, colour::TEXT);
    // Below the normal 480-pixel minimum, reserve the camera and vision
    // controls first. Do not draw the inspector over a control.
    if !m.selected.is_empty() && p.area.h >= 172 + 48 {
        p.area.h = (p.area.h - 48).max(0);
        let y = p.area.bottom() + 3;
        let r = Rect::new(p.area.x, y, p.area.w, 45);
        p.d.fill(r, colour::BACKDROP);
        p.d.fill(Rect::new(r.x, r.y, 2, r.h), colour::ACCENT);
        for (i, s) in m.selected.iter().take(3).enumerate() {
            let line = Rect::new(r.x + 3, y + 1 + i as i32 * 14, r.w - 6, 14);
            p.d.text_left(line, s, if i == 0 { colour::ACCENT } else { colour::TEXT });
        }
    }
    if let Some((pr, i, row)) = selected {
        p.profile(
            pr,
            i,
            row,
            m.houses.iter().filter(|h| !h.defeated).count() > 1,
        );
    } else {
        p.roster(&m.houses);
    }
    (panel.d, panel.t)
}

struct Panel {
    d: DrawList,
    t: Targets<HudHit>,
    hover: Option<Point>,
    area: Rect,
}

fn ink(row: &HouseRow) -> Rgba {
    let [r, g, b] = row.colour;
    [r, g, b, 255]
}

fn right(d: &mut DrawList, r: Rect, s: &str, colour: Rgba) {
    d.text(
        r.right() - font::text_width(s) - 3,
        r.y + (r.h - 7) / 2,
        s,
        colour,
        r,
    );
}

/// Keep signs and the most significant digits when a full number won't fit.
fn number(n: i32, width: i32) -> String {
    let full = n.to_string();
    if font::text_width(&full) <= width {
        return full;
    }
    for (unit, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "k")] {
        if n.unsigned_abs() >= unit as u32 {
            let digit = (n % unit).abs() / (unit / 10);
            let short = format!("{}.{digit}{suffix}", n / unit);
            return if digit != 0 && font::text_width(&short) <= width {
                short
            } else {
                format!("{}{suffix}", n / unit)
            };
        }
    }
    full
}

fn segment(r: Rect, index: i32, count: i32) -> Rect {
    let left = index * r.w / count;
    Rect::new(r.x + left, r.y, (index + 1) * r.w / count - left - 2, r.h)
}

impl Panel {
    fn row(&self, dy: i32, height: i32) -> Rect {
        Rect::new(self.area.x, self.area.y + dy, self.area.w, height)
    }

    fn hot(&self, r: Rect) -> bool {
        self.hover.is_some_and(|p| r.contains(p))
    }

    fn button(&mut self, r: Rect, label: &str, action: Action, on: bool, enabled: bool) {
        let hot = self.hot(r);
        widget::button(&mut self.d, r, label, hot, enabled);
        if on {
            self.d.fill(r.inset(1), colour::ACCENT);
            self.d.text_centred(r, label, colour::BACKDROP);
        }
        if enabled {
            self.t.push(r, HudHit::Watch(action));
        }
    }

    fn zoom(&mut self, zoom: Zoom) {
        let r = self.row(0, 20);
        self.d.text_left(
            Rect::new(r.x, r.y, 50, r.h),
            zoom.stop.unwrap_or("Zoom"),
            colour::DIM,
        );
        let button = |dx, w| Rect::new(r.x + dx, r.y, w, r.h);
        self.button(
            button(50, 27),
            "-",
            Action::ZoomOut,
            false,
            zoom.stop.is_none(),
        );
        self.button(
            button(79, 45),
            &format!("{}%", zoom.percent),
            Action::ResetZoom,
            false,
            zoom.percent < 100,
        );
        self.button(
            button(126, 28),
            "+",
            Action::ZoomIn,
            false,
            zoom.percent < 100,
        );
    }

    fn name(&mut self, r: Rect, i: usize, h: &HouseRow) {
        let text = if h.defeated {
            colour::DIM
        } else {
            colour::TEXT
        };
        self.d.fill(Rect::new(r.x, r.y, 3, r.h), ink(h));
        self.d.text_centred(
            Rect::new(r.x + 4, r.y, 14, r.h),
            &(i + 1).to_string(),
            colour::ACCENT,
        );
        let details = if h.defeated {
            "defeated".into()
        } else {
            format!("$ {}", number(h.credits, 49))
        };
        let width = font::text_width(&details) + 6;
        let label = Rect::new(r.x + 17, r.y, r.w - width - 17, r.h);
        self.d.text_left(label, &h.name, text);
        right(&mut self.d, r, &details, text);
    }

    fn roster(&mut self, rows: &[HouseRow]) {
        let title = self.row(41, 15);
        self.d.text_left(title, "Player profiles", colour::TEXT);
        right(
            &mut self.d,
            title,
            &format!("1-{}", rows.len()),
            colour::DIM,
        );
        let top = title.bottom() + 2;
        let slots = rows.len().max(1) as i32;
        let pitch = ((self.area.bottom() - top) / slots).clamp(14, 72);
        let large = pitch >= 48;
        let max = rows
            .iter()
            .filter(|h| !h.defeated)
            .map(|h| h.forces.units())
            .max()
            .unwrap_or(0);
        for (i, h) in rows.iter().enumerate() {
            let r = Rect::new(self.area.x, top + i as i32 * pitch, self.area.w, pitch - 2);
            if r.bottom() > self.area.bottom() {
                break;
            }
            let hot = !h.defeated && self.hot(r);
            self.d
                .fill(r, if hot { colour::HOT } else { colour::BACKDROP });
            self.name(Rect::new(r.x, r.y, r.w, if large { 19 } else { 12 }), i, h);
            if pitch >= 28 {
                self.comparison(r, h, pitch);
            }
            let bar = Rect::new(r.x, r.bottom() - 2, r.w, 2);
            self.d.fill(bar, colour::RAISED);
            if !h.defeated {
                if max > 0 {
                    let w = (i64::from(h.forces.units()) * i64::from(r.w) / i64::from(max)) as i32;
                    self.d.fill(Rect::new(bar.x, bar.y, w, bar.h), ink(h));
                }
                if hot {
                    self.d.frame(r, colour::ACCENT);
                }
                self.t.push(r, HudHit::Watch(Action::Profile(h.house)));
            }
        }
        for (i, tip) in [
            "Bars compare unit counts",
            "Pick a player to follow",
            "Click a unit to inspect",
        ]
        .into_iter()
        .enumerate()
        {
            let line = Rect::new(
                self.area.x,
                top + slots * pitch + 6 + i as i32 * 14,
                self.area.w,
                14,
            );
            if line.bottom() <= self.area.bottom() {
                self.d.text_left(line, tip, colour::DIM);
            }
        }
    }

    fn comparison(&mut self, r: Rect, h: &HouseRow, pitch: i32) {
        let fields = [
            ("Units", h.forces.units()),
            ("Kills", h.stats.kills),
            ("Lost", h.stats.losses),
        ];
        for (n, (label, value)) in fields.into_iter().enumerate() {
            let col = segment(r, n as i32, 3);
            let text = if h.defeated {
                colour::DIM
            } else {
                colour::TEXT
            };
            if pitch >= 48 {
                self.d
                    .text_centred(Rect::new(col.x, r.y + 19, col.w, 11), label, colour::DIM);
                self.d.text_centred(
                    Rect::new(col.x, r.y + 30, col.w, 12),
                    &number(value, col.w - 3),
                    text,
                );
            } else {
                let value = number(value, col.w - 5 - font::text_width(label));
                let mut line = format!("{label} {value}");
                if font::text_width(&line) > col.w - 2 {
                    line = format!("{} {value}", &label[..1]);
                }
                self.d
                    .text_centred(Rect::new(col.x, r.y + 12, col.w, 11), &line, colour::DIM);
            }
        }
        if pitch >= 62 {
            let info = Rect::new(r.x + 1, r.y + 43, r.w - 2, 12);
            self.d.text_left(
                info,
                &format!("Bldgs {}", number(h.forces.buildings, 29)),
                colour::DIM,
            );
            let power = if h.low_power {
                "Low power".into()
            } else {
                format!("Pwr {}/{}", number(h.power.0, 26), number(h.power.1, 26))
            };
            right(
                &mut self.d,
                info,
                &power,
                if h.low_power {
                    colour::BAD
                } else {
                    colour::DIM
                },
            );
        }
        if pitch >= 72 {
            let line = Rect::new(r.x + 1, r.y + 55, r.w - 2, 12);
            let order = h.activity.filter(|_| !h.defeated).unwrap_or_default();
            let name = Rect::new(line.x, line.y, line.w - font::text_width(order) - 6, line.h);
            self.d.text_left(name, &h.country, colour::DIM);
            right(&mut self.d, line, order, colour::ACCENT);
        }
    }

    fn profile(&mut self, p: &Profile, i: usize, h: &HouseRow, cycle: bool) {
        let nav = self.row(42, 19);
        self.button(
            Rect::new(nav.x, nav.y, 25, nav.h),
            "<",
            Action::Cycle(false),
            false,
            cycle,
        );
        self.button(
            Rect::new(nav.x + 27, nav.y, 100, nav.h),
            "0  All players",
            Action::Overview,
            false,
            true,
        );
        self.button(
            Rect::new(nav.right() - 25, nav.y, 25, nav.h),
            ">",
            Action::Cycle(true),
            false,
            cycle,
        );
        let name = self.row(65, 18);
        self.d.fill(name, colour::BACKDROP);
        self.name(name, i, h);
        let country = self.row(83, 14);
        let team = h
            .team
            .map_or_else(|| "Solo".into(), |n| format!("Team {n}"));
        self.d.text_left(
            Rect::new(country.x, country.y, country.w - 46, country.h),
            &h.country,
            colour::DIM,
        );
        right(&mut self.d, country, &team, colour::DIM);
        let r = self.row(100, 19);
        let follow = if p.following { "Following" } else { "Follow" };
        self.button(segment(r, 0, 2), follow, Action::Follow, p.following, true);
        self.button(segment(r, 1, 2), "Home", Action::Home, false, true);
        let order = self.row(120, 15);
        self.d.text_left(order, "AI orders", colour::DIM);
        right(
            &mut self.d,
            order,
            h.activity.unwrap_or("None recent"),
            colour::TEXT,
        );
        let r = self.row(137, 19);
        for (k, (mode, label)) in [
            (Vision::All, "All"),
            (Vision::Player, "Player"),
            (Vision::Fog, "Fog"),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                segment(r, k as i32, 3),
                label,
                Action::Vision(mode),
                mode == p.vision,
                true,
            );
        }
        let vision = match p.vision {
            Vision::All => "All terrain and forces",
            Vision::Player => "Player's explored map",
            Vision::Fog => "Live sight, dim beyond",
        };
        self.d.text_centred(self.row(157, 15), vision, colour::DIM);

        let ledger = self.row(175, 74);
        if ledger.bottom() > self.area.bottom() {
            return;
        }
        self.d.fill(ledger, colour::BACKDROP);
        let power = format!("{} / {}", number(h.power.0, 29), number(h.power.1, 29));
        let r = self.row(176, 14);
        self.d.text_left(
            r,
            if h.low_power {
                "Low power"
            } else {
                "Power / Use"
            },
            if h.low_power {
                colour::BAD
            } else {
                colour::DIM
            },
        );
        right(&mut self.d, r, &power, colour::TEXT);
        for (n, (label, a, b)) in [
            ("Inf / Vehicles", h.forces.infantry, h.forces.vehicles),
            ("Air / Bldgs", h.forces.aircraft, h.forces.buildings),
            ("Kills / Lost", h.stats.kills, h.stats.losses),
            ("Built / Live pts", h.built, h.stats.score),
        ]
        .into_iter()
        .enumerate()
        {
            let r = self.row(190 + n as i32 * 14, 14);
            self.d.text_left(r, label, colour::DIM);
            let width = (r.w - 10 - font::text_width(label) - font::text_width(" / ")) / 2;
            let line = format!("{} / {}", number(a, width), number(b, width));
            right(&mut self.d, r, &line, colour::TEXT);
        }
        self.production(p, ink(h));
    }

    fn production(&mut self, p: &Profile, tint: Rgba) {
        let heading = self.row(252, 17);
        if heading.bottom() + 19 > self.area.bottom() {
            return;
        }
        self.d.text_left(heading, "Production", colour::ACCENT);
        let y = heading.bottom() + 2;
        let per_page = ((self.area.bottom() - y) / 17).max(1) as usize;
        let pages = p.lines.len().div_ceil(per_page);
        let page = p.page.min(pages.saturating_sub(1));
        if pages > 1 {
            let r = Rect::new(heading.right() - 65, heading.y, 65, heading.h);
            let label = format!("{}/{}  >", page + 1, pages);
            self.button(r, &label, Action::NextPage(pages), false, true);
        } else if pages == 0 {
            right(&mut self.d, heading, "Idle", colour::DIM);
        }
        for (i, line) in p
            .lines
            .iter()
            .skip(page * per_page)
            .take(per_page)
            .enumerate()
        {
            let r = Rect::new(self.area.x, y + i as i32 * 17, self.area.w, 14);
            let state = line
                .status
                .map_or_else(|| format!("{}%", line.percent), str::to_owned);
            let status = if line.queued > 0 {
                format!("{state} +{}", line.queued)
            } else {
                state
            };
            let name = Rect::new(r.x, r.y, r.w - font::text_width(&status) - 5, r.h);
            self.d.text_left(name, &line.name, colour::TEXT);
            right(
                &mut self.d,
                r,
                &status,
                if line.status.is_some() {
                    colour::ACCENT
                } else {
                    colour::DIM
                },
            );
            let bar = Rect::new(r.x, r.bottom(), r.w, 2);
            self.d.fill(bar, colour::RAISED);
            self.d
                .fill(Rect::new(bar.x, bar.y, bar.w * line.percent / 100, 2), tint);
        }

        let y = y + p.lines.len().min(per_page) as i32 * 17 + 5;
        if p.units.is_empty() || y + 31 > self.area.bottom() {
            return;
        }
        let title = Rect::new(self.area.x, y, self.area.w, 17);
        self.d.text_left(title, "Top unit types", colour::ACCENT);
        for (i, (name, count)) in p.units.iter().enumerate() {
            let r = Rect::new(title.x, title.bottom() + i as i32 * 14, title.w, 14);
            if r.bottom() > self.area.bottom() {
                break;
            }
            let n = number(*count, 36);
            let left = Rect::new(r.x, r.y, r.w - font::text_width(&n) - 6, r.h);
            self.d.text_left(left, name, colour::TEXT);
            right(&mut self.d, r, &n, colour::TEXT);
        }
    }
}
