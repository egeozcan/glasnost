//! Local lane for the M8 A4 round 6 rendering notes (never in CI): with
//! `GLASNOST_GAME_DIR` set, starts a skirmish through the windowless client
//! and plays note 38 (ore near the ore mines, grown in play) and note 39
//! (the walking vehicles' walk frames while they move). Each screen drawn
//! on the CPU goes to `local-lane/m8/a4-r6/render/` (git-ignored;
//! `GLASNOST_LANE_OUT` moves it). Types are chosen by their fields, never
//! by name; it prints counts, cells, ticks and booleans only.
//!
//! Run with `cargo test --release -p glasnost-app --test r6_render_lane --
//! --ignored --nocapture`. `GLASNOST_UI_MAP=n` picks the n-th offered map
//! (default 0).

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;
use std::rc::Rc;

use glasnost_app::game::client::{Client, Key, run_job};
use glasnost_app::game::play::Button;
use glasnost_app::mapview::png;
use glasnost_map::CellXY;
use glasnost_map::terrain::land;
use glasnost_sim::econ::{minimap, resource};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::world::{ObjectId, Target, World};
use glasnost_ui::geom::{Point, Rect};
use glasnost_ui::menu::MenuHit;
use glasnost_ui::setup::SetupHit;
use glasnost_ui::shell::Screen;
use glasnost_vfs::source::{FileSource, Unopened};
use glasnost_vfs::{ByteSource, MountOptions, PickedFile};

fn files(dir: &std::path::Path) -> Vec<PickedFile> {
    let ext = MountOptions::default().archive_extensions;
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        let x = name
            .rsplit_once('.')
            .map(|(_, x)| x.to_ascii_lowercase())
            .unwrap_or_default();
        let source: Rc<dyn ByteSource> = if ext.contains(&x) {
            match FileSource::open(&e.path()) {
                Ok(f) => Rc::new(f),
                Err(_) => continue,
            }
        } else {
            Rc::new(Unopened(meta.len()))
        };
        out.push(PickedFile { path: name, source });
    }
    out
}

fn env_num(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn run_jobs(c: &mut Client) {
    while let Some(job) = c.job.take() {
        let done = pollster::block_on(run_job(job));
        c.done(done);
    }
}

fn click(c: &mut Client, r: Rect) {
    let _ = c.frame();
    let p = Point::new(r.x + r.w / 2, r.y + r.h / 2);
    c.pointer_moved(p);
    c.pointer_down(Button::Left, p);
    c.pointer_up(Button::Left, p, Default::default());
}

struct Shots {
    dir: std::path::PathBuf,
}

impl Shots {
    fn save(&self, c: &mut Client, name: &str) {
        let rgba = c.frame_rgba();
        let (w, h) = c.size;
        let path = self.dir.join(format!("{name}.png"));
        std::fs::write(&path, png::png(w as u32, h as u32, &rgba)).unwrap();
        println!("wrote {name}.png");
    }

    /// Writes `name-zoom.png`: the `cw` × `ch` pixels around `at`,
    /// enlarged `k` times.
    fn zoom(&self, c: &mut Client, name: &str, at: Point, (cw, ch, k): (i32, i32, i32)) {
        let rgba = c.frame_rgba();
        let (w, h) = c.size;
        let (x0, y0) = (
            (at.x - cw / 2).clamp(0, w - cw),
            (at.y - ch / 2).clamp(0, h - ch),
        );
        let mut out = Vec::with_capacity((cw * ch * k * k * 4) as usize);
        for y in 0..ch * k {
            for x in 0..cw * k {
                let i = (((y0 + y / k) * w + x0 + x / k) * 4) as usize;
                out.extend_from_slice(&rgba[i..i + 4]);
            }
        }
        let path = self.dir.join(format!("{name}-zoom.png"));
        std::fs::write(&path, png::png((cw * k) as u32, (ch * k) as u32, &out)).unwrap();
        println!("wrote {name}-zoom.png");
    }
}

fn ticks(c: &mut Client, clock: &mut i64, n: usize) {
    for _ in 0..n {
        *clock += 1000;
        c.update(*clock);
        if c.shell.screen != Screen::Game {
            break;
        }
    }
}

/// Starts a skirmish from the menu on a window of `size`, every player
/// house allied (lobby team 1) so the game plays on undisturbed.
fn start(size: (i32, i32)) -> Option<(Client, Shots)> {
    let dir = std::env::var_os("GLASNOST_GAME_DIR")?;
    let out = png::lane_out("m8/a4-r6/render");
    std::fs::create_dir_all(&out).unwrap();
    let mut c = Client::new();
    c.resize(size);
    c.mount(files(std::path::Path::new(&dir)));
    run_jobs(&mut c);
    let maps = c.install.as_ref().expect("the install reads").maps.len();
    let map = env_num("GLASNOST_UI_MAP", 0).min(maps - 1);
    let _ = c.frame();
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    for _ in 0..map {
        let _ = c.frame();
        let r = c.setup_targets.rect_of(&SetupHit::Map(1)).unwrap();
        click(&mut c, r);
    }
    for slot in 0..2 {
        let _ = c.frame();
        // spec: S-0412 claim 15 (no team, then teams 1 … 4: one step gives team 1)
        let r = c.setup_targets.rect_of(&SetupHit::Team(slot, 1)).unwrap();
        click(&mut c, r);
    }
    let _ = c.frame();
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    c.next_seed = 12345;
    click(&mut c, r);
    run_jobs(&mut c);
    assert_eq!(
        c.shell.screen,
        Screen::Game,
        "the game starts: {}",
        c.status
    );
    Some((c, Shots { dir: out }))
}

/// Centres the view on `cell`.
fn look_at(c: &mut Client, cell: CellXY) {
    let s = c.session.as_mut().unwrap();
    let (x, y) = glasnost_render::projection::cell_centre(cell.x, cell.y);
    s.set_centre(glasnost_render::projection::project_lifted(x, y, 0));
}

/// The screen point of the centre of `cell` (level 0), after a frame.
fn screen_of(c: &mut Client, cell: CellXY) -> Option<Point> {
    let _ = c.frame();
    let s = c.session.as_mut().unwrap();
    let m = s.map_rect();
    for y in (m.y..m.y + m.h).step_by(2) {
        for x in (m.x..m.x + m.w).step_by(2) {
            if s.under(Point::new(x, y)).0 == cell {
                return Some(Point::new(x, y + 8));
            }
        }
    }
    None
}

/// The mean screen point of the pixels that hit object `obj`.
fn centre_of(c: &mut Client, obj: ObjectId) -> Option<Point> {
    let _ = c.frame();
    let s = c.session.as_mut().unwrap();
    let m = s.map_rect();
    let (mut sx, mut sy, mut n) = (0i64, 0i64, 0i64);
    for y in (m.y..m.y + m.h).step_by(2) {
        for x in (m.x..m.x + m.w).step_by(2) {
            if s.under(Point::new(x, y)).1 == Some(obj) {
                (sx, sy, n) = (sx + i64::from(x), sy + i64::from(y), n + 1);
            }
        }
    }
    (n > 0).then(|| Point::new((sx / n) as i32, (sy / n) as i32))
}

/// The local base unit, deployed where it stands; returns its cell.
fn deploy(c: &mut Client, clock: &mut i64) -> CellXY {
    ticks(c, clock, 5);
    let s = c.session.as_mut().unwrap();
    let local = s.play.me();
    let mcv = s
        .play
        .world()
        .objects
        .values()
        .find(|o| o.owner == Some(local) && o.kind == Kind::Vehicle && o.on_map)
        .map(|o| (o.id, o.pos.cell()))
        .expect("a base unit");
    s.play.select_box(&[mcv.0], false);
    c.key(Key::Char('d'), true);
    c.key(Key::Char('d'), false);
    ticks(c, clock, 200);
    mcv.1
}

fn world(c: &Client) -> &World {
    c.session.as_ref().unwrap().play.world()
}

/// The ore mines on the map (S-0401 claim 15), by cell.
fn mine_cells(w: &World) -> Vec<CellXY> {
    let r = w.rules();
    w.objects
        .values()
        .filter(|o| o.kind == Kind::Terrain && o.on_map)
        .filter(|o| {
            r.terrain
                .get(o.type_index as usize)
                .is_some_and(|t| t.spawns_resources)
        })
        .map(|o| o.pos.cell())
        .collect()
}

/// The resource cells within `r` of `at`: stage histogram, and how many
/// hold a terrain object.
fn ore_round(w: &World, at: CellXY, r: i32) -> (BTreeMap<u8, usize>, usize) {
    let mut stages = BTreeMap::new();
    let mut n = 0;
    for dy in -r..=r {
        for dx in -r..=r {
            let c = CellXY::new(at.x + dx, at.y + dy);
            if let Some((_, d)) = resource::resource_at(w, c) {
                *stages.entry(d).or_default() += 1;
                n += 1;
            }
        }
    }
    (stages, n)
}

/// How many screen pixels the overlay of `cell` shows: the frame drawn
/// with the cell's overlay and without it (one tick each), compared in
/// a box round the cell.
fn shown_pixels(c: &mut Client, clock: &mut i64, cell: CellXY) -> usize {
    let Some(s) = screen_of(c, cell) else {
        return 0;
    };
    let with = c.frame_rgba();
    let kept = {
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        let x = w.cells.grid.get_mut(cell).unwrap();
        let kept = (x.overlay, x.overlay_data);
        x.overlay = glasnost_map::NO_OVERLAY;
        x.overlay_data = 0;
        kept
    };
    ticks(c, clock, 1);
    let without = c.frame_rgba();
    {
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        let x = w.cells.grid.get_mut(cell).unwrap();
        (x.overlay, x.overlay_data) = kept;
    }
    ticks(c, clock, 1);
    let (fw, fh) = c.size;
    let mut n = 0;
    for y in s.y - 60..s.y + 20 {
        for x in s.x - 40..s.x + 40 {
            if x < 0 || y < 0 || x >= fw || y >= fh {
                continue;
            }
            let k = ((y * fw + x) * 4) as usize;
            if with[k..k + 3] != without[k..k + 3] {
                n += 1;
            }
        }
    }
    n
}

/// Note 38: the ore round an ore mine. The resource within 3 cells of the
/// first mine near the local base is taken away, then the mine and the
/// field spread grow it back in play; pictures before, at the start and
/// as it grows, and of a 3-row strip of cells each set to one stage in
/// play (stages 0 to 11), beside the map's own field.
#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn note_38_ore_near_mines() {
    let Some((mut c, shots)) = start((1280, 800)) else {
        eprintln!("GLASNOST_GAME_DIR not set: skipped");
        return;
    };
    let mut clock = 0;
    let home = deploy(&mut c, &mut clock);
    let w = world(&c);
    let mines = mine_cells(w);
    let Some(&mine) = mines
        .iter()
        .min_by_key(|m| (m.x - home.x).abs().max((m.y - home.y).abs()))
    else {
        println!("no ore mine on the map");
        return;
    };
    println!(
        "ore mines {}, the nearest at {:?} (base at {:?}); tiberium runs {:?}",
        mines.len(),
        mine,
        home,
        w.rules()
            .econ
            .resource
            .tiberiums
            .iter()
            .map(|t| t.run)
            .collect::<Vec<_>>()
    );
    let (st, n) = ore_round(w, mine, 4);
    println!("start: resource cells within 4 of the mine {n}, stages {st:?}");
    look_at(&mut c, mine);
    let p = screen_of(&mut c, mine).unwrap_or(Point::new(640, 400));
    shots.save(&mut c, "n38-0-start");
    shots.zoom(&mut c, "n38-0-start", p, (300, 200, 3));

    // The map's own resource cells somewhere in sight, by stage.
    let w = world(&c);
    let mut all: BTreeMap<u8, usize> = BTreeMap::new();
    for (cell, _) in w.cells.grid.iter() {
        if let Some((_, d)) = resource::resource_at(w, cell) {
            *all.entry(d).or_default() += 1;
        }
    }
    println!("map resource cells by stage {all:?}");
    let mut stored: BTreeMap<u8, usize> = BTreeMap::new();
    let mut residues: BTreeMap<i32, usize> = BTreeMap::new();
    for (cell, x) in w.cells.grid.iter() {
        if let Some((0, _)) = resource::resource_at(w, cell) {
            *stored.entry(x.overlay).or_default() += 1;
            *residues.entry((cell.x * cell.y) % 12).or_default() += 1;
        }
    }
    println!("first tiberium's cells: stored overlay types {stored:?}; (x·y) mod 12 {residues:?}");

    // The first tiberium's run of bodies: each body sprite's frame count
    // and its frames' opaque pixel counts.
    {
        let s = c.session.as_ref().unwrap();
        // The overlay types play can put in a cell besides resource (walls,
        // crates): how many have their sprite read.
        let loaded = |idx: usize| {
            s.loaded
                .import
                .arts
                .get(&(glasnost_convert::kinds::Kind::Overlays, idx))
                .and_then(|a| a.sprite.as_deref())
                .is_some_and(|n| s.loaded.assets.get(n).is_some())
        };
        let ov = &w.rules().overlays;
        for (what, pick) in [
            (
                "wall",
                &(|o: &glasnost_sim::rules::OverlayRules| o.wall) as &dyn Fn(_) -> bool,
            ),
            ("crate", &|o: &glasnost_sim::rules::OverlayRules| o.crate_),
            ("tiberium", &|o: &glasnost_sim::rules::OverlayRules| {
                o.tiberium
            }),
        ] {
            let all: Vec<usize> = (0..ov.len()).filter(|&i| pick(&ov[i])).collect();
            println!(
                "{what} overlay types {}, sprite read {}",
                all.len(),
                all.iter().filter(|&&i| loaded(i)).count()
            );
        }
        let run = w.rules().econ.resource.tiberiums[0].run;
        if let Some([p, f, _]) = run {
            for idx in p..p + f {
                let sprite = s
                    .loaded
                    .import
                    .arts
                    .get(&(glasnost_convert::kinds::Kind::Overlays, idx as usize))
                    .and_then(|a| a.sprite.clone());
                let bytes = sprite.as_deref().and_then(|n| s.loaded.assets.get(n));
                let Some(shp) = bytes.and_then(|b| glasnost_fmt::shp::Shp::parse(b).ok()) else {
                    println!(
                        "  body {idx}: no sprite (art entry {}, sprite named {}, file read {})",
                        s.loaded
                            .import
                            .arts
                            .contains_key(&(glasnost_convert::kinds::Kind::Overlays, idx as usize)),
                        sprite.is_some(),
                        bytes.is_some()
                    );
                    continue;
                };
                let counts: Vec<usize> = (0..shp.frames.len())
                    .map(|i| {
                        shp.decode_frame(i)
                            .map_or(0, |im| im.pixels().iter().filter(|&&x| x != 0).count())
                    })
                    .collect();
                println!(
                    "  body {idx}: frames {} opaque {counts:?}",
                    shp.frames.len()
                );
            }
        }
    }

    // The same cells drawn by the live overlay path: every resource cell
    // within 8 of the mine loses its overlay for a tick and gets the very
    // same overlay and data back, so it is drawn again from the game's
    // cells instead of the cell pass.
    {
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        let mut kept = Vec::new();
        for dy in -8..=8 {
            for dx in -8..=8 {
                let cc = CellXY::new(mine.x + dx, mine.y + dy);
                if resource::resource_at(w, cc).is_some()
                    && let Some(cell) = w.cells.grid.get_mut(cc)
                {
                    kept.push((cc, cell.overlay, cell.overlay_data));
                    cell.overlay = glasnost_map::NO_OVERLAY;
                    cell.overlay_data = 0;
                }
            }
        }
        println!("redrawn resource cells {}", kept.len());
        ticks(&mut c, &mut clock, 1);
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        for (cc, o, d) in kept {
            if let Some(cell) = w.cells.grid.get_mut(cc) {
                cell.overlay = o;
                cell.overlay_data = d;
            }
        }
        ticks(&mut c, &mut clock, 1);
        look_at(&mut c, mine);
        shots.zoom(&mut c, "n38-0-redrawn", p, (300, 200, 3));
    }

    // Clear 3 cells round the mine.
    {
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        for dy in -3..=3 {
            for dx in -3..=3 {
                resource::take_all(w, CellXY::new(mine.x + dx, mine.y + dy));
            }
        }
    }
    ticks(&mut c, &mut clock, 2);
    shots.zoom(&mut c, "n38-1-cleared", p, (300, 200, 3));

    // Watch it grow back.
    let watch = env_num("GLASNOST_UI_TICKS", 6000);
    let mut done = 0;
    while done < watch {
        ticks(&mut c, &mut clock, 1500);
        done += 1500;
        let (st, n) = ore_round(world(&c), mine, 3);
        println!("tick +{done}: resource cells within 3 of the mine {n}, stages {st:?}");
        look_at(&mut c, mine);
        shots.zoom(&mut c, &format!("n38-2-grown-{done}"), p, (300, 200, 3));
    }
    // Each grown cell: its overlay, stage, slope, whether a terrain object
    // stands there, and how many pixels its overlay shows on screen.
    look_at(&mut c, mine);
    let mut grown = Vec::new();
    {
        let w = world(&c);
        for dy in -3..=3 {
            for dx in -3..=3 {
                let cc = CellXY::new(mine.x + dx, mine.y + dy);
                if let (Some(cell), Some((t, d))) = (w.cells.cell(cc), resource::resource_at(w, cc))
                {
                    let obj = w
                        .objects
                        .values()
                        .any(|o| o.on_map && o.kind == Kind::Terrain && o.pos.cell() == cc);
                    grown.push((dx, dy, cc, cell.overlay, d, t, cell.slope, obj));
                }
            }
        }
    }
    for (dx, dy, cc, o, d, t, slope, obj) in grown {
        let shown = shown_pixels(&mut c, &mut clock, cc);
        println!(
            "  cell ({dx}, {dy}): overlay {o} stage {d} tiberium {t} slope {slope} terrain object {obj} pixels shown {shown}"
        );
    }

    // A strip of cells at each stage, set in play (live overlay path):
    // 12 clear flat cells in a screen row ((x + i, y − i)) near the mine,
    // none of them or their neighbours under the shroud; each cell's shown
    // pixels are counted.
    let local = c.session.as_ref().unwrap().play.me();
    let strip = {
        let w = world(&c);
        let open = |cc: CellXY| {
            w.cells.cell(cc).is_some_and(|x| {
                x.slope == 0
                    && x.overlay == glasnost_map::NO_OVERLAY
                    && [land::CLEAR, land::ROUGH].contains(&x.land)
            }) && w.objects.values().all(|o| !o.on_map || o.pos.cell() != cc)
                && (-1..=1).all(|ny| {
                    (-1..=1).all(|nx| {
                        !minimap::cell_shrouded(w, local, CellXY::new(cc.x + nx, cc.y + ny))
                    })
                })
        };
        let mut found = None;
        'f: for r in 2i32..24 {
            for dy in -r..=r {
                for dx in -r..=r {
                    let at = CellXY::new(mine.x + dx, mine.y + dy);
                    if (0..12).all(|i| open(CellXY::new(at.x + i, at.y - i))) {
                        found = Some(at);
                        break 'f;
                    }
                }
            }
        }
        found
    };
    println!("stage strip at {strip:?}");
    if let Some(at) = strip {
        let mid = CellXY::new(at.x + 6, at.y - 6);
        look_at(&mut c, mid);
        let p = screen_of(&mut c, mid).unwrap_or(Point::new(640, 400));
        shots.zoom(&mut c, "n38-3-strip-before", p, (400, 200, 3));
        {
            let w = &mut c.session.as_mut().unwrap().play.game.world;
            for i in 0..12u8 {
                let cc = CellXY::new(at.x + i32::from(i), at.y - i32::from(i));
                resource::add_resource_cell(w, cc, 0, i);
            }
        }
        ticks(&mut c, &mut clock, 1);
        look_at(&mut c, mid);
        for i in 0..12 {
            let cc = CellXY::new(at.x + i, at.y - i);
            let (o, d) = {
                let w = world(&c);
                (
                    w.cells.cell(cc).map(|x| x.overlay),
                    resource::resource_at(w, cc).map(|x| x.1),
                )
            };
            let shown = shown_pixels(&mut c, &mut clock, cc);
            println!("  strip cell {i}: overlay {o:?} stage {d:?} pixels shown {shown}");
        }
        // The live overlay items (after the cell pass): how many view pixels
        // they change as composed, and as composed without the depth test.
        {
            use glasnost_render::compose::{ComposeQuirks, DepthTest};
            use glasnost_render::scene::Group;
            let s = c.session.as_ref().unwrap();
            let view = s.view();
            let compose = |sc: &glasnost_render::scene::Scene| {
                sc.compose_lit(
                    &view,
                    s.filter(),
                    &ComposeQuirks::default(),
                    Some(s.light_alpha()),
                )
                .to_rgba()
            };
            let full = s.scene().clone();
            let is_live = |n: usize, it: &glasnost_render::scene::Item| {
                n >= full.cell_pass_len && it.group == Group::Overlays
            };
            let mut none = full.clone();
            none.items = full
                .items
                .iter()
                .enumerate()
                .filter(|(n, it)| !is_live(*n, it))
                .map(|(_, it)| *it)
                .collect();
            let mut free = full.clone();
            for (n, it) in free.items.iter_mut().enumerate() {
                if n >= full.cell_pass_len && it.group == Group::Overlays {
                    it.test = DepthTest::Ignore;
                }
            }
            println!("view origin {:?} size {:?}", view.origin, view.size);
            for (n, it) in full.items.iter().enumerate() {
                if is_live(n, it) {
                    let img = &full.images[it.image as usize];
                    let opaque = img.pixels().iter().filter(|&&p| p != 0).count();
                    println!(
                        "  live item image {} at ({}, {}) size {}x{} opaque {opaque}",
                        it.image,
                        it.x,
                        it.y,
                        img.width(),
                        img.height()
                    );
                }
            }
            let (a, b, f) = (compose(&full), compose(&none), compose(&free));
            let diff =
                |x: &[u8], y: &[u8]| x.chunks(4).zip(y.chunks(4)).filter(|(p, q)| p != q).count();
            println!(
                "live overlay items {}: pixels they change {}, without the depth test {}",
                full.items
                    .iter()
                    .enumerate()
                    .filter(|(n, it)| is_live(*n, it))
                    .count(),
                diff(&a, &b),
                diff(&f, &b)
            );
        }
        shots.save(&mut c, "n38-3-strip");
        shots.zoom(&mut c, "n38-3-strip", p, (400, 200, 3));
    }
}

/// A straight, unoccupied drive on the surface this vehicle uses. A ship
/// placed next to the player's yard can animate at rest for the entire
/// test without ever exercising its movement frames.
fn motion_start(w: &World, near: CellXY, u: &glasnost_sim::rules::UnitRules) -> Option<CellXY> {
    use glasnost_sim::{naval, passability, world::Layer};
    // spec: S-0209 claim 1, S-0211 claims 10 and 12.
    let clear = |c| {
        w.cells.usable(c)
            && w.cells.list(c, Layer::Ground).is_empty()
            && w.cells.occ(c, Layer::Ground).is_some_and(|x| x.empty())
            && (!naval::water_only(u) || w.cells.cell(c).is_some_and(|x| x.land == land::WATER))
            && passability::enterable_by_class(w.rules(), w, c, u.class, u.zone, false)
            && passability::restricted_allows(w, c, u.restricted_to, false)
    };
    w.cells
        .grid
        .iter()
        .map(|(c, _)| c)
        .filter(|c| (0..=8).all(|dx| clear(CellXY::new(c.x + dx, c.y))))
        .min_by_key(|c| ((c.x - near.x).pow(2) + (c.y - near.y).pow(2), c.y, c.x))
}

/// Note 39. Order each sprite vehicle and each vehicle with a multi-frame
/// voxel body to drive eight cells. Compare images while it moves.
#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn note_39_walking_vehicles() {
    let Some((mut c, shots)) = start((1280, 800)) else {
        eprintln!("GLASNOST_GAME_DIR not set: skipped");
        return;
    };
    let mut clock = 0;
    let home = deploy(&mut c, &mut clock);
    let local = c.session.as_ref().unwrap().play.me();
    let w = &mut c.session.as_mut().unwrap().play.game.world;
    glasnost_sim::econ::shroud::defeat_reveal(w, local);
    let r = w.rules_arc();
    // spec: S-0102 claim 22, S-0105 claim 16. Sprite vehicles use the
    // walk counter even with the default WalkFrames. For voxel bodies
    // check the motion file loaded by this scene, independent of weapons.
    let mut picked = Vec::new();
    let loaded = &c.session.as_ref().unwrap().loaded;
    let kind = glasnost_convert::kinds::Kind::Vehicles;
    let registry = &loaded.import.outcome.registries[&kind];
    for (i, v) in r.vehicles.iter().enumerate() {
        let Some(art) = registry
            .iter()
            .position(|t| glasnost_ini::value::type_name_eq(&t.name, v.name.as_bytes()))
            .and_then(|index| loaded.import.arts.get(&(kind, index)))
        else {
            continue;
        };
        let animated = if let Some(body) = art.voxels.get("body") {
            loaded
                .assets
                .get(&glasnost_app::mapview::build::hva_name(body))
                .and_then(|bytes| glasnost_fmt::hva::Hva::parse(bytes).ok())
                .is_some_and(|motion| motion.frames() > 1)
        } else {
            art.sprite
                .as_ref()
                .is_some_and(|file| loaded.assets.get(file).is_some())
        };
        if animated {
            println!(
                "vehicle type {i}, sprite {}, locomotor {:?}",
                art.sprite.is_some(),
                v.locomotor
            );
            picked.push(i);
        }
    }
    let mut tested = 0;
    for ti in picked {
        let Some(at) = motion_start(world(&c), home, &r.vehicles[ti]) else {
            println!("type {ti} skipped, no clear route on this map");
            continue;
        };
        let id = {
            let w = &mut c.session.as_mut().unwrap().play.game.world;
            glasnost_sim::testkit::spawn(w, Kind::Vehicle, &r.vehicles[ti].name, local.0, at, 0)
        };
        let dest = CellXY::new(at.x + 8, at.y);
        let n =
            c.session
                .as_mut()
                .unwrap()
                .play
                .issue(vec![glasnost_sim::orders::Order::Behaviour {
                    actor: id,
                    behaviour: Behaviour::Move,
                    attack_move: false,
                    target: None,
                    dest: Some(Target::Cell(dest)),
                }]);
        println!("type {ti}: move orders taken {n}");
        // Count actual movement even when the unit cannot be picked
        // under the cursor. Only the zoom captures need that hit test.
        let code = glasnost_app::mapview::live::sim_code(id);
        let mut images = std::collections::BTreeSet::new();
        let mut changes = 0;
        let mut last: Option<Vec<u32>> = None;
        let mut moved = 0;
        for t in 0..40 {
            let Some(o) = world(&c).obj(id) else { break };
            let (px, py) = (o.pos.x, o.pos.y);
            ticks(&mut c, &mut clock, 1);
            let Some(o) = world(&c).obj(id) else { break };
            let moving = (o.pos.x, o.pos.y) != (px, py);
            let cell = o.pos.cell();
            look_at(&mut c, cell);
            let focus = if t % 4 == 0 {
                centre_of(&mut c, id)
            } else {
                let _ = c.frame();
                None
            };
            let drawn: Vec<u32> = c
                .session
                .as_ref()
                .unwrap()
                .scene()
                .items
                .iter()
                .filter(|it| {
                    it.object == Some(code) && it.group == glasnost_render::scene::Group::Vehicles
                })
                .map(|it| it.image)
                .collect();
            if moving {
                moved += 1;
                assert!(!drawn.is_empty(), "the moving vehicle disappeared");
                images.extend(drawn.iter().copied());
                if last.as_ref().is_some_and(|l| *l != drawn) {
                    changes += 1;
                }
                last = Some(drawn);
            }
            if let Some(p) = focus {
                shots.zoom(&mut c, &format!("n39-{ti}-t{t:02}"), p, (80, 80, 4));
            }
        }
        let o = world(&c).obj(id);
        println!(
            "type {ti}: ticks moving {moved} of 40, body image changes {changes}, distinct body images {}, cells driven {:?}",
            images.len(),
            o.map(|o| (o.pos.cell().x - at.x, o.pos.cell().y - at.y))
        );
        assert!(moved > 0, "the vehicle never moved on its clear route");
        assert!(
            images.len() > 1 && changes > 0,
            "the vehicle body stayed frozen"
        );
        tested += 1;
    }
    assert!(tested > 0, "no animated vehicle on a clear route");
}

/// Render batch R27 (#476, S-0110 claim 11): the building types whose
/// light-glow image the install holds, and the glow each glow-casting
/// building in play places. Up to three such types are placed near the
/// base; every glow-casting building on the map then has one glow, and a
/// view on one of them is lit by it. Prints counts and booleans only.
#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn r27_glow_casting_buildings() {
    let Some((mut c, _shots)) = start((1280, 800)) else {
        eprintln!("GLASNOST_GAME_DIR not set: skipped");
        return;
    };
    let mut clock = 0;
    let home = deploy(&mut c, &mut clock);
    let local = c.session.as_ref().unwrap().play.me();
    let casting: Vec<u32> = {
        let s = c.session.as_ref().unwrap();
        let glows = s.loaded.live.as_ref().unwrap().light_glows();
        (0..s.play.world().rules().buildings.len() as u32)
            .filter(|&i| glows.casts(i))
            .collect()
    };
    println!("building types casting a glow: {}", casting.len());
    {
        // Where a type's light-glow image can be lost: the import names
        // none, the file is not read, or it does not decode.
        let s = c.session.as_ref().unwrap();
        let named: Vec<&Vec<u8>> = s
            .loaded
            .import
            .arts
            .iter()
            .filter(|((k, _), _)| *k == glasnost_convert::kinds::Kind::Buildings)
            .filter_map(|(_, a)| a.translucent.as_ref())
            .collect();
        let read: Vec<&[u8]> = named
            .iter()
            .filter_map(|n| s.loaded.assets.get(n))
            .collect();
        let decoded = read
            .iter()
            .filter(|b| glasnost_fmt::shp::Shp::parse(b).is_ok())
            .count();
        // S-0007 Import mapping (AlphaImage, the type's rules section)
        let values: Vec<Vec<u8>> = s
            .loaded
            .import
            .outcome
            .registries
            .get(&glasnost_convert::kinds::Kind::Buildings)
            .map_or_else(Vec::new, |r| {
                r.iter()
                    .filter_map(|t| {
                        t.keys
                            .get(&b"AlphaImage"[..])
                            .and_then(|k| k.value.clone())
                            .filter(|v| !v.is_empty())
                    })
                    .collect()
            });
        let keyed = values.len();
        let plain = values
            .iter()
            .filter(|v| v.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_'))
            .count();
        let vfs = c.vfs.as_ref().unwrap();
        let resolves = values
            .iter()
            .filter(|v| {
                let mut f = v.to_vec();
                f.extend_from_slice(b".shp");
                vfs.resolve_bytes(&f).is_some()
                    || vfs.resolve_bytes(&f.to_ascii_uppercase()).is_some()
            })
            .count();
        println!(
            "translucent-sprite names: {keyed}, plain letters and digits only: {plain}, whose .shp the client's file system resolves: {resolves}"
        );
        println!(
            "building types setting a translucent-sprite name: {keyed}; arts holding one whose file exists: {}, read: {}, decoded: {decoded}",
            named.len(),
            read.len()
        );
    }
    let mut placed = Vec::new();
    for (k, &ti) in casting.iter().enumerate().take(3) {
        let at = CellXY::new(home.x + 6 + 5 * k as i32, home.y + 6);
        let w = &mut c.session.as_mut().unwrap().play.game.world;
        let name = w.rules().buildings[ti as usize].name.clone();
        placed.push(glasnost_sim::testkit::spawn(
            w,
            Kind::Building,
            &name,
            local.0,
            at,
            0,
        ));
    }
    ticks(&mut c, &mut clock, 2);
    let s = c.session.as_mut().unwrap();
    let glows = s.loaded.live.as_ref().unwrap().light_glows();
    let w = s.play.world();
    let on_map = w
        .objects
        .values()
        .filter(|o| o.on_map && o.kind == Kind::Building && glows.casts(o.type_index))
        .count();
    println!(
        "glow-casting buildings on the map: {on_map}, glows placed: {}",
        glows.placed().len()
    );
    assert_eq!(
        glows.placed().len(),
        on_map,
        "one glow per glow-casting building"
    );
    if let Some(&id) = placed.first() {
        let p = w.obj(id).unwrap().pos;
        let at = glasnost_render::projection::project_lifted(p.x, p.y, 0);
        s.set_centre(at);
        let shown = s.light_glows().len();
        let lit = s.light_alpha();
        let bare = glasnost_app::mapview::cover::alpha_of(
            glasnost_app::mapview::cover::Light {
                covers: &s.shroud_covers(),
                glows: &[],
            },
            &s.view(),
            &s.loaded.covers,
            &Default::default(),
        );
        let changed = lit.iter().zip(&bare).filter(|(a, b)| a != b).count();
        println!("glows meeting the view: {shown}, pixels the glows change: {changed}");
        assert!(shown > 0, "the placed building's glow meets the view");
    }
}

/// Every file under `dir`, at any depth, as (path from `dir`, full path).
fn walk(dir: &std::path::Path, from: &str, out: &mut Vec<(String, std::path::PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = if from.is_empty() {
            name
        } else {
            format!("{from}/{name}")
        };
        if meta.is_dir() {
            walk(&e.path(), &rel, out);
        } else if meta.is_file() {
            out.push((rel, e.path()));
        }
    }
}

/// R29 (#476 follow-up): where the light-glow files of the building types
/// are, if anywhere on the install. For each translucent-sprite name a
/// building type sets (S-0007 claim 23: name ‖ .shp, the name cut to 24
/// bytes), it counts: whether the game's search order resolves it (S-0005
/// claims 1 to 16) while playing; how many archives the install holds it
/// in, top-level or nested, mounted in the search order or not (S-0005
/// claim 6: by member id); loose copies in the game directory, and files
/// of that name or archives in the install's subdirectories, which no
/// claim of S-0005 mounts (claim 4). Counts and yes/no only.
#[test]
#[ignore = "needs GLASNOST_GAME_DIR"]
fn r29_where_the_glow_files_are() {
    let Some(dir) = std::env::var_os("GLASNOST_GAME_DIR") else {
        eprintln!("GLASNOST_GAME_DIR not set: skipped");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let Some((c, _shots)) = start((1280, 800)) else {
        return;
    };
    let s = c.session.as_ref().unwrap();
    let values: Vec<Vec<u8>> = s
        .loaded
        .import
        .outcome
        .registries
        .get(&glasnost_convert::kinds::Kind::Buildings)
        .map_or_else(Vec::new, |r| {
            r.iter()
                .filter_map(|t| {
                    t.keys
                        .get(&b"AlphaImage"[..])
                        .and_then(|k| k.value.clone())
                        .filter(|v| !v.is_empty())
                })
                .collect()
        });
    let long = values.iter().filter(|v| v.len() > 24).count();
    let names: Vec<Vec<u8>> = values
        .iter()
        .map(|v| {
            // spec: S-0007 claim 23 (the name cut to its first 24 bytes, then .shp)
            let mut f = v[..v.len().min(24)].to_vec();
            f.extend_from_slice(b".shp");
            f
        })
        .collect();
    let vfs = c.vfs.as_ref().unwrap();
    let resolves = names
        .iter()
        .filter(|n| vfs.resolve_bytes(n).is_some())
        .count();
    let ranked: Vec<_> = vfs.search_order().iter().map(|r| r.archive).collect();
    let (mut anywhere, mut in_ranked, mut only_unranked) = (0, 0, 0);
    for n in &names {
        let all = vfs.find_all(glasnost_fmt::mix::id_hash_bytes(n));
        let r = all.iter().filter(|f| ranked.contains(&f.archive)).count();
        if !all.is_empty() {
            anywhere += 1;
        }
        if r > 0 {
            in_ranked += 1;
        } else if !all.is_empty() {
            only_unranked += 1;
            for f in &all {
                let a = vfs.archive(f.archive).unwrap();
                println!("  held only outside the search order, in: {}", a.path);
            }
        }
    }
    println!(
        "translucent-sprite names: {}, longer than 24 bytes: {long}; resolved by the search order in play: {resolves}",
        names.len()
    );
    println!(
        "names held by any archive the install holds (top-level or nested, {} archives scanned, {} in the search order): {anywhere}; in an archive of the search order: {in_ranked}; only in archives outside it: {only_unranked}",
        vfs.archives().len(),
        ranked.len()
    );
    let deepest = vfs.archives().iter().map(|a| a.depth).max().unwrap_or(0);
    println!(
        "deepest nesting scanned: {deepest} (scan limit {})",
        MountOptions::default().max_depth
    );
    let loose = names
        .iter()
        .filter(|n| {
            vfs.loose_files()
                .iter()
                .any(|f| f.name.as_bytes().eq_ignore_ascii_case(n))
        })
        .count();
    let mut all_files = Vec::new();
    walk(&dir, "", &mut all_files);
    let below: Vec<&(String, std::path::PathBuf)> =
        all_files.iter().filter(|(r, _)| r.contains('/')).collect();
    let named_below = names
        .iter()
        .filter(|n| {
            below.iter().any(|(r, _)| {
                r.rsplit('/')
                    .next()
                    .is_some_and(|b| b.as_bytes().eq_ignore_ascii_case(n))
            })
        })
        .count();
    let ext = MountOptions::default().archive_extensions;
    let archives_below: Vec<&&(String, std::path::PathBuf)> = below
        .iter()
        .filter(|(r, _)| {
            r.rsplit_once('.')
                .is_some_and(|(_, x)| ext.contains(&x.to_ascii_lowercase()))
        })
        .collect();
    let (mut held_below, mut mounted_below) = (0, 0);
    let mut sub = glasnost_vfs::Vfs::default();
    for (r, p) in &archives_below {
        let Ok(f) = FileSource::open(p) else { continue };
        if pollster::block_on(sub.mount_top(r, Rc::new(f))).is_ok() {
            mounted_below += 1;
        }
    }
    for n in &names {
        if !sub.find_all(glasnost_fmt::mix::id_hash_bytes(n)).is_empty() {
            held_below += 1;
        }
    }
    println!(
        "loose in the game directory: {loose}; files in subdirectories: {}, of these named as a glow file: {named_below}; archives in subdirectories: {}, read as archives: {mounted_below} ({} with their nested ones), holding a glow file: {held_below}",
        below.len(),
        archives_below.len(),
        sub.archives().len()
    );
}
