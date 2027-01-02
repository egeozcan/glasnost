//! Responsive mobile and touch UX integration tests on synthetic data
//! (invented rules and map, `glasnost_ai::fixture`; no install data).
//!
//! Tests portrait phones (e.g. 1440x2800 @ 3.5x -> 360x700 @ 4x and
//! 1179x2556 @ 3x -> 393x852), landscape phones (2556x1179 @ 3x -> 852x393),
//! and touch tablets (2360x1640 @ 2x -> 1180x820) end-to-end through `Client`,
//! covering all mobile HUD, touch gameplay, Watch mode, safe-area, soft
//! keyboard, long-press, fling scroll, and visual rendering paths.
//! When `GLASNOST_SHOT_DIR` is set, `mobile_screens_render_cleanly` writes
//! PNG snapshots of every compact screen and interaction state for visual QA.

use super::super::play::Tool;
use super::super::window::css_to_ui;
use super::access_tests::{client, deploy_base, own, session, session_mut, steps};
use super::touch::Phase;
use super::*;
use glasnost_convert::find::Listing;
use glasnost_convert::inputs::{InputFile, Inputs};
use glasnost_convert::{ImportOptions, convert};
use glasnost_fmt::mix::MixEntry;
use glasnost_sim::rules::Kind;
use glasnost_ui::end::{End, EndRow};
use glasnost_ui::geom::SafeArea;
use glasnost_ui::hud::{HudHit, PauseHit, TouchAction};
use glasnost_ui::menu::MenuHit;
use glasnost_ui::netmenu::{NetField, NetHit};
use glasnost_ui::settings::SettingsHit;
use glasnost_ui::setup::{MapEntry, SetupHit, SetupRules};
use glasnost_ui::watch;
use glasnost_vfs::ArchiveId;

fn tap(c: &mut Client, p: Point, ms: i64) {
    c.touch(Phase::Start, 1, p, ms, Modifiers::default());
    c.touch(Phase::End, 1, p, ms + 40, Modifiers::default());
    let _ = c.frame();
}

pub(super) fn tap_ui(c: &mut Client, r: Rect, ms: i64) {
    let sr = c.ui_scale().rect(r);
    tap(c, sr.centre(), ms);
}

pub(super) fn drag(c: &mut Client, from: Point, to: Point, ms: i64) {
    c.touch(Phase::Start, 1, from, ms, Modifiers::default());
    for k in 1..=6 {
        let p = Point::new(
            from.x + (to.x - from.x) * k / 6,
            from.y + (to.y - from.y) * k / 6,
        );
        c.touch(
            Phase::Move,
            1,
            p,
            ms + 20 * i64::from(k),
            Modifiers::default(),
        );
    }
    c.touch(Phase::End, 1, to, ms + 160, Modifiers::default());
    let _ = c.frame();
}

fn rich_install() -> Install {
    let file = FileRef {
        archive: ArchiveId(0),
        entry: MixEntry {
            id: 1,
            offset: 0,
            size: 0,
        },
    };
    let map_specs = [
        ("frostline", "Frostline Basin (4)", 4, "snow"),
        ("dune-pass", "Dune Pass (2)", 2, "desert"),
        ("iron-harbor", "Iron Harbor (4)", 4, "temperate"),
        ("red-canyon", "Red Canyon (6)", 6, "desert"),
        ("river-bend", "River Bend (2)", 2, "temperate"),
        ("northern-ridge", "Northern Ridge (4)", 4, "snow"),
        ("mesa-divide", "Mesa Divide (4)", 4, "desert"),
        ("green-valley", "Green Valley (2)", 2, "temperate"),
        ("polar-watch", "Polar Watch (8)", 8, "snow"),
        ("delta-flats", "Delta Flats (4)", 4, "temperate"),
        ("ashen-steppe", "Ashen Steppe (4)", 4, "desert"),
        ("glacier-run", "Glacier Run (2)", 2, "snow"),
        ("timber-cross", "Timber Cross (4)", 4, "temperate"),
        ("sunken-basin", "Sunken Basin (6)", 6, "temperate"),
        ("highland-gate", "Highland Gate (4)", 4, "snow"),
        ("amber-coast", "Amber Coast (8)", 8, "desert"),
    ];
    let maps = map_specs
        .iter()
        .map(|&(name, label, starts, theater)| {
            (
                Listing {
                    file,
                    archive: "synthetic".into(),
                    name: name.into(),
                    theater: theater.into(),
                    multiplayer: true,
                },
                MapEntry {
                    label: label.into(),
                    starts,
                },
            )
        })
        .collect();
    let map_hashes = map_specs.iter().map(|(n, ..)| format!("map-{n}")).collect();
    Install {
        setup: SetupRules {
            money: 10_000,
            money_range: (1000, 15_000, 500),
            units: 3,
            units_range: (1, 9),
            bases: true,
            flags: [false, true, true, true, true],
            game_speed: 3,
            countries: vec!["Alphaland".into(), "Betaland".into(), "Gammaland".into()],
            country_names: Vec::new(),
            mod_ais: Vec::new(),
            colours: vec![
                [220, 48, 48, 255],  // Red
                [48, 118, 232, 255], // Blue
                [238, 198, 40, 255], // Gold
                [48, 196, 78, 255],  // Green
                [172, 64, 218, 255], // Purple
                [238, 132, 36, 255], // Orange
                [52, 210, 220, 255], // Cyan
                [230, 96, 178, 255], // Pink
            ],
        },
        maps,
        map_hashes,
        map_info: Vec::new(),
        rules_hash: glasnost_ai::fixture::rules().hash.clone(),
        names: Default::default(),
        sounds: None,
        speech: None,
        bank: Default::default(),
        cursor_palette: Default::default(),
        strings: None,
        music: None,
        summary: "synthetic (10 maps)".into(),
    }
}

fn phone_client(physical: (i32, i32), dpr: f64) -> Client {
    let mut c = client((1024, 768), 100);
    c.set_window(physical, dpr);
    let _ = c.frame();
    c
}

fn rich_phone_client(physical: (i32, i32), dpr: f64) -> Client {
    let mut c = Client::new();
    c.cpu_map = false;
    c.settings.ui_scale = 100;
    c.set_window(physical, dpr);
    c.done(Done::Prepared(Vfs::default(), Ok(Box::new(rich_install()))));
    let _ = c.frame();
    c
}

fn start_mobile_game(c: &mut Client, ms: i64) {
    let r = c
        .menu_targets
        .rect_of(&MenuHit::Skirmish)
        .expect("Skirmish");
    tap_ui(c, r, ms);
    assert_eq!(c.shell.screen, Screen::Setup);
    let go = c.setup_targets.rect_of(&SetupHit::Start_).expect("Start");
    tap_ui(c, go, ms + 200);
    let Some(Job::Start {
        vfs,
        lobby,
        offered,
        seed,
        local,
        ..
    }) = c.job.take()
    else {
        panic!("expected Job::Start");
    };
    let rules = glasnost_ai::fixture::rules();
    let gs = ui_setup::game_setup(&lobby, &rules, &offered, seed, seed).unwrap();
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        rules,
        glasnost_ai::fixture::catalogue(),
        &gs,
    );
    let s = loaded.and_then(|l| Session::bare(l, "map-synthetic".into(), local));
    c.done(Done::Started(vfs, Box::new(s), SoundBank::new()));
    assert_eq!(c.shell.screen, Screen::Game);
    let _ = c.frame();
}

/// Packs 8-bit RGB into RGB565 for synthetic test scenes.
const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) >> 3) << 11) | (((g as u16) >> 2) << 5) | ((b as u16) >> 3)
}

/// Builds a 60×30 isometric diamond tile filled with palette indices computed
/// by `pixel(x, y)` (0 outside the diamond).
fn diamond_tile(pixel: impl Fn(i32, i32) -> u8) -> glasnost_fmt::image::IndexedImage {
    let mut px = vec![0u8; 60 * 30];
    for y in 0..30i32 {
        let half = if y < 15 { (y + 1) * 2 } else { (30 - y) * 2 };
        let x0 = (30 - half).max(0);
        let x1 = (30 + half).min(60);
        for x in x0..x1 {
            px[(y * 60 + x) as usize] = pixel(x, y);
        }
    }
    glasnost_fmt::image::IndexedImage::new(60, 30, px).unwrap()
}

/// Builds a simple isometric shaded block sprite (buildings & vehicles) so
/// mobile QA screenshots render realistic terrain + units behind HUD overlays.
fn block_sprite(
    w: u32,
    h: u32,
    top: u8,
    left: u8,
    right: u8,
    trim: u8,
) -> glasnost_fmt::image::IndexedImage {
    let mut px = vec![0u8; (w * h) as usize];
    let (wi, hi) = (w as i32, h as i32);
    let mid_x = wi / 2;
    let roof_h = hi / 2;
    for y in 0..hi {
        for x in 0..wi {
            let idx = (y * wi + x) as usize;
            if y < roof_h {
                let dy = (y - roof_h / 2).abs();
                let dx = (x - mid_x).abs();
                if dx * (roof_h / 2).max(1) + dy * (wi / 2).max(1) <= (wi / 2) * (roof_h / 2) {
                    px[idx] = if dx <= 4 && dy <= 3 { trim } else { top };
                }
            } else {
                let wall_y = y - roof_h;
                let max_dx = (wi / 2 - (wall_y * 2 / 3)).max(4);
                let dx = x - mid_x;
                if dx.abs() <= max_dx && wall_y < hi - roof_h - 1 {
                    px[idx] = if dx < 0 { left } else { right };
                }
            }
        }
    }
    glasnost_fmt::image::IndexedImage::new(w, h, px).unwrap()
}

/// Populates a bare synthetic `Session`'s scene with sunlit/shaded isometric
/// terrain tiles (grassland, dirt road, river, concrete base pad, trees) and
/// simple building/vehicle sprites so in-game and Watch shots show real
/// battlefield contrast behind HUD pills, banners and placement footprints.
fn paint_synthetic_terrain(s: &mut Session) {
    use glasnost_render::compose::{DepthTest, Paint, Profile};
    use glasnost_render::projection::cell_top;
    use glasnost_render::scene::{Group, Item, ItemDepth};

    if let Some(local) = s.play.local {
        glasnost_sim::econ::shroud::crate_reveal(&mut s.play.game.world, local);
    }
    // Detach the bare live redrawer so subsequent selection/step status
    // redraws do not truncate our synthetic scene items back to `static_len=0`.
    s.loaded.live = None;

    let mut row = [0u16; 256];
    // Sunlit & shaded olive grass
    row[1] = rgb565(94, 118, 62);
    row[2] = rgb565(108, 130, 70);
    row[3] = rgb565(82, 104, 54);
    row[4] = rgb565(120, 140, 78);
    // Warm sunlit dirt / sand road
    row[5] = rgb565(156, 138, 100);
    row[6] = rgb565(174, 154, 112);
    // River water
    row[7] = rgb565(42, 82, 122);
    row[8] = rgb565(56, 104, 148);
    // Concrete base pad
    row[9] = rgb565(112, 118, 122);
    row[10] = rgb565(88, 94, 98);
    // Dark forest / ridge shading (tests dark-background contrast too)
    row[11] = rgb565(38, 58, 30);
    row[12] = rgb565(50, 76, 38);
    // Red house building / unit
    row[16] = rgb565(204, 62, 56);
    row[17] = rgb565(146, 44, 42);
    row[18] = rgb565(112, 34, 34);
    row[19] = rgb565(232, 214, 154);
    // Blue house building / unit
    row[20] = rgb565(64, 124, 224);
    row[21] = rgb565(44, 86, 168);
    row[22] = rgb565(32, 62, 126);
    row[23] = rgb565(204, 224, 246);

    let grass_a = diamond_tile(|x, y| {
        if ((x * 7 + y * 13) & 7) == 0 {
            2
        } else if ((x + y) & 11) == 0 {
            3
        } else {
            1
        }
    });
    let grass_b = diamond_tile(|x, y| if ((x * 5 + y * 9) & 3) == 0 { 4 } else { 2 });
    let dirt = diamond_tile(|x, y| if ((x * 3 + y * 7) & 5) == 0 { 6 } else { 5 });
    let water = diamond_tile(|x, y| if ((x + y * 2) & 7) < 2 { 8 } else { 7 });
    let pad = diamond_tile(|x, y| if x == 30 || y == 15 { 10 } else { 9 });
    let woods = diamond_tile(|x, y| if ((x * 11 + y * 5) & 3) == 0 { 12 } else { 11 });
    let bld_red = block_sprite(76, 52, 16, 17, 18, 19);
    let bld_blue = block_sprite(76, 52, 20, 21, 22, 23);
    let veh_red = block_sprite(32, 22, 16, 17, 18, 19);
    let veh_blue = block_sprite(32, 22, 20, 21, 22, 23);

    // Collect spawned objects first so we can place pads and sprites cleanly.
    let objects: Vec<(glasnost_map::CellXY, Kind, u8)> = s
        .play
        .game
        .world
        .objects
        .values()
        .filter(|o| o.on_map)
        .map(|o| (o.pos.cell(), o.kind, o.owner.map_or(0, |h| h.0)))
        .collect();
    let f = s.loaded.map.footprint;

    let w = f.width;
    let h = f.height;
    let max_coord = w + h;
    let cells: Vec<glasnost_map::CellXY> = (1..max_coord)
        .flat_map(|cy| (1..max_coord).map(move |cx| glasnost_map::CellXY::new(cx, cy)))
        .filter(|&cell| s.play.game.world.cells.cell(cell).is_some())
        .collect();

    let scene = s.scene_mut();
    scene.images.clear();
    scene.rows.clear();
    scene.items.clear();
    scene.rows.push(row);
    let (img_ga, img_gb, img_dirt, img_water, img_pad, img_woods) = (0, 1, 2, 3, 4, 5);
    let (img_br, img_bb, img_vr, img_vb) = (6, 7, 8, 9);
    scene.images.extend([
        grass_a, grass_b, dirt, water, pad, woods, bld_red, bld_blue, veh_red, veh_blue,
    ]);

    for cell in cells {
        let (cx, cy) = (cell.x, cell.y);
        let (tx, ty) = cell_top(cx, cy);
        let near_bld = objects.iter().any(|(oc, k, _)| {
            *k == Kind::Building && (oc.x - cx).abs() <= 2 && (oc.y - cy).abs() <= 2
        });
        let img = if near_bld {
            img_pad
        } else if (cx - cy).abs() <= 1 {
            img_dirt
        } else if cx + cy >= max_coord - 10 && cx + cy <= max_coord - 6 {
            img_water
        } else if ((cx * 17 + cy * 31) & 15) == 0 {
            img_woods
        } else if ((cx + cy) & 1) == 0 {
            img_ga
        } else {
            img_gb
        };
        scene.items.push(Item {
            image: img,
            x: tx - 30,
            y: ty,
            test: DepthTest::Ignore,
            depth: ItemDepth::Tile {
                depth: None,
                reference_row: ty,
            },
            paint: Paint::Row(0),
            group: Group::Tiles,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    scene.cell_pass_len = scene.items.len();
    scene.cell_pass_rev = scene.cell_pass_rev.wrapping_add(1);

    for (cell, kind, owner) in objects {
        let (tx, ty) = cell_top(cell.x, cell.y);
        let (img, ox, oy, grp) = match (kind, owner % 2 == 0) {
            (Kind::Building, true) => (img_br, 38, 22, Group::Buildings),
            (Kind::Building, false) => (img_bb, 38, 22, Group::Buildings),
            (_, true) => (img_vr, 16, 4, Group::Vehicles),
            (_, false) => (img_vb, 16, 4, Group::Vehicles),
        };
        scene.items.push(Item {
            image: img,
            x: tx - ox,
            y: ty - oy,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: ty + 15,
                companion: None,
            },
            paint: Paint::Row(0),
            group: grp,
            provisional: false,
            object: None,
            stack: None,
        });
    }
}

fn start_watch_game_with(c: &mut Client, players: usize) {
    let rules = glasnost_ai::fixture::rules();
    let mut gs = glasnost_ai::fixture::setup(7);
    let template = gs.houses[0].clone();
    while gs.houses.len() < players {
        let idx = gs.houses.len();
        let mut h = template.clone();
        h.name = format!("AI {}", idx + 1);
        h.start = Some((idx % 4) as u32);
        gs.houses.push(h);
    }
    for (i, h) in gs.houses.iter_mut().enumerate() {
        h.ai = true;
        if h.name.is_empty() {
            h.name = format!("AI {}", i + 1);
        }
    }
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        rules,
        glasnost_ai::fixture::catalogue(),
        &gs,
    )
    .expect("bare watch map");
    let mut s = Session::bare(loaded, "map-watch".into(), None).expect("watch session");
    s.house_colours = vec![
        [220, 48, 48],
        [48, 118, 232],
        [238, 198, 40],
        [48, 196, 78],
        [172, 64, 218],
        [238, 132, 36],
        [52, 210, 220],
        [230, 96, 178],
    ];
    c.session = Some(s);
    c.shell.screen = Screen::Game;
    let size = c.size;
    let scale = c.ui_scale();
    session_mut(c).resize(size, scale);
    session_mut(c).set_touch_ui(true);
    let _ = c.frame();
}

fn start_watch_game(c: &mut Client) {
    start_watch_game_with(c, 4);
}

fn unblocked(c: &mut Client) {
    steps(c, 400, |c| {
        let w = &session(c).play.game.world;
        w.tick > w.orders_blocked_through
    });
}

/// Synthetic rules text naming the fixture's vehicle types so spawned mobile
/// units take part in live body drawing and S-0214 band-box selection.
fn vehicle_import() -> glasnost_convert::Import {
    let text = "[VehicleTypes]\n0=MASON\n1=LOBBER\n[MASON]\n[LOBBER]\n";
    convert(
        &Inputs {
            base: Some(InputFile {
                name: "rules.ini".into(),
                origin: "test".into(),
                bytes: text.as_bytes().to_vec(),
            }),
            ..Default::default()
        },
        &ImportOptions::default(),
    )
}

/// Enables S-0410 radar for the local house in a bare synthetic match.
fn enable_radar(c: &mut Client) {
    let s = session_mut(c);
    let local = usize::from(s.play.me().0);
    s.play.game.world.houses[local].econ.radar.available = true;
    let _ = c.frame();
}

fn all_in_bounds<T: std::fmt::Debug>(targets: &Targets<T>, size: (i32, i32), label: &str) {
    for (r, hit) in &targets.list {
        assert!(
            r.x >= 0 && r.y >= 0 && r.right() <= size.0 && r.bottom() <= size.1,
            "{label} target {hit:?} out of bounds {r:?} for {size:?}"
        );
    }
}

fn all_in_safe<T: std::fmt::Debug>(
    targets: &Targets<T>,
    size: (i32, i32),
    safe: SafeArea,
    skip: impl Fn(&T) -> bool,
    label: &str,
) {
    for (r, hit) in &targets.list {
        if skip(hit) {
            continue;
        }
        assert!(
            r.x >= safe.left
                && r.y >= safe.top
                && r.right() <= size.0 - safe.right
                && r.bottom() <= size.1 - safe.bottom,
            "{label} target {hit:?} violates safe area {safe:?}: {r:?} in {size:?}"
        );
    }
}

#[test]
fn portrait_phone_setup_scrolls_flings_avoids_search_autofocus_and_handles_keyboard() {
    // 1440x2800 @ 3.5x DPR -> factor 4 (360x700 logical px);
    // iPhone 15 Pro 1179x2556 @ 3x DPR -> factor 3 (393x852 logical px).
    assert_eq!(css_to_ui(44.0, 3.0, 3, 100), 44);
    assert_eq!(css_to_ui(59.0, 3.5, 4, 100), 52);

    for (physical, dpr, want_factor) in [((1440, 2800), 3.5, 4), ((1179, 2556), 3.0, 3)] {
        let mut c = rich_phone_client(physical, dpr);
        assert_eq!(c.display().factor, want_factor, "{physical:?}");
        all_in_bounds(&c.menu_targets, c.ui_size(), "menu");

        // Open Skirmish Setup by touch tap.
        let sk = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
        assert!(sk.h >= 38, "touch-sized menu button: {sk:?}");
        tap_ui(&mut c, sk, 100);
        assert_eq!(c.shell.screen, Screen::Setup);
        all_in_bounds(&c.setup_targets, c.ui_size(), "setup-top");

        // Player colour control uses colour names + swatches, never "Slot 3".
        let (list, _) = c.frame();
        assert!(
            !list.texts().iter().any(|t| t.starts_with("Slot ")),
            "should use colour names, not Slot N"
        );

        // Open compact Map Picker via touch: MUST NOT autofocus search (no unwanted keyboard).
        let open_maps = c.setup_targets.rect_of(&SetupHit::OpenMaps).unwrap();
        tap_ui(&mut c, open_maps, 300);
        assert!(c.shell.picker.open);
        assert!(
            !c.typing_text(),
            "opening Map Picker via touch must not autofocus search"
        );
        all_in_bounds(&c.setup_targets, c.ui_size(), "picker");

        // Smooth pixel scroll on compact Map Picker (10 maps overflow viewport).
        assert!(c.scroll_metrics.max_scroll() > 0, "10 maps overflow picker");
        let vp = c.ui_scale().rect(c.scroll_metrics.viewport);
        drag(
            &mut c,
            Point::new(vp.centre().x, vp.bottom() - 30),
            Point::new(vp.centre().x, vp.y + 30),
            350,
        );
        let after_drag = c.shell.picker.scroll_px;
        assert!(after_drag > 0, "compact picker scrolled smoothly in pixels");
        // Fling momentum continues scrolling on subsequent update ticks.
        c.update(550);
        c.update(582);
        assert!(
            c.shell.picker.scroll_px >= after_drag,
            "fling inertia continues scrolling picker"
        );

        // Tapping search activates virtual keyboard with enterkeyhint="search" and Done pill.
        let search = c.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
        tap_ui(&mut c, search, 700);
        assert!(c.typing_text(), "tapping search activates virtual keyboard");
        assert_eq!(c.enter_key_hint(), "search");
        assert!(
            c.keyboard_done_rect().is_some(),
            "floating touch Done button appears while typing"
        );
        // Simulating soft keyboard (260 px) enters compact keyboard_mode:
        // filters and duplicate MapsDone footer collapse so live map rows fill
        // the space above the single keyboard toolbar Done pill!
        let safe = SafeArea {
            top: 44,
            right: 0,
            bottom: 24,
            left: 0,
        };
        c.set_insets(safe, 260);
        let _ = c.frame();
        assert!(
            c.setup_targets.rect_of(&SetupHit::MapsDone).is_none(),
            "duplicate MapsDone footer hides while typing on mobile"
        );
        let kb_done = c.keyboard_done_rect().expect("single keyboard Done bar");
        assert!(
            kb_done.bottom() <= c.ui_size().1 - 260,
            "keyboard Done bar ({kb_done:?}) must sit above 260px keyboard"
        );
        let visible_rows = c
            .setup_targets
            .list
            .iter()
            .filter(|(_, h)| matches!(h, SetupHit::PickMap(_)))
            .count();
        assert!(
            visible_rows >= 4,
            "portrait map search must keep >= 4 live results visible above keyboard (got {visible_rows})"
        );
        c.set_mobile_text("dune");
        let _ = c.frame();
        // Pressing the mobile keyboard's Search (Enter) key dismisses the
        // keyboard while keeping the filtered map list open for selection!
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        let _ = c.frame();
        assert!(!c.typing_text(), "Search/Enter key dismissed touch typing");
        assert!(
            c.shell.picker.open,
            "Search/Enter key on touch must leave Map Picker open with filtered results"
        );
        // Re-focus search and verify tapping the floating Done pill also dismisses cleanly.
        let search2 = c.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
        tap_ui(&mut c, search2, 850);
        assert!(c.typing_text());
        c.set_mobile_text("frost");
        let _ = c.frame();
        let kb_done = c.keyboard_done_rect().unwrap();
        tap_ui(&mut c, kb_done, 900);
        assert!(!c.typing_text(), "floating Done pill dismissed typing");
        assert!(c.shell.picker.open);
        c.set_insets(SafeArea::ZERO, 0);
        let _ = c.frame();

        let done = c.setup_targets.rect_of(&SetupHit::MapsDone).unwrap();
        tap_ui(&mut c, done, 1_000);
        assert!(!c.shell.picker.open);

        // Touch-drag scroll down inside the 4-player Skirmish Setup viewport + fling momentum.
        assert!(c.scroll_metrics.max_scroll() > 0, "4-player setup scrolls");
        let vp = c.ui_scale().rect(c.scroll_metrics.viewport);
        drag(
            &mut c,
            Point::new(vp.centre().x, vp.bottom() - 40),
            Point::new(vp.centre().x, vp.y + 40),
            1_200,
        );
        let s1 = c.screen_scroll;
        assert!(s1 > 0, "touch drag scrolled 4-player setup");
        c.update(1_400);
        c.update(1_432);
        assert!(
            c.screen_scroll >= s1,
            "fling momentum carried setup scroll forward"
        );
        all_in_bounds(&c.setup_targets, c.ui_size(), "setup-scrolled");

        // Sticky footer Start game button stays >= 42px tall and starts a match.
        let go = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
        assert!(go.h >= 42, "touch-sized primary Start button: {go:?}");
        tap_ui(&mut c, go, 1_700);
        assert!(c.job.is_some(), "Start game started a match job");
    }
}

#[test]
fn portrait_phone_touch_placement_box_pan_live_long_press_more_and_safe_areas() {
    let mut c = phone_client((1179, 2556), 3.0);
    start_mobile_game(&mut c, 100);
    unblocked(&mut c);
    enable_radar(&mut c);
    session_mut(&mut c).network = true;
    let _ = c.frame();

    // Safe areas keep every HUD control inside notch + home indicator bounds.
    let safe = SafeArea {
        top: 44,
        right: 0,
        bottom: 28,
        left: 0,
    };
    c.set_insets(safe, 0);
    let _ = c.frame();
    all_in_safe(
        session(&c).hud_targets(),
        c.ui_size(),
        safe,
        |h| matches!(h, HudHit::Map | HudHit::Touch(TouchAction::Panel)),
        "portrait-hud-safe",
    );
    // Network game surfaces the touch Chat button in the portrait top bar.
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::OpenChat))
            .is_some(),
        "network game exposes touch Chat button"
    );
    session_mut(&mut c).network = false;
    c.set_insets(SafeArea::ZERO, 0);
    let _ = c.frame();

    // Spawn two friendly LOBBER vehicles at the centre.
    let (u1, u2) = {
        let s = session_mut(&mut c);
        s.loaded.import = vehicle_import();
        let me = s.play.me();
        let at = s.under(s.map_rect().centre()).0;
        let w = &mut s.play.game.world;
        let a = glasnost_sim::testkit::spawn(w, Kind::Vehicle, "LOBBER", me.0, at, 0);
        let b = glasnost_sim::testkit::spawn(
            w,
            Kind::Vehicle,
            "LOBBER",
            me.0,
            glasnost_map::CellXY::new(at.x + 1, at.y),
            0,
        );
        (a, b)
    };
    session_mut(&mut c).step();
    session_mut(&mut c).step();
    enable_radar(&mut c);
    session_mut(&mut c).play.clear_selection();
    let _ = c.frame();

    // Open radar AND arm Select simultaneously -> verify zero overlap & tapping
    // the Box-select banner Cancel disarms Select instead of hitting Radar!
    let rbtn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut c, rbtn, 560);
    let box_btn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
        .expect("Select button in portrait dock");
    assert!(box_btn.h >= 40, "Select button >= 40px: {box_btn:?}");
    tap_ui(&mut c, box_btn, 580);
    assert!(session(&c).box_select_armed());
    let radar_r = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Radar)
        .expect("radar active");
    let banner_cancel = session(&c)
        .hud_targets()
        .list
        .iter()
        .find(|(r, h)| *h == HudHit::Touch(TouchAction::ToggleBoxSelect) && r.y < c.ui_size().1 / 2)
        .map(|(r, _)| *r)
        .expect("box-select banner Cancel button");
    assert!(
        banner_cancel.intersect(&radar_r).is_empty(),
        "portrait box-select Cancel {banner_cancel:?} must not overlap open radar {radar_r:?}"
    );
    tap_ui(&mut c, banner_cancel, 590);
    assert!(
        !session(&c).box_select_armed(),
        "tapping box-select Cancel while radar is open must disarm Select"
    );
    // Close radar again and re-arm Select for the 2-finger pan + box capture check.
    let rbtn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut c, rbtn, 595);
    let box_btn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
        .expect("Select button in portrait dock");
    tap_ui(&mut c, box_btn, 600);
    assert!(session(&c).box_select_armed());

    let cam_before = session(&c).centre();
    let mid = session(&c).map_rect().centre();
    // Finger 1 starts on map, finger 2 joins -> seamless 2-finger pan!
    c.touch(
        Phase::Start,
        1,
        Point::new(mid.x - 30, mid.y),
        700,
        Modifiers::default(),
    );
    c.touch(
        Phase::Start,
        2,
        Point::new(mid.x + 30, mid.y),
        720,
        Modifiers::default(),
    );
    c.touch(
        Phase::Move,
        1,
        Point::new(mid.x - 70, mid.y - 40),
        750,
        Modifiers::default(),
    );
    c.touch(
        Phase::Move,
        2,
        Point::new(mid.x - 10, mid.y - 40),
        750,
        Modifiers::default(),
    );
    c.touch(
        Phase::End,
        1,
        Point::new(mid.x - 70, mid.y - 40),
        780,
        Modifiers::default(),
    );
    c.touch(
        Phase::End,
        2,
        Point::new(mid.x - 10, mid.y - 40),
        790,
        Modifiers::default(),
    );
    let _ = c.frame();
    assert_ne!(
        session(&c).centre(),
        cam_before,
        "two-finger pan moved camera while Select armed"
    );
    assert!(
        session(&c).box_select_armed(),
        "two-finger pan kept Select armed"
    );
    // Pan back so units are centred, then one-finger drag box-selects both!
    session_mut(&mut c).set_centre(cam_before);
    let _ = c.frame();
    drag(
        &mut c,
        Point::new(mid.x - 160, mid.y - 220),
        Point::new(mid.x + 160, mid.y + 220),
        900,
    );
    assert!(!session(&c).box_select_armed());
    assert!(
        session(&c).play.selection.contains(&u1) && session(&c).play.selection.contains(&u2),
        "box select captured both units"
    );

    // Tap More pill -> exposes Scatter, Type, Set, and Control Groups 1–4.
    let more = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleMore))
        .expect("More pill");
    tap_ui(&mut c, more, 1_200);
    for act in [
        TouchAction::Scatter,
        TouchAction::SelectType,
        TouchAction::ToggleGroupSet,
        TouchAction::Group(1),
        TouchAction::Group(4),
    ] {
        let r = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(act))
            .unwrap_or_else(|| panic!("missing More pill {act:?}"));
        assert!(r.h >= 36, "More pill {act:?} height >= 36: {r:?}");
    }
    // Assign group 1 via [Set] -> [1], clear selection, then recall group 1
    // directly from the persistent G1 quick-recall pill with NOTHING selected!
    let set_btn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleGroupSet))
        .unwrap();
    tap_ui(&mut c, set_btn, 1_300);
    let g1 = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Group(1)))
        .unwrap();
    tap_ui(&mut c, g1, 1_400);
    assert!(
        session(&c).play.groups.contains_key(&u1),
        "Set + Group 1 assigned selected units to group 1"
    );
    let clear_btn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Cancel))
        .expect("Clear pill");
    tap_ui(&mut c, clear_btn, 1_450);
    assert!(session(&c).play.selection.is_empty(), "selection cleared");
    let g1_recall = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Group(1)))
        .expect("G1 quick-recall pill must stay visible when nothing is selected");
    assert!(g1_recall.h >= 40, "G1 recall pill >= 40px: {g1_recall:?}");
    // Pan away from the squad, then double-tap G1 at the EXACT SAME pixel:
    // tap 1 selects Group 1 without moving G1; tap 2 centres camera on Group 1
    // with ZERO unintended Deploy or Stop orders!
    let far_cam = (session(&c).centre().0 + 360, session(&c).centre().1 + 260);
    session_mut(&mut c).set_centre(far_cam);
    let cam_away = session(&c).centre();
    let orders_before = session(&c).play.game.replay().orders.len();
    let _ = c.frame();
    c.update(1_500);
    tap_ui(&mut c, g1_recall, 1_500);
    assert!(
        session(&c).play.selection.contains(&u1) && session(&c).play.selection.contains(&u2),
        "tapping G1 with nothing selected recalls the control group"
    );
    let g1_after_select = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Group(1)))
        .expect("G1 must remain pinned after selecting group");
    assert_eq!(
        g1_recall, g1_after_select,
        "G1 pill coordinates must not shift when units are selected"
    );
    c.update(1_680);
    tap_ui(&mut c, g1_recall, 1_680);
    assert_ne!(
        session(&c).centre(),
        cam_away,
        "double-tapping G1 at the exact same position must centre camera on the squad"
    );
    assert_eq!(
        session(&c).play.game.replay().orders.len(),
        orders_before,
        "double-tapping G1 must never emit an unintended Deploy/Stop order"
    );
    session_mut(&mut c).play.clear_selection();

    // Deploy base so build icons appear.
    deploy_base(&mut c);
    enable_radar(&mut c);
    let _ = c.frame();

    // Open build drawer: first verify a slow 520 ms press on an IDLE cameo shows
    // NO hold progress/toast and starts construction normally (never consumes tap).
    let tab0 = session(&c).hud_targets().rect_of(&HudHit::Tab(0)).unwrap();
    assert!(tab0.h >= 40);
    tap_ui(&mut c, tab0, 2_000);
    let cameo0 = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .expect("cameo visible");
    let me = session(&c).play.me();
    let first_type = match glasnost_ui::hud::entries(session(&c).play.world(), me, 0)[0] {
        glasnost_ui::hud::Entry::Type(t) => t,
        _ => panic!("expected build type"),
    };
    let state = |c: &Client| {
        glasnost_sim::econ::sidebar::icon_state(session(c).play.world(), me, first_type)
    };
    assert!(state(&c).is_none(), "cameo 0 starts idle");
    let p_idle = c.ui_scale().rect(cameo0).centre();
    c.touch(Phase::Start, 1, p_idle, 2_100, Modifiers::default());
    c.update(2_350);
    assert_eq!(
        session(&c).compact.hold_progress,
        None,
        "idle build icon must never show Hold... progress"
    );
    c.update(2_620);
    assert!(
        !c.take_haptic_pulse(),
        "idle icon must not fire hold haptic"
    );
    assert_eq!(
        session(&c).hold_toast,
        None,
        "idle icon must not show hold toast"
    );
    c.touch(Phase::End, 1, p_idle, 2_640, Modifiers::default());
    let _ = c.frame();
    steps(&mut c, 5, |c| state(c).is_some());
    let _ = c.frame();
    assert!(
        state(&c).is_some(),
        "slow 540 ms tap on an idle build icon still starts construction"
    );

    // Now that Cameo 0 IS active, test LIVE long-press progress + immediate trigger at 450 ms!
    let cameo0 = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    let p_cameo = c.ui_scale().rect(cameo0).centre();
    // Press down and hold: at +250 ms live hold progress shows (~55%).
    c.touch(Phase::Start, 1, p_cameo, 2_700, Modifiers::default());
    c.update(2_950);
    assert!(
        session(&c)
            .compact
            .hold_progress
            .is_some_and(|(idx, pct)| idx == 0 && (40..100).contains(&pct)),
        "live long-press progress visible while finger held: {:?}",
        session(&c).compact.hold_progress
    );
    // At +460 ms (BEFORE lifting finger!) hold fires immediately with haptic pulse + toast!
    c.update(3_160);
    assert!(c.take_haptic_pulse(), "long-press triggered haptic pulse");
    assert_eq!(session(&c).hold_toast.as_deref(), Some("On hold"));
    steps(&mut c, 5, |c| state(c).is_some_and(|s| s.on_hold));
    assert!(
        state(&c).is_some_and(|s| s.on_hold),
        "long-press paused production while finger was still down"
    );
    // Lifting finger must NOT accidentally resume construction!
    c.touch(Phase::End, 1, p_cameo, 3_220, Modifiers::default());
    let _ = c.frame();
    for _ in 0..3 {
        session_mut(&mut c).step();
    }
    assert!(
        state(&c).is_some_and(|s| s.on_hold),
        "lifting finger after fired long-press does not click cameo"
    );

    // Resume construction and finish it to test NON-BLIND touch building placement!
    let cameo0 = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    tap_ui(&mut c, cameo0, 3_400);
    steps(&mut c, 500, |c| state(c).is_some_and(|s| s.ready));
    let _ = c.frame();
    assert!(state(&c).is_some_and(|s| s.ready), "building finished");

    // Tap ready cameo -> enters Tool::Place AND sets visible aim cell + Place/Cancel pills!
    let cameo0 = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    tap_ui(&mut c, cameo0, 4_000);
    assert!(matches!(session(&c).play.tool, Tool::Place(_)));
    let initial_aim = session(&c)
        .aim_cell()
        .expect("touch placement immediately shows preview footprint at view centre");
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::Confirm))
            .is_some(),
        "Place pill visible during touch placement"
    );
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::Cancel))
            .is_some(),
        "Cancel pill visible during touch placement"
    );

    // Find a valid buildable cell near the base and tap it on the map:
    // FIRST tap moves the preview footprint without blindly committing!
    let base_cell = {
        let bld = own(&c, Kind::Building)[0];
        session(&c).play.world().obj(bld).unwrap().pos.cell()
    };
    let valid_cell = (-8..=8)
        .flat_map(|dy| {
            (-8..=8).map(move |dx| glasnost_map::CellXY::new(base_cell.x + dx, base_cell.y + dy))
        })
        .find(|&cell| {
            cell != initial_aim && session(&c).play.preview(cell).is_some_and(|(_, ok)| ok)
        })
        .expect("valid build cell near base");
    let cell_screen = {
        let s = session(&c);
        let v = s.view();
        let (tx, ty) = glasnost_render::projection::cell_top(valid_cell.x, valid_cell.y);
        Point::new(tx - v.origin.0, ty + 15 - v.origin.1)
    };
    assert!(session(&c).on_map(cell_screen));
    tap(&mut c, cell_screen, 4_200);
    assert!(
        matches!(session(&c).play.tool, Tool::Place(_)),
        "first tap on new map cell moves preview instead of blind-placing"
    );
    assert_eq!(session(&c).aim_cell(), Some(valid_cell));

    // Tapping a cell INSIDE the already-valid footprint (a 1-cell adjustment!)
    // moves the footprint cleanly instead of prematurely committing in the old spot!
    let nudge_cell = session(&c)
        .play
        .preview(valid_cell)
        .unwrap()
        .0
        .into_iter()
        .find(|&cell| cell != valid_cell)
        .unwrap_or(valid_cell);
    let nudge_screen = {
        let s = session(&c);
        let v = s.view();
        let (tx, ty) = glasnost_render::projection::cell_top(nudge_cell.x, nudge_cell.y);
        Point::new(tx - v.origin.0, ty + 15 - v.origin.1)
    };
    tap(&mut c, nudge_screen, 4_300);
    assert!(
        matches!(session(&c).play.tool, Tool::Place(_)),
        "1-cell adjustment tap inside valid footprint must NOT prematurely commit"
    );
    assert_eq!(session(&c).aim_cell(), Some(nudge_cell));
    // Pan the battlefield so the current aim cell slides behind the top banner/bar:
    // Session::pan must automatically pull `aim_cell` back inside the unobstructed
    // `aim_safe_screen()` rectangle so the preview footprint never hides under HUD chrome!
    let cam_before_pan = session(&c).centre();
    let safe_box = session(&c).aim_safe_screen();
    let aim_before_pan = session(&c).aim_cell().unwrap();
    session_mut(&mut c).pan((0, 420));
    let aim_after_pan = session(&c).aim_cell().unwrap();
    assert_ne!(
        aim_after_pan, aim_before_pan,
        "panning aim behind top bar/banner must pull aim back into unobstructed view"
    );
    {
        let s = session(&c);
        let v = s.view();
        let (tx, ty) = glasnost_render::projection::cell_top(aim_after_pan.x, aim_after_pan.y);
        assert!(
            safe_box.contains(Point::new(tx - v.origin.0, ty + 15 - v.origin.1)),
            "pulled aim cell must sit inside unobstructed aim_safe_screen {safe_box:?}"
        );
    }
    session_mut(&mut c).set_centre(cam_before_pan);
    let _ = c.frame();
    // Move back to `valid_cell` and commit via the explicit Place pill!
    tap(&mut c, cell_screen, 4_350);
    assert_eq!(session(&c).aim_cell(), Some(valid_cell));

    // Tap the primary Place pill -> commits placement cleanly!
    let place_btn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Confirm))
        .unwrap();
    assert!(place_btn.h >= 40, "Place pill >= 40px: {place_btn:?}");
    let buildings_before = own(&c, Kind::Building).len();
    tap_ui(&mut c, place_btn, 4_400);
    assert_eq!(session(&c).play.tool, Tool::Select);
    steps(&mut c, 5, |c| {
        own(c, Kind::Building).len() > buildings_before
    });
    assert!(
        own(&c, Kind::Building).len() > buildings_before,
        "tapping Place pill constructed the building"
    );

    // Settings on mobile hides desktop bindings behind a collapsible toggle and shows Touch Guide.
    let opts = session(&c).hud_targets().rect_of(&HudHit::Options).unwrap();
    tap_ui(&mut c, opts, 5_000);
    let st = session(&c)
        .pause_targets()
        .rect_of(&PauseHit::Settings)
        .unwrap();
    tap_ui(&mut c, st, 5_100);
    assert_eq!(c.shell.screen, Screen::Settings);
    assert!(
        c.settings_targets
            .rect_of(&SettingsHit::Rebind(0))
            .is_none(),
        "keyboard rebindings collapsed by default on touch"
    );
    let toggle = c
        .settings_targets
        .rect_of(&SettingsHit::ToggleKeys)
        .expect("Keyboard controls toggle button");
    tap_ui(&mut c, toggle, 5_200);
    assert!(
        c.settings_targets
            .rect_of(&SettingsHit::Rebind(0))
            .is_some()
            || c.scroll_metrics.max_scroll() > 0,
        "expanding Keyboard controls reveals keybindings"
    );
}

#[test]
fn mobile_watch_mode_uses_compact_overlay_and_pinch_zoom() {
    for (physical, dpr) in [((1179, 2556), 3.0), ((2556, 1179), 3.0)] {
        let mut c = phone_client(physical, dpr);
        start_watch_game(&mut c);
        let safe = if glasnost_ui::geom::is_portrait(c.ui_size()) {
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
        c.set_insets(safe, 0);
        let _ = c.frame();

        // Full-screen battlefield (no fixed 168px desktop sidebar eating half the phone).
        assert_eq!(session(&c).map_rect(), Rect::new(0, 0, c.size.0, c.size.1));
        all_in_safe(
            session(&c).hud_targets(),
            c.ui_size(),
            safe,
            |h| matches!(h, HudHit::Map | HudHit::Touch(TouchAction::Panel)),
            "watch-safe",
        );

        // Two-finger pinch squeeze zooms out cleanly!
        let before_zoom = session(&c).watch_model().zoom.percent;
        let mid = session(&c).map_rect().centre();
        c.touch(
            Phase::Start,
            1,
            Point::new(mid.x - 80, mid.y),
            100,
            Modifiers::default(),
        );
        c.touch(
            Phase::Start,
            2,
            Point::new(mid.x + 80, mid.y),
            110,
            Modifiers::default(),
        );
        c.touch(
            Phase::Move,
            2,
            Point::new(mid.x + 20, mid.y),
            140,
            Modifiers::default(),
        );
        c.touch(
            Phase::End,
            1,
            Point::new(mid.x - 80, mid.y),
            160,
            Modifiers::default(),
        );
        c.touch(
            Phase::End,
            2,
            Point::new(mid.x + 20, mid.y),
            170,
            Modifiers::default(),
        );
        let _ = c.frame();
        assert!(
            session(&c).watch_model().zoom.percent < before_zoom,
            "pinch squeeze zoomed watch view out: {before_zoom} -> {}",
            session(&c).watch_model().zoom.percent
        );

        // Tapping drawer toggle opens/toggles observer drawer and exposes player profiles.
        let tog = session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
            .expect("watch drawer toggle");
        assert!(tog.h >= 36);
        tap_ui(&mut c, tog, 300);
        assert!(
            session(&c)
                .hud_targets()
                .rect_of(&HudHit::Watch(watch::Action::Profile(HouseId(0))))
                .is_some()
                || !session(&c).compact.is_drawer_open(c.ui_size())
        );
    }

    // 8-player Watch match on portrait phone: `+4` opens & scrolls straight to
    // hidden players 5–8 (even if tapped while the drawer is ALREADY open!),
    // and touch-dragging scrolls smoothly through Player 8!
    let mut c8 = phone_client((1179, 2556), 3.0);
    start_watch_game_with(&mut c8, 8);
    session_mut(&mut c8).compact.drawer_open = false;
    let _ = c8.frame();
    let plus4 = session(&c8)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::WatchOverflow))
        .expect("+4 overflow chip in portrait Watch dock");
    tap_ui(&mut c8, plus4, 420);
    assert!(
        session(&c8).compact.drawer_open,
        "tapping +4 while closed opens the Watch player sheet"
    );
    assert!(
        session(&c8).watch_scroll > 0,
        "tapping +4 scrolls straight toward overflow players 5–8"
    );
    // Tapping +4 AGAIN while already open keeps the drawer open (never closes it!).
    let plus4_open = session(&c8)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::WatchOverflow))
        .unwrap();
    tap_ui(&mut c8, plus4_open, 460);
    assert!(
        session(&c8).compact.drawer_open,
        "tapping +4 while already open must NOT close the player sheet"
    );
    // Open P1's profile, then tap +4: must leave the profile view, stay open,
    // and scroll straight to hidden players 5–8 (including Player 8)!
    let p1_dock = session(&c8)
        .hud_targets()
        .rect_of(&HudHit::Watch(watch::Action::Profile(HouseId(0))))
        .expect("P1 tab in portrait Watch dock");
    tap_ui(&mut c8, p1_dock, 480);
    assert!(
        session(&c8).watch_model().profile.is_some(),
        "tapping P1 opened player 1 profile"
    );
    let plus4_prof = session(&c8)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::WatchOverflow))
        .unwrap();
    tap_ui(&mut c8, plus4_prof, 490);
    assert!(
        session(&c8).watch_model().profile.is_none(),
        "tapping +4 from a player profile must return to the player overview list"
    );
    assert!(session(&c8).compact.drawer_open);
    assert!(session(&c8).watch_scroll > 0);
    assert!(
        session(&c8)
            .hud_targets()
            .rect_of(&HudHit::Watch(watch::Action::Profile(HouseId(7))))
            .is_some(),
        "tapping +4 from a player profile must immediately expose player 8"
    );
}

#[test]
fn mobile_ime_live_sync_handles_composition_autocorrect_and_field_limits() {
    // Verify live full-value mirroring into Multiplayer Room code (12-char limit):
    // typing past the 12-char limit (14 chars) and backspacing 2 chars must
    // leave 12 chars (zero drift!), autocorrect replacements apply cleanly,
    // and Join activates as soon as 8 chars are entered.
    let mut c = rich_phone_client((1179, 2556), 3.0);
    let mp = c.menu_targets.rect_of(&MenuHit::Multiplayer).unwrap();
    tap_ui(&mut c, mp, 100);
    let code_f = c
        .net_targets
        .rect_of(&NetHit::Field(NetField::Code))
        .unwrap();
    tap_ui(&mut c, code_f, 150);
    assert_eq!(
        c.active_text_max_len(),
        Some(glasnost_ui::netmenu::CODE_CHARS)
    );

    for (raw, want) in [
        ("A", "A"),
        ("AB", "AB"),
        ("ABX", "ABX"),
        ("ABCD", "ABCD"),
        ("ABCDEFGH", "ABCDEFGH"),
        ("ABCDEFGHIJKLMN", "ABCDEFGHIJKL"), // 14 chars clamped to 12
        ("ABCDEFGHIJKL", "ABCDEFGHIJKL"),   // deleting 2 past limit still keeps 12!
        ("ABCDEFGHIJK", "ABCDEFGHIJK"),     // deleting 1 more leaves 11
    ] {
        c.set_mobile_text(raw);
        assert_eq!(
            c.active_text(),
            Some((3, want.to_owned())),
            "live IME sync at {raw:?} must yield {want:?}"
        );
    }
    let _ = c.frame();
    assert!(
        c.net_targets.rect_of(&NetHit::Join).is_some(),
        "Join button activates as soon as room code is composed"
    );

    // Verify Android autocorrect replacement ("teh" -> "the") in Your name field.
    let name_f = c
        .net_targets
        .rect_of(&NetHit::Field(NetField::Name))
        .unwrap();
    tap_ui(&mut c, name_f, 200);
    assert_eq!(
        c.active_text_max_len(),
        Some(glasnost_ui::netmenu::NAME_CHARS)
    );
    c.set_mobile_text("teh");
    assert_eq!(c.active_text(), Some((1, "teh".to_owned())));
    c.set_mobile_text("the");
    assert_eq!(c.active_text(), Some((1, "the".to_owned())));
}

#[test]
fn landscape_multiplayer_and_portrait_mappick_keyboard_keep_focused_field_visible() {
    // 1. Landscape 852×393 with 200 px soft keyboard: focusing Room code hides
    // the Back footer and scrolls Room code cleanly into the post-keyboard viewport!
    let mut lc = rich_phone_client((2556, 1179), 3.0);
    assert_eq!(lc.ui_size(), (852, 393));
    let mp = lc.menu_targets.rect_of(&MenuHit::Multiplayer).unwrap();
    tap_ui(&mut lc, mp, 100);
    let code_f = lc
        .net_targets
        .rect_of(&NetHit::Field(NetField::Code))
        .unwrap();
    tap_ui(&mut lc, code_f, 150);
    lc.set_insets(SafeArea::ZERO, 200);
    let _ = lc.frame();
    assert!(
        lc.net_targets.rect_of(&NetHit::Back).is_none(),
        "landscape Multiplayer hides Back footer while keyboard is open"
    );
    let vis_code = lc
        .net_targets
        .rect_of(&NetHit::Field(NetField::Code))
        .expect("Room code field must stay visible above 200px landscape keyboard");
    let vp = lc.scroll_metrics.viewport;
    assert!(
        vis_code.y >= vp.y && vis_code.bottom() <= vp.bottom(),
        "Room code {vis_code:?} must sit inside post-keyboard viewport {vp:?}"
    );
    let kb_done = lc.keyboard_done_rect().expect("keyboard Done toolbar");
    assert!(
        kb_done.y >= vp.bottom() && kb_done.bottom() <= lc.ui_size().1 - 200,
        "keyboard Done toolbar {kb_done:?} must sit cleanly below viewport {vp:?} and above 200px keyboard"
    );

    // 2. Portrait 360×620 with 290 px soft keyboard on MapPicker search:
    // filters & duplicate MapsDone collapse so >= 4 live map rows fit cleanly!
    let mut pc = rich_phone_client((1440, 2480), 4.0);
    assert_eq!(pc.ui_size(), (360, 620));
    let sk = pc.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    tap_ui(&mut pc, sk, 100);
    let open = pc.setup_targets.rect_of(&SetupHit::OpenMaps).unwrap();
    tap_ui(&mut pc, open, 150);
    let search = pc.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
    tap_ui(&mut pc, search, 200);
    pc.set_insets(SafeArea::ZERO, 290);
    let _ = pc.frame();
    assert!(
        pc.setup_targets.rect_of(&SetupHit::MapsDone).is_none(),
        "MapPicker hides duplicate MapsDone footer while searching on touch"
    );
    let rows = pc
        .setup_targets
        .list
        .iter()
        .filter(|(_, h)| matches!(h, SetupHit::PickMap(_)))
        .count();
    assert!(
        rows >= 4,
        "360×620 portrait MapPicker with 290px keyboard must show >= 4 live map rows (got {rows})"
    );
    let kb_done = pc.keyboard_done_rect().expect("single Done bar");
    assert!(kb_done.bottom() <= 620 - 290);
}

#[test]
fn landscape_phone_sidebar_collapses_expands_and_respects_safe_areas() {
    let mut c = phone_client((2556, 1179), 3.0);
    assert_eq!(c.display().factor, 3);
    start_mobile_game(&mut c, 100);
    deploy_base(&mut c);
    enable_radar(&mut c);
    let safe = SafeArea {
        top: 0,
        right: 48,
        bottom: 18,
        left: 48,
    };
    c.set_insets(safe, 0);
    let _ = c.frame();

    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Cameo(0))
            .is_some()
    );
    all_in_safe(
        session(&c).hud_targets(),
        c.ui_size(),
        safe,
        |h| matches!(h, HudHit::Map | HudHit::Touch(TouchAction::Panel)),
        "landscape-open-safe",
    );
    // Every button in landscape sidebar is >= 36px tall.
    for (r, hit) in &session(&c).hud_targets().list {
        if !matches!(
            hit,
            HudHit::Map | HudHit::Radar | HudHit::Touch(TouchAction::Panel)
        ) {
            assert!(r.h >= 36, "landscape button {hit:?} too short: {r:?}");
        }
    }

    // Collapse to floating top-right pill.
    let toggle = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
        .unwrap();
    tap_ui(&mut c, toggle, 1_000);
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Cameo(0))
            .is_none()
    );
    all_in_safe(
        session(&c).hud_targets(),
        c.ui_size(),
        safe,
        |h| matches!(h, HudHit::Map | HudHit::Touch(TouchAction::Panel)),
        "landscape-collapsed-safe",
    );

    // Open radar overlay while collapsed.
    let rbtn = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut c, rbtn, 1_200);
    assert!(session(&c).hud_targets().rect_of(&HudHit::Radar).is_some());

    // Re-expand right sidebar.
    let build = session(&c)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
        .unwrap();
    tap_ui(&mut c, build, 1_400);
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Cameo(0))
            .is_some()
    );
}

#[test]
fn tablet_keeps_desktop_sidebar_and_shows_touch_pills_after_touch() {
    let mut c = phone_client((2360, 1640), 2.0);
    assert_eq!(c.display().factor, 2);
    assert!(!glasnost_ui::geom::is_compact(c.ui_size()));
    start_mobile_game(&mut c, 100);
    unblocked(&mut c);
    enable_radar(&mut c);
    let _ = c.frame();

    assert!(session(&c).map_rect().w < c.size.0);
    assert!(session(&c).hud_targets().rect_of(&HudHit::Radar).is_some());
    assert!(
        session(&c)
            .hud_targets()
            .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
            .is_some(),
        "tablet gets floating Select touch pill after touch input"
    );
}

#[test]
fn mobile_screens_render_cleanly() {
    let shoot = |c: &mut Client, name: &str| {
        let rgba = c.frame_rgba();
        assert_eq!(rgba.len(), (c.size.0 * c.size.1 * 4) as usize);
        if let Ok(dir) = std::env::var("GLASNOST_SHOT_DIR") {
            std::fs::create_dir_all(&dir).unwrap();
            let path = std::path::Path::new(&dir).join(name);
            std::fs::write(
                path,
                crate::mapview::png::png(c.size.0 as u32, c.size.1 as u32, &rgba),
            )
            .unwrap();
        }
    };

    // 1. Portrait 1440x2800 @ 3.5x -> factor 4 (360x700) with rich 10-map 4-player install.
    let mut c = rich_phone_client((1440, 2800), 3.5);
    shoot(&mut c, "portrait-menu.png");

    // Multiplayer screen (normal + with soft keyboard inset & floating Done pill).
    let mp = c.menu_targets.rect_of(&MenuHit::Multiplayer).unwrap();
    tap_ui(&mut c, mp, 100);
    all_in_bounds(&c.net_targets, c.ui_size(), "portrait-multiplayer");
    shoot(&mut c, "portrait-multiplayer.png");
    let code_f = c
        .net_targets
        .rect_of(&NetHit::Field(NetField::Code))
        .unwrap();
    tap_ui(&mut c, code_f, 150);
    c.set_insets(SafeArea::ZERO, 240);
    let _ = c.frame();
    shoot(&mut c, "portrait-multiplayer-keyboard.png");
    let kb_done = c.keyboard_done_rect().unwrap();
    tap_ui(&mut c, kb_done, 180);
    c.set_insets(SafeArea::ZERO, 0);
    let _ = c.frame();
    let back = c.net_targets.rect_of(&NetHit::Back).unwrap();
    tap_ui(&mut c, back, 200);

    // Settings screen (touch guide + collapsed keyboard controls).
    let st = c.menu_targets.rect_of(&MenuHit::Settings).unwrap();
    tap_ui(&mut c, st, 300);
    shoot(&mut c, "portrait-settings-touch.png");
    let back = c.settings_targets.rect_of(&SettingsHit::Back).unwrap();
    tap_ui(&mut c, back, 400);

    // 4-player Skirmish Setup (genuinely scrolled: top != scrolled, with colour swatches & names).
    let sk = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    tap_ui(&mut c, sk, 500);
    // Assign explicit colours to slots 0 & 1 so swatches & names are visible alongside Random.
    if let Some(col0) = c.setup_targets.rect_of(&SetupHit::Colour(0, 1)) {
        tap_ui(&mut c, col0, 520);
    }
    if let Some(col1) = c.setup_targets.rect_of(&SetupHit::Colour(1, 1)) {
        tap_ui(&mut c, col1, 540);
        if let Some(col1b) = c.setup_targets.rect_of(&SetupHit::Colour(1, 1)) {
            tap_ui(&mut c, col1b, 560);
        }
    }
    let top_rgba = c.frame_rgba();
    shoot(&mut c, "portrait-setup-4p-top.png");
    let vp = c.ui_scale().rect(c.scroll_metrics.viewport);
    drag(
        &mut c,
        Point::new(vp.centre().x, vp.bottom() - 40),
        Point::new(vp.centre().x, vp.y + 40),
        600,
    );
    let scrolled_rgba = c.frame_rgba();
    assert_ne!(
        top_rgba, scrolled_rgba,
        "portrait-setup-4p-top and portrait-setup-4p-scrolled must differ"
    );
    shoot(&mut c, "portrait-setup-4p-scrolled.png");

    // Scroll back up to open multi-map Map Picker, then pixel-scroll the 10-map list!
    drag(
        &mut c,
        Point::new(vp.centre().x, vp.y + 40),
        Point::new(vp.centre().x, vp.bottom() - 40),
        800,
    );
    let open = c.setup_targets.rect_of(&SetupHit::OpenMaps).unwrap();
    tap_ui(&mut c, open, 900);
    let pvp = c.ui_scale().rect(c.scroll_metrics.viewport);
    drag(
        &mut c,
        Point::new(pvp.centre().x, pvp.bottom() - 30),
        Point::new(pvp.centre().x, pvp.y + 80),
        950,
    );
    shoot(&mut c, "portrait-mappick-list.png");
    // Portrait Map Picker with 290px soft keyboard (360×620 compact search mode).
    let mut pm = rich_phone_client((1440, 2480), 4.0);
    let skm = pm.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    tap_ui(&mut pm, skm, 100);
    let opm = pm.setup_targets.rect_of(&SetupHit::OpenMaps).unwrap();
    tap_ui(&mut pm, opm, 150);
    let sfm = pm.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
    tap_ui(&mut pm, sfm, 200);
    pm.set_insets(SafeArea::ZERO, 290);
    pm.apply_mobile_edit(0, "r");
    let _ = pm.frame();
    shoot(&mut pm, "portrait-mappick-keyboard.png");

    // Landscape Setup, Map Picker, and Multiplayer with 200px soft keyboard (852×393)!
    let mut lmenu = rich_phone_client((2556, 1179), 3.0);
    let lmp = lmenu.menu_targets.rect_of(&MenuHit::Multiplayer).unwrap();
    tap_ui(&mut lmenu, lmp, 100);
    let lcode = lmenu
        .net_targets
        .rect_of(&NetHit::Field(NetField::Code))
        .unwrap();
    tap_ui(&mut lmenu, lcode, 150);
    lmenu.set_insets(SafeArea::ZERO, 200);
    lmenu.apply_mobile_edit(0, "GLAS");
    let _ = lmenu.frame();
    shoot(&mut lmenu, "landscape-multiplayer-keyboard.png");
    let ldone = lmenu.keyboard_done_rect().unwrap();
    tap_ui(&mut lmenu, ldone, 180);
    lmenu.set_insets(SafeArea::ZERO, 0);
    let _ = lmenu.frame();
    let lback = lmenu.net_targets.rect_of(&NetHit::Back).unwrap();
    tap_ui(&mut lmenu, lback, 200);
    let lsk = lmenu.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    tap_ui(&mut lmenu, lsk, 250);
    if let Some(col0) = lmenu.setup_targets.rect_of(&SetupHit::Colour(0, 1)) {
        tap_ui(&mut lmenu, col0, 270);
    }
    shoot(&mut lmenu, "landscape-setup.png");
    let lop = lmenu.setup_targets.rect_of(&SetupHit::OpenMaps).unwrap();
    tap_ui(&mut lmenu, lop, 300);
    shoot(&mut lmenu, "landscape-mappick.png");

    let done = c.setup_targets.rect_of(&SetupHit::MapsDone).unwrap();
    tap_ui(&mut c, done, 1_100);

    // 2. Portrait in-game states (iPhone 15 Pro 1179x2556 @ 3x -> 393x852)
    // with real synthetic sunlit/shaded terrain + base + vehicles behind HUD!
    let mut gc = phone_client((1179, 2556), 3.0);
    gc.cpu_map = true;
    start_mobile_game(&mut gc, 1_200);
    unblocked(&mut gc);
    deploy_base(&mut gc);
    // Spawn a couple of friendly vehicles near the base so units & groups show live.
    let (v1, v2) = {
        let s = session_mut(&mut gc);
        s.loaded.import = vehicle_import();
        let me = s.play.me();
        let at = s.under(s.map_rect().centre()).0;
        let w = &mut s.play.game.world;
        let a = glasnost_sim::testkit::spawn(
            w,
            Kind::Vehicle,
            "LOBBER",
            me.0,
            glasnost_map::CellXY::new(at.x + 2, at.y + 1),
            0,
        );
        let b = glasnost_sim::testkit::spawn(
            w,
            Kind::Vehicle,
            "LOBBER",
            me.0,
            glasnost_map::CellXY::new(at.x + 3, at.y + 1),
            0,
        );
        (a, b)
    };
    session_mut(&mut gc).step();
    enable_radar(&mut gc);
    paint_synthetic_terrain(session_mut(&mut gc));
    // Step once after crate_reveal so the S-0410 radar observes all visible units,
    // and centre cleanly over the base so lush terrain fills the viewport edge-to-edge.
    session_mut(&mut gc).step();
    let base_centre = {
        let b = own(&gc, Kind::Building)[0];
        let c = session(&gc).play.world().obj(b).unwrap().pos.cell();
        glasnost_render::projection::cell_top(c.x, c.y)
    };
    session_mut(&mut gc).set_centre((base_centre.0, base_centre.1 + 140));
    session_mut(&mut gc).network = true;
    let _ = gc.frame();

    // Active radar overlay (REAL radar image + real sunlit terrain behind it!).
    let rbtn = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut gc, rbtn, 2_000);
    shoot(&mut gc, "portrait-game-radar-active.png");

    // Armed Box-select WHILE Radar stays open -> zero overlap on Cancel or text!
    let sel_btn = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleBoxSelect))
        .unwrap();
    tap_ui(&mut gc, sel_btn, 2_050);
    shoot(&mut gc, "portrait-game-box-armed-radar.png");
    // Close radar to also capture the clean full-width armed Box-select shot.
    let rbtn = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut gc, rbtn, 2_100);
    shoot(&mut gc, "portrait-game-box-armed.png");
    tap_ui(&mut gc, sel_btn, 2_150);

    // Assign groups 1 & 2, clear selection -> show G1 & G2 quick-recall pills!
    let bld = own(&gc, Kind::Building)[0];
    session_mut(&mut gc).play.selection = vec![v1, v2];
    session_mut(&mut gc).group_key(1, crate::game::session::GroupCommand::Make);
    session_mut(&mut gc).play.selection = vec![bld];
    session_mut(&mut gc).group_key(2, crate::game::session::GroupCommand::Make);
    session_mut(&mut gc).play.clear_selection();
    let _ = gc.frame();
    shoot(&mut gc, "portrait-game-groups-recall.png");

    // Tap G1 -> G1 stays in the EXACT same spot (lit) while Deploy..Clear sit above it!
    let g1_btn = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Group(1)))
        .unwrap();
    tap_ui(&mut gc, g1_btn, 2_250);
    shoot(&mut gc, "portrait-game-groups-selected.png");

    // Expanded drawer + More row + REAL (non-staged!) live long-press progress bar on Cameo 0!
    session_mut(&mut gc).play.selection = vec![v1, v2];
    let tab0 = session(&gc).hud_targets().rect_of(&HudHit::Tab(0)).unwrap();
    tap_ui(&mut gc, tab0, 2_400);
    let me = session(&gc).play.me();
    let first_type = match glasnost_ui::hud::entries(session(&gc).play.world(), me, 0)[0] {
        glasnost_ui::hud::Entry::Type(t) => t,
        _ => panic!("expected building type"),
    };
    let cameo0 = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    tap_ui(&mut gc, cameo0, 2_440);
    steps(&mut gc, 5, |c| {
        glasnost_sim::econ::sidebar::icon_state(session(c).play.world(), me, first_type).is_some()
    });
    let _ = gc.frame();
    let more = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleMore))
        .unwrap();
    tap_ui(&mut gc, more, 2_500);
    // Start a REAL finger press on active Cameo 0 and advance clock by +280 ms (62%)!
    let cameo0 = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    let p_cameo0 = gc.ui_scale().rect(cameo0).centre();
    gc.touch(Phase::Start, 1, p_cameo0, 2_540, Modifiers::default());
    gc.update(2_820);
    assert!(
        session(&gc).compact.hold_progress.is_some(),
        "real finger hold must drive live hold_progress bar"
    );
    shoot(&mut gc, "portrait-game-drawer-more.png");
    gc.touch(Phase::Cancel, 1, p_cameo0, 2_840, Modifiers::default());
    let _ = gc.frame();
    session_mut(&mut gc).play.clear_selection();

    // Active building placement preview on real terrain (green footprint + banner + Place/Cancel!).
    steps(&mut gc, 500, |c| {
        glasnost_sim::econ::sidebar::icon_state(session(c).play.world(), me, first_type)
            .is_some_and(|s| s.ready)
    });
    let _ = gc.frame();
    let cameo0 = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Cameo(0))
        .unwrap();
    tap_ui(&mut gc, cameo0, 3_000);
    let base_cell = session(&gc).play.world().obj(bld).unwrap().pos.cell();
    if let Some(valid) = (-8..=8)
        .flat_map(|dy| {
            (-8..=8).map(move |dx| glasnost_map::CellXY::new(base_cell.x + dx, base_cell.y + dy))
        })
        .find(|&cell| session(&gc).play.preview(cell).is_some_and(|(_, ok)| ok))
    {
        let v = session(&gc).view();
        let (tx, ty) = glasnost_render::projection::cell_top(valid.x, valid.y);
        tap(
            &mut gc,
            Point::new(tx - v.origin.0, ty + 15 - v.origin.1),
            3_100,
        );
    }
    shoot(&mut gc, "portrait-game-placement.png");
    let cancel = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::Cancel))
        .unwrap();
    tap_ui(&mut gc, cancel, 3_200);

    // Portrait safe-area shot (iPhone Dynamic Island 44px top + 28px home bar bottom).
    gc.set_insets(
        SafeArea {
            top: 44,
            right: 0,
            bottom: 28,
            left: 0,
        },
        0,
    );
    let _ = gc.frame();
    shoot(&mut gc, "portrait-safe-area.png");
    gc.set_insets(SafeArea::ZERO, 0);

    // Pause menu (skirmish mode shows Speed, Resume, Settings, Surrender, Leave game)
    session_mut(&mut gc).network = false;
    let opts = session(&gc)
        .hud_targets()
        .rect_of(&HudHit::Options)
        .unwrap();
    tap_ui(&mut gc, opts, 3_400);
    shoot(&mut gc, "portrait-pause.png");

    // End screen
    gc.shell.screen = Screen::End(End {
        ticks: 5400,
        draw: false,
        units: 3600,
        rows: vec![
            EndRow {
                name: "Commander".into(),
                local: true,
                won: true,
                built: 42,
                kills: 19,
                losses: 7,
                score: 14500,
            },
            EndRow {
                name: "AI 1".into(),
                local: false,
                won: false,
                built: 31,
                kills: 7,
                losses: 19,
                score: 6200,
            },
        ],
        campaign: None,
    });
    let _ = gc.frame();
    all_in_bounds(&gc.end_targets, gc.ui_size(), "portrait-end");
    shoot(&mut gc, "portrait-end.png");

    // 3. Mobile Watch Mode (portrait 4p + portrait 8p scrolled + landscape, on real terrain!)
    let mut pw = phone_client((1179, 2556), 3.0);
    pw.cpu_map = true;
    start_watch_game(&mut pw);
    paint_synthetic_terrain(session_mut(&mut pw));
    session_mut(&mut pw).compact.drawer_open = true;
    session_mut(&mut pw).compact.radar_open = true;
    let _ = pw.frame();
    shoot(&mut pw, "portrait-watch.png");

    let mut pw8 = phone_client((1179, 2556), 3.0);
    pw8.cpu_map = true;
    start_watch_game_with(&mut pw8, 8);
    paint_synthetic_terrain(session_mut(&mut pw8));
    session_mut(&mut pw8).compact.drawer_open = true;
    let _ = pw8.frame();
    let wvp = pw8
        .ui_scale()
        .rect(session(&pw8).watch_scroll_metrics.viewport);
    drag(
        &mut pw8,
        Point::new(wvp.centre().x, wvp.bottom() - 20),
        Point::new(wvp.centre().x, wvp.y + 20),
        400,
    );
    drag(
        &mut pw8,
        Point::new(wvp.centre().x, wvp.bottom() - 20),
        Point::new(wvp.centre().x, wvp.y + 20),
        700,
    );
    shoot(&mut pw8, "portrait-watch-8p.png");

    let mut lw = phone_client((2556, 1179), 3.0);
    lw.cpu_map = true;
    start_watch_game(&mut lw);
    paint_synthetic_terrain(session_mut(&mut lw));
    session_mut(&mut lw).compact.radar_open = true;
    let _ = lw.frame();
    shoot(&mut lw, "landscape-watch.png");

    // 4. Landscape phone game HUD (open, collapsed, and with 48px notch safe areas, on real terrain!).
    let mut lc = phone_client((2556, 1179), 3.0);
    lc.cpu_map = true;
    start_mobile_game(&mut lc, 100);
    deploy_base(&mut lc);
    enable_radar(&mut lc);
    paint_synthetic_terrain(session_mut(&mut lc));
    session_mut(&mut lc).network = true;
    let _ = lc.frame();
    shoot(&mut lc, "landscape-game-open.png");

    lc.set_insets(
        SafeArea {
            top: 0,
            right: 48,
            bottom: 18,
            left: 48,
        },
        0,
    );
    let _ = lc.frame();
    shoot(&mut lc, "landscape-safe-area.png");
    lc.set_insets(SafeArea::ZERO, 0);
    let _ = lc.frame();

    let toggle = session(&lc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleDrawer))
        .unwrap();
    tap_ui(&mut lc, toggle, 400);
    let rbtn = session(&lc)
        .hud_targets()
        .rect_of(&HudHit::Touch(TouchAction::ToggleRadar))
        .unwrap();
    tap_ui(&mut lc, rbtn, 500);
    shoot(&mut lc, "landscape-game-collapsed.png");
}
