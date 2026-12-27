//! Light-glow images of glow-casting buildings on the live battlefield
//! (#476) through the windowless client on synthetic data (invented rules
//! and map, `glasnost_ai::fixture`; an invented rules text naming one of
//! its building types, with an invented glow sprite): the session's light
//! alpha after the shroud covers and each building's glow, placed, framed
//! and ordered as S-0110 claim 11 gives them, and the window's kept light
//! alpha following them across a scroll, an entry and a removal.

use super::access_tests::{client, key, session, session_mut};
use super::render_perf_tests::{draw_lit_ground, gpu_frame};
use super::*;
use crate::mapview::build::{Inputs, build_parts, find_type};
use crate::mapview::cover::{self, CoverSprites};
use crate::mapview::live::Live;
use crate::mapview::load::Loaded;
use glasnost_ai::fixture;
use glasnost_convert::art::TypeArt;
use glasnost_convert::kinds::Kind as ImportKind;
use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::shp::{ShpWriter, WriteFrame};
use glasnost_map::CellXY;
use glasnost_render::shroud::{
    CANVAS_HEIGHT, CANVAS_WIDTH, CoverFrame, CoverSprite, FULL_COVER, Glow, PIECES, ShroudQuirks,
};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId, Pos, World};

/// The glow sprites' canvas: odd in both sizes, so that S-0110 claim 11's
/// halves are rounded down.
const CANVAS: (u16, u16) = (61, 41);

/// A glow sprite: frame 0 the rectangle `rect` (x, y, w, h) on the canvas,
/// every pixel `value`; frame 1 the whole canvas at value 2, which no glow
/// may show (S-0110 claim 11: frame 0 only).
fn glow_sprite(rect: (u16, u16, u32, u32), value: u8) -> Vec<u8> {
    let (x, y, w, h) = rect;
    ShpWriter {
        width: CANVAS.0,
        height: CANVAS.1,
        frames: vec![
            WriteFrame {
                x,
                y,
                image: IndexedImage::new(w, h, vec![value; (w * h) as usize]).unwrap(),
                compression: 1,
            },
            WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(
                    u32::from(CANVAS.0),
                    u32::from(CANVAS.1),
                    vec![2; usize::from(CANVAS.0) * usize::from(CANVAS.1)],
                )
                .unwrap(),
                compression: 1,
            },
        ],
    }
    .write()
}

/// Frame 0 of the first glow (value 254) and of the second (value 64).
const RECT_A: (u16, u16, u32, u32) = (5, 7, 45, 27);
const RECT_B: (u16, u16, u32, u32) = (9, 4, 41, 29);

/// An invented shroud sprite: piece 15 (full cover) at value 200, every
/// other piece clear (S-0110 SH11's shroud pieces).
fn shroud_200() -> CoverSprites {
    let (w, h) = (CANVAS_WIDTH as u32, CANVAS_HEIGHT as u32);
    let frames = (0..PIECES)
        .map(|i| {
            let v = if i == usize::from(FULL_COVER) {
                200
            } else {
                254
            };
            Some(CoverFrame::new(
                IndexedImage::new(w, h, vec![v; (w * h) as usize]).unwrap(),
                0,
                0,
            ))
        })
        .collect();
    CoverSprites {
        shroud: Some(CoverSprite { frames }),
        fog: None,
    }
}

/// The game of [`glow_client`]: its client, the two glow buildings (A in
/// play from the start, B created first but not yet placed) and B's cell.
struct GlowGame {
    c: Client,
    a: ObjectId,
    b: ObjectId,
    b_cell: CellXY,
}

/// A skirmish started from the menu with the keyboard, whose import names
/// the fixture's `POWERPLANT` with the glow sprite `GLOWA.SHP` and its `PARADEGROUND`
/// with `GLOWB.SHP` (S-0007 claim 23). Building A (a `POWERPLANT` of house 1)
/// enters play in the first tick near the middle of the map, on flat
/// ground; building B (a `PARADEGROUND` of house 1) is created before it, so its
/// object number is lower, and is left off the map, for [`place_b`]: one
/// cell down and right of A, on a cell at height level 1.
fn glow_client() -> GlowGame {
    glow_client_with_value(254)
}

fn glow_client_with_value(value: u8) -> GlowGame {
    let mut c = client((800, 600), 100);
    // As `start_by_keyboard`, up to the start job.
    key(&mut c, Key::Enter);
    key(&mut c, Key::Enter);
    assert_eq!(c.shell.screen, Screen::Setup);
    c.modifiers(Modifiers {
        force_select: true,
        ..Modifiers::default()
    });
    key(&mut c, Key::Tab);
    c.modifiers(Modifiers::default());
    assert_eq!(
        c.setup_focus.target(&c.setup_targets),
        Some(SetupHit::Start_)
    );
    c.next_seed = 7;
    key(&mut c, Key::Space);
    let Some(Job::Start {
        vfs,
        lobby,
        offered,
        seed,
        local,
        ..
    }) = c.job.take()
    else {
        panic!("a start job");
    };
    let rules = fixture::rules();
    let gs = ui_setup::game_setup(&lobby, &rules, &offered, seed, seed).expect("a game setup");
    let mut loaded =
        Loaded::bare(fixture::map(), rules.clone(), fixture::catalogue(), &gs).expect("loaded");
    // The import: the two building types, each with its glow sprite.
    let mut import = glasnost_convert::convert(
        &glasnost_convert::inputs::Inputs {
            base: Some(glasnost_convert::inputs::InputFile {
                name: "rules.ini".into(),
                origin: "test".into(),
                bytes:
                    b"[BuildingTypes]\n0=POWERPLANT\n1=PARADEGROUND\n[POWERPLANT]\n[PARADEGROUND]\n"
                        .to_vec(),
            }),
            ..Default::default()
        },
        &glasnost_convert::ImportOptions::default(),
    );
    for (name, file) in [
        (&b"POWERPLANT"[..], &b"GLOWA.SHP"[..]),
        (b"PARADEGROUND", b"GLOWB.SHP"),
    ] {
        let idx = find_type(&import, ImportKind::Buildings, name).expect("the type is imported");
        import.arts.insert(
            (ImportKind::Buildings, idx),
            TypeArt {
                translucent: Some(file.to_vec()),
                ..Default::default()
            },
        );
    }
    let mut assets = std::mem::take(&mut loaded.assets);
    assets.insert(b"GLOWA.SHP", glow_sprite(RECT_A, value));
    assets.insert(b"GLOWB.SHP", glow_sprite(RECT_B, 64));
    // The live drawing state again, on the new import and assets.
    let old = loaded.live.take().expect("a live game");
    let world = old.world;
    let cells = world.cells.grid.clone();
    let inputs = Inputs {
        map: &loaded.map,
        import: &import,
        catalogue: &loaded.catalogue,
        palettes: &loaded.palettes,
        assets: &assets,
        options: &loaded.options,
        rules: loaded.rules.as_deref(),
        cells: Some(&cells),
    };
    let (mut built, painter) = build_parts(&inputs, true);
    let live = Live::new(
        &inputs,
        &mut built,
        painter,
        (world, old.rules.clone(), old.setup.clone(), Vec::new()),
    );
    loaded.import = import;
    loaded.assets = assets;
    loaded.built = built;
    loaded.live = Some(live);
    loaded.cells = Some(cells);
    let s = Session::bare(loaded, "map-synthetic".into(), local);
    c.done(Done::Started(vfs, Box::new(s), SoundBank::new()));
    assert_eq!(c.shell.screen, Screen::Game);
    let _ = c.frame();
    let s = session_mut(&mut c);
    s.loaded.covers = shroud_200();
    // The game: B's object first, then A placed, then a tick.
    let w = &mut s.play.game.world;
    let a_cell = fixture::at(0, -4);
    let b_cell = CellXY::new(a_cell.x + 1, a_cell.y + 1);
    w.cells.grid.get_mut(b_cell).expect("a cell").level = 1;
    let pill = w.rules().index_of(Kind::Building, "PARADEGROUND").unwrap();
    let b = glasnost_sim::objects::create(w, Kind::Building, pill, Some(HouseId(1)));
    let a = glasnost_sim::testkit::spawn(w, Kind::Building, "POWERPLANT", 1, a_cell, 0);
    assert!(b < a, "B's object number is the lower");
    s.step();
    let _ = c.frame();
    let s = session_mut(&mut c);
    // The view on A's foundation.
    s.set_centre(world_pixel(s.play.world(), a, 0));
    let _ = c.frame();
    GlowGame { c, a, b, b_cell }
}

/// Puts B on the map at its cell, at height level 1 (its entry into play),
/// and runs a tick.
fn place_b(g: &mut GlowGame) {
    let s = session_mut(&mut g.c);
    let w = &mut s.play.game.world;
    let p = Pos::centre(g.b_cell, 0);
    glasnost_sim::objects::place(w, g.b, Pos::new(p.x, p.y, 104), 0);
    glasnost_sim::econ::body::enter_idle(w, g.b, true);
    s.step();
    let _ = g.c.frame();
}

/// The world pixel of the centre of building `id`'s whole foundation at
/// height level `level` (S-0110 claim 11, *Place*: S-0101 F1 with the lift
/// of F2, L(104·h) = 15·h; both divisions truncate toward zero).
fn world_pixel(w: &World, id: ObjectId, level: i32) -> (i32, i32) {
    let o = w.obj(id).expect("the building");
    let (fw, fh) = w.rules().buildings[o.type_index as usize].foundation;
    let top = o.pos.cell();
    let (x, y) = (256 * top.x + 128 * fw, 256 * top.y + 128 * fh);
    (
        (30 * x - 30 * y) / 256,
        (15 * x + 15 * y) / 256 - 15 * level,
    )
}

/// The glow of building `id` as S-0110 claim 11 places it: the canvas's
/// top-left corner at the world pixel less half the canvas (each half
/// rounded down), frame 0's rectangle at its place on the canvas.
fn expected_glow<'a>(
    w: &World,
    id: ObjectId,
    level: i32,
    rect: (u16, u16, u32, u32),
    image: &'a IndexedImage,
) -> Glow<'a> {
    let (px, py) = world_pixel(w, id, level);
    let (cw, ch) = (i32::from(CANVAS.0), i32::from(CANVAS.1));
    Glow {
        image,
        x: px - cw / 2 + i32::from(rect.0),
        y: py - ch / 2 + i32::from(rect.1),
    }
}

/// The light alpha of the session's view after its covers and `glows`, in
/// the order given.
fn alpha_with(s: &Session, glows: &[Glow<'_>]) -> Vec<u8> {
    let covers = s.shroud_covers();
    cover::alpha_of(
        cover::Light {
            covers: &covers,
            glows,
        },
        &s.view(),
        &s.loaded.covers,
        &ShroudQuirks::default(),
    )
}

/// #476: a building whose type has a glow sprite in play from the start
/// changes the light alpha of the live battlefield by its frame 0, placed
/// on the centre of its whole foundation; a second one that enters play
/// later, on raised ground, acts after it although its object number is
/// lower; once a building is removed its glow acts no more.
/// spec: S-0110 claim 11 (place: the foundation's centre at the building's height, S-0101 F1 and
/// the lift of claims 3 and 4, less ⌊W/2⌋ and ⌊H/2⌋; image frame 0; from placement to removal;
/// order of entry into play, earliest first), claim 6 (a′ = min(255, ⌊a·g / 127⌋) after every
/// cover; a value of 0 stays 0); S-0007 claim 23 (the type's translucent sprite is its light-glow
/// image)
#[test]
fn glow_casting_buildings_light_the_battlefield_by_claim_11() {
    let mut g = glow_client();
    let image = |rect: (u16, u16, u32, u32), v: u8| {
        IndexedImage::new(rect.2, rect.3, vec![v; (rect.2 * rect.3) as usize]).unwrap()
    };
    let (ia, ib) = (image(RECT_A, 254), image(RECT_B, 64));
    // A alone.
    let s = session(&g.c);
    let w = s.play.world();
    let ga = expected_glow(w, g.a, 0, RECT_A, &ia);
    let plain = alpha_with(s, &[]);
    let want = alpha_with(s, &[ga]);
    assert!(plain.contains(&200), "the view holds unexplored ground");
    assert_ne!(want, plain, "A's glow meets the view");
    assert!(
        want == s.light_alpha(),
        "A's glow acts as claim 11 places it"
    );
    // B enters play: it acts after A.
    place_b(&mut g);
    let s = session(&g.c);
    let w = s.play.world();
    let ga = expected_glow(w, g.a, 0, RECT_A, &ia);
    let gb = expected_glow(w, g.b, 1, RECT_B, &ib);
    let want = alpha_with(s, &[ga, gb]);
    let reversed = alpha_with(s, &[gb, ga]);
    assert!(
        want.contains(&128) && reversed.contains(&200) && want != reversed,
        "the order shows where the glows overlap over unexplored ground"
    );
    assert!(want == s.light_alpha(), "A acts first, then B");
    // A is removed: B's glow alone acts after the next tick.
    let s = session_mut(&mut g.c);
    glasnost_sim::objects::remove(&mut s.play.game.world, g.a);
    s.step();
    let _ = g.c.frame();
    let s = session(&g.c);
    let gb = expected_glow(s.play.world(), g.b, 1, RECT_B, &ib);
    assert!(
        alpha_with(s, &[gb]) == s.light_alpha(),
        "a removed building's glow acts no more"
    );
}

/// Puts created building `id` on the map at `cell` on its ground, complete
/// (as `glasnost_sim::testkit::spawn` does for a new one), without a tick.
fn put(w: &mut World, id: ObjectId, cell: CellXY) {
    let p = Pos::centre(cell, 0);
    let z = w.surface_at(p.x, p.y);
    glasnost_sim::objects::place(w, id, Pos::new(p.x, p.y, z), 0);
    glasnost_sim::econ::body::enter_idle(w, id, true);
}

/// Q-3453: two glow-casting buildings that enter play in one logic step
/// act in the order that step puts them into play, which is their order in
/// the game's update order, not their object numbers' order; and a game put
/// in place (a rejoin or a load) shows the order that game carries, not the
/// one the drawing kept.
/// spec: S-0110 claim 12 (one order, appended at placement; *Same logic step*: the order in which
/// that step puts them into play, their update order after it, S-0203 claims 3 and 4; *Saved
/// games* and *Our engine (design)*: the order is game state that a saved game and a joining
/// client's state carry, so no client rebuilds it from anything else); claim 6 (the glows act in
/// order after every cover)
#[test]
fn glows_act_in_the_order_the_game_gives_by_claim_12() {
    let mut g = glow_client();
    let image = |rect: (u16, u16, u32, u32), v: u8| {
        IndexedImage::new(rect.2, rect.3, vec![v; (rect.2 * rect.3) as usize]).unwrap()
    };
    let (ia, ib) = (image(RECT_A, 254), image(RECT_B, 64));
    // A leaves play; its cell takes C, a second building of A's type.
    let s = session_mut(&mut g.c);
    let w = &mut s.play.game.world;
    let a_cell = w.obj(g.a).expect("A").pos.cell();
    glasnost_sim::objects::remove(w, g.a);
    s.step();
    let _ = g.c.frame();
    // In one step: C (created after B, so its number is the higher) is
    // placed first, then B.
    let s = session_mut(&mut g.c);
    let w = &mut s.play.game.world;
    let powr = w.rules().index_of(Kind::Building, "POWERPLANT").unwrap();
    let c = glasnost_sim::objects::create(w, Kind::Building, powr, Some(HouseId(1)));
    assert!(g.b < c, "B's object number is the lower");
    put(w, c, a_cell);
    let p = Pos::centre(g.b_cell, 0);
    glasnost_sim::objects::place(w, g.b, Pos::new(p.x, p.y, 104), 0);
    glasnost_sim::econ::body::enter_idle(w, g.b, true);
    s.step();
    let _ = g.c.frame();
    let s = session(&g.c);
    let w = s.play.world();
    let at = |id: ObjectId| w.update.order.iter().position(|o| *o == id);
    assert!(at(c) < at(g.b), "the step put C into play before B");
    let gc = expected_glow(w, c, 0, RECT_A, &ia);
    let gb = expected_glow(w, g.b, 1, RECT_B, &ib);
    let (c_first, b_first) = (alpha_with(s, &[gc, gb]), alpha_with(s, &[gb, gc]));
    assert!(
        c_first.contains(&128) && b_first.contains(&200) && c_first != b_first,
        "the order shows where the glows overlap over unexplored ground"
    );
    assert!(
        c_first == s.light_alpha(),
        "same step: C acts first, then B"
    );
    // A game put in place whose update order holds B before C (as after C
    // left play and entered it again): the drawing shows that order.
    let s = session_mut(&mut g.c);
    let bytes = s.play.game.save();
    let w = &s.play.game.world;
    let catalogue = w.catalogue.clone().expect("a catalogue");
    let mut game =
        glasnost_ai::game::Game::load(&bytes, w.rules_arc(), catalogue).expect("the game loads");
    game.world.update.order.retain(|o| *o != c);
    game.world.update.order.push(c);
    s.replace_game(game);
    let _ = g.c.frame();
    let s = session(&g.c);
    let w = s.play.world();
    let gc = expected_glow(w, c, 0, RECT_A, &ia);
    let gb = expected_glow(w, g.b, 1, RECT_B, &ib);
    assert!(
        alpha_with(s, &[gb, gc]) == s.light_alpha(),
        "a game put in place: B acts first, then C, as that game's order gives"
    );
}

/// spec: S-0110 claims 6 and 11. Only glows meeting the view enter its
/// cache key. The same index in a new live drawing may hold new pixels.
#[test]
fn kept_light_tracks_the_visible_glow_images() {
    use std::sync::Arc;
    let mut game = glow_client();
    let mut reloaded = glow_client();
    let mut replacement = glow_client_with_value(64);
    let s = session_mut(&mut game.c);
    let mut key = cover::ShroudKey::default();
    let view = s.view();
    assert!(!s.refresh_light_art(&mut key));
    s.update_shroud_inputs(&mut key, s.shroud_state(&view), s.light_glows());
    assert_eq!(key.glows.len(), 1);
    assert!(s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
    let original = s.light_alpha();
    s.loaded.live = session_mut(&mut reloaded.c).loaded.live.take();
    let art = s.loaded.live.as_ref().unwrap().light_glows().art();
    assert!(!Arc::ptr_eq(key.glow_art.as_ref().unwrap(), art));
    assert!(s.refresh_light_art(&mut key));
    assert!(s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
    assert!(Arc::ptr_eq(key.glow_art.as_ref().unwrap(), art));

    s.loaded.live = session_mut(&mut replacement.c).loaded.live.take();
    assert_eq!(key.glows, s.light_glows());
    assert!(original != s.light_alpha());
    assert!(!s.refresh_light_art(&mut key));

    s.scroll((5000, 5000));
    let view = s.view();
    assert_eq!(
        s.loaded.live.as_ref().unwrap().light_glows().placed().len(),
        1
    );
    s.update_shroud_inputs(&mut key, s.shroud_state(&view), s.light_glows());
    assert!(key.glows.is_empty());
    assert!(s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
}

/// #476 with design: render (#118, #112): a window draw that keeps its
/// light alpha shows what a new draw shows with glows too: after a scroll
/// across the glow, after a glow enters play and after one is removed (no
/// old glow value stays kept), and on a frame where nothing changed.
/// spec: S-0110 claim 6 (the glows of the same drawn frame act), claim 11 (fixed on the map
/// across scrolls; from placement to removal)
#[test]
fn a_kept_light_alpha_follows_the_glows() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    let Ok(gpu) = glasnost_render::gpu::shared_device() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let (device, queue) = (gpu.device, gpu.queue);
    let mut g = glow_client();
    let size = g.c.size;
    draw_lit_ground(session_mut(&mut g.c));
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let m = session(&g.c).map_rect();
    let field = move |rgba: &[u8]| -> Vec<u8> {
        (m.y..m.y + m.h)
            .flat_map(|y| {
                let at = ((y * size.0 + m.x) * 4) as usize;
                rgba[at..at + (m.w * 4) as usize].to_vec()
            })
            .collect()
    };
    let mut check = |c: &mut Client, what: &str| {
        let k = field(&gpu_frame(&device, &queue, &mut kept, c));
        let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
        let f = field(&gpu_frame(&device, &queue, &mut fresh, c));
        let first = k.chunks(4).zip(f.chunks(4)).position(|(a, b)| a != b);
        assert!(first.is_none(), "{what}: pixel {first:?} differs");
        k
    };
    let s = session(&g.c);
    assert_ne!(
        s.light_alpha(),
        alpha_with(s, &[]),
        "the glow shows in the view"
    );
    let first = check(&mut g.c, "the first frame");
    assert!(first == check(&mut g.c, "nothing changed"));
    // Scrolls across the glow, each drawing the scene again: the lit item is put back.
    for d in [(37, 0), (-80, 12), (0, -45), (150, 90)] {
        session_mut(&mut g.c).scroll(d);
        let _ = g.c.frame();
        draw_lit_ground(session_mut(&mut g.c));
        check(&mut g.c, &format!("a scroll by {d:?}"));
    }
    // B enters play, then A is removed.
    place_b(&mut g);
    draw_lit_ground(session_mut(&mut g.c));
    check(&mut g.c, "a glow entered play");
    let s = session_mut(&mut g.c);
    glasnost_sim::objects::remove(&mut s.play.game.world, g.a);
    s.step();
    let _ = g.c.frame();
    draw_lit_ground(session_mut(&mut g.c));
    check(&mut g.c, "a glow's building removed");
}
