use super::*;
use crate::geom::Rect;
use crate::hud::{HudHit, Layout};

fn player(i: u8) -> HouseRow {
    HouseRow {
        house: HouseId(i * 2),
        name: format!("Computer {i}"),
        country: "Orchard".into(),
        team: Some(3),
        colour: [200, 40, 40],
        credits: 7000,
        defeated: i == 2,
        forces: Forces {
            infantry: 3,
            vehicles: 5,
            aircraft: 2,
            buildings: 1,
        },
        stats: stats::Stats {
            kills: 10,
            losses: 23,
            score: 590,
            shown: None,
        },
        built: 27,
        power: (20, 50),
        low_power: true,
        activity: Some("Attack"),
    }
}

fn model() -> WatchModel {
    WatchModel {
        houses: vec![player(1), player(2)],
        selected: vec![
            "Tank".into(),
            "Computer 1".into(),
            "Health 300 / 300".into(),
        ],
        ..Default::default()
    }
}
// design: watch mode (lead request 2026-11-02, an extra not in the original): each house's name, credits or defeat, and the selected object
#[test]
fn the_panel_lists_each_house_and_the_selection() {
    let (d, _) = view(&model(), (800, 600), Some(1), None);
    let texts = d.texts();
    for s in [
        "Computer 1",
        "$ 7000",
        "Computer 2",
        "Orchard",
        "Attack",
        "defeated",
        "Tank",
        "Health 300 / 300",
    ] {
        assert!(texts.contains(&s), "{s} missing from {texts:?}");
    }
}

// design: watch mode (lead request 2026-11-02, an extra not in the original): no orders in a watch game
#[test]
fn the_panel_offers_no_order() {
    let (_, t) = view(&model(), (800, 600), Some(1), None);
    for (_, hit) in &t.list {
        assert!(
            matches!(
                hit,
                HudHit::Map | HudHit::Radar | HudHit::Options | HudHit::Watch(_)
            ),
            "{hit:?}"
        );
    }
    let l = Layout::observer((800, 600));
    assert!(l.command_bar.is_empty());
    assert_eq!(l.map.bottom(), 600);
    assert_eq!(t.hit(l.radar.centre()), Some(HudHit::Radar));
    assert_eq!(t.hit(l.options.centre()), Some(HudHit::Options));
}

#[test]
fn eight_players_fit_with_large_numbers_and_an_inspection() {
    let mut m = model();
    m.houses = (1..=8).map(player).collect();
    m.houses[0].name = "A remarkably long computer name".into();
    m.houses[0].country = "A remarkably long country name".into();
    m.houses[0].activity = Some("Attack-move");
    for h in &mut m.houses {
        h.credits = i32::MAX;
        h.stats.kills = i32::MIN;
        h.stats.losses = 3_000_000;
    }
    for size in [(480, 360), (640, 480), (960, 600), (1280, 900)] {
        let (d, t) = view(&m, size, Some(1), None);
        text_fits(&d, size);
        let text = d.texts();
        assert!(text.contains(&"Health 300 / 300"));
        assert!(text.contains(&"Computer 8"), "{text:?}");
        let mut used: Vec<Rect> = Vec::new();
        for (r, hit) in &t.list {
            assert!(r.bottom() <= size.1 && r.right() <= size.0);
            assert!(
                used.iter().all(|other| r.intersect(other).is_empty()),
                "{r:?} {hit:?}"
            );
            used.push(*r);
        }
        for h in &m.houses {
            let action = HudHit::Watch(Action::Profile(h.house));
            assert_eq!(t.rect_of(&action).is_some(), !h.defeated);
        }
    }
}

#[test]
fn compact_profile_pages_all_lines_and_keeps_inspection() {
    let mut m = model();
    m.profile = Some(Profile {
        house: m.houses[0].house,
        following: true,
        vision: Vision::Player,
        marker: None,
        units: vec![
            ("Scout".into(), 12),
            ("Transport with a very long name".into(), 2),
        ],
        page: 0,
        lines: (1..=6)
            .map(|i| Production {
                name: format!("Maker {i}"),
                percent: 45,
                status: None,
                queued: 3,
            })
            .collect(),
    });
    m.houses[0].stats.score = i32::MIN;
    m.houses[0].built = 998_900;
    m.houses[0].forces.vehicles = 123_456_789;
    m.houses[0].forces.infantry = 999_999;
    let mut names = std::collections::BTreeSet::new();
    for _ in 0..6 {
        let (d, t) = view(&m, (640, 480), Some(1), None);
        text_fits(&d, (640, 480));
        let text = d.texts();
        for s in [
            "Orchard",
            "Team 3",
            "Built / Live pts",
            "Low power",
            "Health 300 / 300",
            "45% +3",
            "Player",
            "Fog",
            "Attack",
        ] {
            assert!(text.contains(&s), "{s} missing in {text:?}");
        }
        names.extend(
            text.iter()
                .filter(|s| s.starts_with("Maker"))
                .map(|s| s.to_string()),
        );
        let page = t
            .list
            .iter()
            .find_map(|(_, h)| match h {
                HudHit::Watch(Action::NextPage(pages)) => {
                    Some((m.profile.as_ref()?.page + 1) % pages)
                }
                _ => None,
            })
            .unwrap();
        m.profile.as_mut().unwrap().page = page;
        if page == 0 {
            break;
        }
    }
    assert_eq!(names.len(), 6);
    let (d, _) = view(&m, (1024, 768), Some(1), None);
    text_fits(&d, (1024, 768));
    assert!(d.texts().contains(&"Top unit types"));
    assert!(d.texts().contains(&"Scout"));
    assert!(d.texts().contains(&"12"));
    let (d, t) = view(&m, (480, 360), Some(1), None);
    text_fits(&d, (480, 360));
    for action in [
        Action::Overview,
        Action::Follow,
        Action::Home,
        Action::Vision(Vision::Fog),
    ] {
        assert!(t.rect_of(&HudHit::Watch(action)).is_some());
    }
}

// spec: S-0414 claims 7 and 20-23, S-0405 claim 4. Counters stay
// associated with the actual house, even with holes in the roster.
#[test]
fn roster_keeps_house_ids_and_excludes_passengers_and_dead_objects() {
    use glasnost_sim::testkit;
    let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
    w.houses.truncate(2);
    for _ in 2..6 {
        w.houses.push(w.houses[1].clone());
    }
    w.houses[1].role = HouseRole::Neutral;
    w.houses[2].role = HouseRole::Special;
    w.houses[3].removed = true;
    w.houses[4].econ.setup.observer = true;
    let h = HouseId(5);
    let at = testkit::mid(40, 0, 0);
    let vehicle = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, at, 0);
    let o = w.obj_mut(vehicle).unwrap();
    o.owner = Some(h);
    let t = TypeRef {
        kind: o.kind,
        index: o.type_index,
    };
    let mut copy = o.clone();
    copy.id.0 += 1;
    copy.on_map = false;
    w.objects.insert(copy.id, copy.clone());
    copy.id.0 += 1;
    copy.on_map = true;
    copy.health = 0;
    w.objects.insert(copy.id, copy);
    let e = &mut w.houses[5].econ;
    e.setup.team = Some(3);
    e.power.output = 43;
    e.power.drain = 57;
    e.result.stats.kills = 7;
    e.result.stats.losses = 3;
    e.result.stats.score = 133;
    e.tech.ever_built.insert(t, 9);
    let (rows, units) = roster(&w, Some(h), |id| [id.0, 0, 0], |_| None);
    assert_eq!(units, [(t, 1)]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].house, HouseId(0));
    let r = &rows[1];
    assert_eq!((r.house, r.colour, r.team), (h, [5, 0, 0], Some(3)));
    assert_eq!((r.forces.vehicles, r.forces.units()), (1, 1));
    assert_eq!((r.power, r.low_power), ((43, 57), true));
    assert_eq!(
        (
            r.stats.kills,
            r.stats.losses,
            r.stats.score,
            r.stats.shown,
            r.built
        ),
        (7, 3, 133, None, 9)
    );
}

// design: watch mode. Changing profile changes the breakdown, never
// the comparison totals. Ties are stable across frames.
#[test]
fn unit_breakdown_counts_only_the_profile_and_sorts_by_number() {
    use glasnost_sim::testkit;
    let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
    for (i, (name, h)) in [
        ("CART", 0),
        ("BUGGY", 0),
        ("CRUSHER", 0),
        ("BUGGY", 0),
        ("CART", 1),
    ]
    .into_iter()
    .enumerate()
    {
        testkit::spawn(
            &mut w,
            Kind::Vehicle,
            name,
            h,
            testkit::mid(40, i as i32, 0),
            0,
        );
    }
    let rows = |h| roster(&w, h, |_| [0; 3], |_| None);
    let (all, units) = rows(None);
    assert!(units.is_empty());
    let by_type = |h| {
        let (houses, units) = rows(Some(HouseId(h)));
        assert_eq!(houses, all);
        units
            .into_iter()
            .map(|(t, n)| (t.index, n))
            .collect::<Vec<_>>()
    };
    assert_eq!(by_type(0), [(2, 2), (0, 1), (1, 1)]);
    assert_eq!(by_type(1), [(0, 1)]);
}

// spec: S-0403 claim 1, S-0404 claims 3-5 and 8. The progress bar is
// independent of the status and the pending total excludes its head.
#[test]
fn production_reports_progress_and_waits_for_only_this_house() {
    use glasnost_sim::{testkit, world::ObjectId};
    use production::{Hold, Item, Line, LineKind, STEPS};
    let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
    let h = HouseId(0);
    let t = TypeRef {
        kind: Kind::Vehicle,
        index: 1,
    };
    let next = TypeRef { index: 2, ..t };
    let item = Item {
        t,
        object: ObjectId(1),
        progress: STEPS / 2,
        owed: 0,
        start_price: 0,
        period: 1,
        due: 0,
        hold: Hold::None,
        waiting: false,
        remaining: 0,
        done_tick: None,
    };
    let line = Line {
        house: h,
        kind: LineKind::Ground,
        item: Some(item),
        queue: vec![next, t],
    };
    let other = Line {
        house: HouseId(1),
        ..line.clone()
    };
    w.econ.lines.lines = vec![line, other];
    let read = |w: &World| {
        let v = production_lines(w, h, |ty| format!("Unit {}", ty.index));
        assert_eq!(v.len(), 1);
        v.into_iter().next().unwrap()
    };
    assert_eq!(
        read(&w),
        Production {
            name: "Unit 1".into(),
            percent: 50,
            status: None,
            queued: 2
        }
    );
    w.econ.lines.lines[0].item.as_mut().unwrap().waiting = true;
    assert_eq!(read(&w).status, Some("No funds"));
    w.econ.lines.lines[0].item.as_mut().unwrap().hold = Hold::Auto;
    assert_eq!(read(&w).status, Some("Held"));
    let item = w.econ.lines.lines[0].item.as_mut().unwrap();
    item.hold = Hold::None;
    item.waiting = false;
    item.progress = STEPS;
    assert_eq!(read(&w).status, Some("Ready"));
    assert_eq!(read(&w).percent, 100);
    w.econ.lines.lines[0].item = None;
    assert_eq!(
        read(&w),
        Production {
            name: "Unit 2".into(),
            percent: 0,
            status: Some("Queued"),
            queued: 1
        }
    );
}

fn text_fits(d: &crate::draw::DrawList, size: (i32, i32)) {
    use crate::{draw::Prim, font};
    let mut lines: Vec<(Rect, &String)> = Vec::new();
    for p in &d.prims {
        let Prim::Text {
            x, y, text, clip, ..
        } = p
        else {
            continue;
        };
        let r = Rect::new(*x, *y, font::text_width(text), 7);
        assert!(
            r.bottom() <= size.1 && r.right() <= size.0 && *x >= 0 && *y >= 0,
            "{text} at {r:?}"
        );
        assert_eq!(&r, &r.intersect(clip), "clipped {text}");
        for (rect, s) in &lines {
            if *s == text && *rect == r {
                continue;
            }
            assert!(
                r.intersect(rect).is_empty(),
                "{s} at {rect:?} overlaps {text} at {r:?}"
            );
        }
        lines.push((r, text));
    }
}

#[test]
fn compact_watch_view_uses_full_map_safe_areas_and_touch_targets() {
    use crate::geom::SafeArea;
    use crate::hud::{CompactHud, HudHit, TouchAction};
    let mut m = WatchModel {
        zoom: Zoom {
            percent: 67,
            stop: None,
        },
        seconds: 125,
        houses: vec![
            HouseRow {
                house: HouseId(0),
                name: "Red".into(),
                country: "Soviet".into(),
                team: None,
                colour: [210, 48, 48],
                credits: 4500,
                defeated: false,
                forces: Forces {
                    infantry: 6,
                    vehicles: 4,
                    aircraft: 0,
                    buildings: 5,
                },
                stats: stats::Stats {
                    kills: 3,
                    losses: 1,
                    score: 1200,
                    ..stats::Stats::default()
                },
                built: 10,
                power: (200, 140),
                low_power: false,
                activity: Some("Attacking"),
            },
            HouseRow {
                house: HouseId(1),
                name: "Blue".into(),
                country: "Allied".into(),
                team: None,
                colour: [48, 110, 220],
                credits: 3200,
                defeated: false,
                forces: Forces {
                    infantry: 4,
                    vehicles: 3,
                    aircraft: 0,
                    buildings: 4,
                },
                stats: stats::Stats {
                    kills: 1,
                    losses: 3,
                    score: 900,
                    ..stats::Stats::default()
                },
                built: 8,
                power: (150, 120),
                low_power: false,
                activity: Some("Building"),
            },
        ],
        selected: vec!["Heavy Tank".into(), "Red".into(), "400 / 400".into()],
        ..WatchModel::default()
    };
    for size in [(360, 700), (393, 733), (667, 320), (852, 333)] {
        let safe = if crate::geom::is_portrait(size) {
            SafeArea {
                top: 44,
                right: 0,
                bottom: 24,
                left: 0,
            }
        } else {
            SafeArea {
                top: 0,
                right: 48,
                bottom: 16,
                left: 48,
            }
        };
        let compact = CompactHud {
            drawer_open: true,
            landscape_collapsed: false,
            radar_open: true,
            touch_ui: true,
            safe,
            ..CompactHud::default()
        };
        // Overview mode
        m.profile = None;
        let (d, t, metrics) = view_compact(&m, size, Some(1), None, compact, 0);
        assert!(d.texts().iter().any(|s| s.contains("Tap a player")));
        assert!(!d.texts().iter().any(|s| s.contains("Click a unit")));
        assert!(!metrics.viewport.is_empty());
        for (r, hit) in &t.list {
            if !matches!(hit, HudHit::Map | HudHit::Touch(TouchAction::Panel)) {
                assert!(
                    r.x >= safe.left
                        && r.right() <= size.0 - safe.right
                        && r.y >= safe.top
                        && r.bottom() <= size.1 - safe.bottom,
                    "{size:?} {hit:?} violates safe area {safe:?}: {r:?}"
                );
                if !matches!(hit, HudHit::Radar) {
                    assert!(r.h >= 36, "{size:?} {hit:?} too short: {r:?}");
                }
            }
        }
        assert!(t.rect_of(&HudHit::Watch(Action::ZoomOut)).is_some());
        assert!(t.rect_of(&HudHit::Watch(Action::ZoomIn)).is_some());
        assert!(
            t.rect_of(&HudHit::Watch(Action::Profile(HouseId(0))))
                .is_some()
        );
        assert!(t.rect_of(&HudHit::Options).is_some());

        // Profile mode
        m.profile = Some(Profile {
            house: HouseId(0),
            following: true,
            vision: Vision::Player,
            marker: None,
            units: vec![("Heavy Tank".into(), 4)],
            lines: Vec::new(),
            page: 0,
        });
        let (_, tp, _) = view_compact(&m, size, Some(1), None, compact, 0);
        assert!(tp.rect_of(&HudHit::Watch(Action::Follow)).is_some());
        assert!(tp.rect_of(&HudHit::Watch(Action::Home)).is_some());
        assert!(
            tp.rect_of(&HudHit::Watch(Action::Vision(Vision::Fog)))
                .is_some()
        );
        for (r, hit) in &tp.list {
            if !matches!(
                hit,
                HudHit::Map | HudHit::Radar | HudHit::Touch(TouchAction::Panel)
            ) {
                assert!(r.h >= 36, "{size:?} profile {hit:?} too short: {r:?}");
            }
        }
    }

    // 8-player Watch match scrolls smoothly so players 5–8 are fully reachable.
    m.profile = None;
    m.houses = (1..=8u8)
        .map(|i| {
            let mut h = player(i);
            h.defeated = false;
            h
        })
        .collect();
    let compact = CompactHud {
        drawer_open: true,
        touch_ui: true,
        safe: SafeArea {
            top: 44,
            right: 0,
            bottom: 24,
            left: 0,
        },
        ..CompactHud::default()
    };
    let (d0, t0, m0) = view_compact(&m, (393, 733), Some(1), None, compact, 0);
    assert!(
        m0.overflows(),
        "8-player watch sheet must overflow and scroll"
    );
    assert!(
        d0.texts().contains(&"+4"),
        "dock should show +4 overflow chip"
    );
    assert!(
        t0.rect_of(&HudHit::Touch(TouchAction::WatchOverflow))
            .is_some(),
        "+4 chip must emit WatchOverflow instead of ToggleDrawer"
    );
    assert!(
        t0.rect_of(&HudHit::Watch(Action::Profile(HouseId(2))))
            .is_some()
    );
    let (d_bot, t_bot, _) = view_compact(&m, (393, 733), Some(1), None, compact, m0.max_scroll());
    assert!(
        t_bot
            .rect_of(&HudHit::Watch(Action::Profile(HouseId(16))))
            .is_some(),
        "scrolling Watch player list must expose player 8"
    );
    assert!(
        d_bot.texts().iter().any(|s| s.contains("Computer 8")),
        "player 8 card must render after scrolling"
    );

    // Verify scrollbar thumb tracks scroll position accurately (top at scroll=0, bottom at max_scroll).
    let track = Rect::new(
        m0.viewport.right() - 6,
        m0.viewport.y + 2,
        6,
        m0.viewport.h - 4,
    );
    let find_thumb = |d: &crate::draw::DrawList| -> Rect {
        d.prims
            .iter()
            .find_map(|p| match p {
                crate::draw::Prim::Fill { rect, rgba }
                    if *rgba == crate::draw::colour::EDGE
                        && rect.x == track.x + 1
                        && rect.w == track.w - 2 =>
                {
                    Some(*rect)
                }
                _ => None,
            })
            .expect("scrollbar thumb must be drawn")
    };
    let thumb_top = find_thumb(&d0);
    let thumb_bot = find_thumb(&d_bot);
    assert_eq!(
        thumb_top.y, track.y,
        "thumb sits at top of track when scroll=0"
    );
    assert_eq!(
        thumb_bot.bottom(),
        track.bottom(),
        "thumb sits at bottom of track when scroll=max_scroll"
    );
    assert!(thumb_top.h >= 16 && thumb_top.h < track.h);
}
