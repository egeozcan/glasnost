//! The shared desktop/web Deathmatch clock and last-call controls.

use glasnost_sim::deathmatch::{self as dm, Boost};
use glasnost_sim::econ::production::{self, STEPS};
use glasnost_sim::rules::{FactoryKind, Kind};
use glasnost_sim::world::{HouseId, HouseRole, World};

use crate::draw::{DrawList, colour};
use crate::geom::{Point, Rect};
use crate::hud::HudHit;
use crate::widget::{self, Targets};

fn clock(ticks: i32) -> String {
    let secs = (ticks + dm::SECOND - 1) / dm::SECOND;
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

// An optimistic estimate. Includes the release tick. A held or blocked
// line is a warning instead of a promise that the unit will get out.
fn forecast(w: &World, h: HouseId) -> (usize, usize) {
    let mut total = 0;
    let mut fits = 0;
    for l in &w.econ.lines.lines {
        if l.house != h || !l.kind.unit() {
            continue;
        }
        let Some(i) = &l.item else { continue };
        total += 1 + l.queue.len();
        let speed = dm::steps(w, h, i.t.kind);
        let mut eta = if i.done_tick == Some(w.tick - 1) {
            // S-0411 claim 9. Release is due this tick, before the next job.
            w.tick
        } else if i.running() && !i.waiting {
            i.due + ((STEPS - i.progress - 1) / speed) * i.period + 1
        } else {
            continue;
        };
        if eta >= dm::BELL {
            continue;
        }
        fits += 1;
        for &t in &l.queue {
            eta += (STEPS / speed) * production::period(w, h, t) + 1;
            if eta >= dm::BELL {
                break;
            }
            fits += 1;
        }
    }
    (fits, total)
}

fn hint(w: &World, h: HouseId) -> &'static str {
    let mut yard = false;
    let mut power = false;
    let mut factory = false;
    for o in w
        .objects
        .values()
        .filter(|o| o.owner == Some(h) && o.on_map && o.kind == Kind::Building)
    {
        let b = &w.rules().buildings[o.type_index as usize];
        yard |= b.factory == Some(FactoryKind::Building);
        power |= b.raw.econ.power.unwrap_or(0) > 0;
        factory |= matches!(
            b.factory,
            Some(FactoryKind::Vehicle | FactoryKind::Infantry)
        );
    }
    if !yard {
        "Deploy your construction vehicle to start building."
    } else if !power {
        "Build power, then place a barracks or factory."
    } else if !factory {
        "Place a barracks or factory. Keep the exit clear."
    } else {
        "Stage near home. At 01:00 choose a line to double."
    }
}

/// Draw over the battlefield, adding the two commitments as ordinary
/// keyboard and pointer targets above the map target.
pub fn view(
    w: &World,
    local: Option<HouseId>,
    map: Rect,
    hover: Option<Point>,
    targets: &mut Targets<HudHit>,
) -> DrawList {
    let mut d = DrawList::new();
    let width = (map.w - 12).clamp(0, 426);
    let x = map.x + (map.w - width) / 2;
    let y = map.y + 6;
    let build = dm::preparing(w);
    let sprint = build && w.tick >= dm::LAST_CALL;
    let seats = dm::armies(w);
    let me = local.filter(|&h| !w.houses[usize::from(h.0)].econ.result.defeated);
    let choose = sprint
        && me
            .and_then(|h| dm::commander(w, h))
            .is_some_and(|s| s.boost.is_none());
    let mut report = Vec::new();
    if sprint {
        for (i, p) in w.houses.iter().enumerate() {
            let h = HouseId(i as u8);
            if Some(h) == me || p.role != HouseRole::Player || p.removed || p.econ.result.defeated {
                continue;
            }
            if let Some(s) = dm::commander(w, h) {
                let a = s.snapshot;
                report.push(format!(
                    "{}  {} inf / {} veh",
                    p.name, a.infantry, a.vehicles
                ));
            }
        }
    }
    let report_rows = report.len().div_ceil(2) as i32;
    let panel = Rect::new(
        x,
        y,
        width,
        40 + report_rows * 15 + if choose { 26 } else { 0 },
    );
    d.fill(panel, [18, 20, 24, 226]);
    let (phase, left, duration) = if build {
        (
            if sprint { "LAST CALL" } else { "BUILD" },
            dm::BELL - w.tick,
            dm::BELL,
        )
    } else if w.tick < dm::OVERTIME {
        ("BATTLE", dm::OVERTIME - w.tick, dm::OVERTIME - dm::BELL)
    } else {
        (
            "OVERTIME",
            dm::PULSE - (w.tick - dm::OVERTIME) % dm::PULSE,
            dm::PULSE,
        )
    };
    let urgent = left <= dm::SECOND * 10 || w.tick >= dm::OVERTIME;
    let accent = if urgent { colour::BAD } else { colour::ACCENT };
    d.fill(Rect::new(x, y, width, 2), colour::EDGE);
    d.fill(Rect::new(x, y, width * left / duration, 2), accent);
    let label = if build {
        "Attack"
    } else if w.tick < dm::OVERTIME {
        "Overtime"
    } else {
        "Next pulse"
    };
    let fielded = if let Some(h) = me {
        let a = seats[usize::from(h.0)];
        format!("{} inf / {} veh", a.infantry, a.vehicles)
    } else {
        format!("{} units", seats.iter().map(|a| a.total()).sum::<usize>())
    };
    d.text_left(
        Rect::new(x + 6, y + 4, width - 12, 16),
        &format!("{phase}   {label} in {}     |     {fielded}", clock(left)),
        accent,
    );
    let mut ink = colour::TEXT;
    let message = if !build {
        if w.tick >= dm::OVERTIME {
            format!(
                "Next pulse takes {}% of maximum health.",
                ((w.tick - dm::OVERTIME) / dm::PULSE + 2) * 5
            )
        } else {
            let left = seats.iter().filter(|a| a.total() > 0).count();
            format!("Bases destroyed. {left} armies left. Last one wins.")
        }
    } else if let Some(h) = me {
        if sprint {
            let (fits, total) = forecast(w, h);
            if fits < total {
                ink = colour::BAD;
            }
            let pick = match dm::commander(w, h).and_then(|s| s.boost) {
                None => "Choose once",
                Some(Boost::Infantry) => "2x infantry",
                Some(Boost::Vehicles) => "2x vehicles",
            };
            format!("{pick}   |   Est. {fits}/{total} ready   |   01:00 intel")
        } else {
            hint(w, h).to_owned()
        }
    } else if sprint {
        "01:00 intel. Each player can double one line.".to_owned()
    } else {
        "Truce. All buildings fall at zero.".to_owned()
    };
    d.text_left(Rect::new(x + 6, y + 20, width - 12, 16), &message, ink);
    for (i, line) in report.iter().enumerate() {
        let col = width / 2;
        d.text_left(
            Rect::new(
                x + 6 + i as i32 % 2 * col,
                y + 36 + i as i32 / 2 * 15,
                col - 8,
                15,
            ),
            line,
            colour::DIM,
        );
    }
    if choose {
        for (i, (b, name)) in [
            (Boost::Infantry, "Double infantry"),
            (Boost::Vehicles, "Double vehicles"),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::new(
                x + 6 + i as i32 * (width / 2),
                panel.bottom() - 26,
                width / 2 - 12,
                21,
            );
            widget::button(&mut d, r, name, hover.is_some_and(|p| r.contains(p)), true);
            targets.push(r, HudHit::Overdrive(b));
        }
    }
    d
}
