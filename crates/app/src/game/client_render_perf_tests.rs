//! Guards of the render perf batch RP3's changes to the game's drawing,
//! through the windowless client on synthetic data (invented rules and
//! map, `glasnost_ai::fixture`). The specs cited are the ones the drawing
//! implements; the rest is our own design, named so where it is tested.

use std::sync::Arc;

use super::access_tests::{client, own, session, session_mut, start_by_keyboard_with};
use super::*;
use glasnost_ai::fixture;
use glasnost_map::CellXY;
use glasnost_sim::mind::Victim;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::testkit;
use glasnost_sim::world::ObjectId;
use glasnost_ui::draw::Prim;

/// The fixture's rules with invented control and permanent control ring
/// animation types, so that `glasnost_sim::mind::ring` gives rings.
fn ring_rules() -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    r.sim.general.controlled_animation_type = Some("TESTRING".into());
    r.sim.general.perma_controlled_animation_type = Some("TESTPERMA".into());
    Arc::new(SimRules::new(&r, "synthetic-skirmish"))
}

/// The stand-in ring markers' inks (our own, `session.rs` up to render
/// batch R19, which drew the rings' art in their place).
const RING: [u8; 4] = [200, 80, 230, 255];
const PERMA: [u8; 4] = [255, 120, 255, 255];

/// The inks of the ring-marker lines in `d`, in drawing order.
fn ring_inks(d: &DrawList) -> Vec<[u8; 4]> {
    let mut out = Vec::new();
    for p in &d.prims {
        match p {
            Prim::Line { rgba, .. } if *rgba == RING || *rgba == PERMA => out.push(*rgba),
            Prim::Layer { list, .. } => out.extend(ring_inks(list)),
            _ => {}
        }
    }
    out
}

/// spec: S-0601 claim 18 (the ring is the rules' ring animation type, played by the live view):
/// the game's drawing has no stand-in marker for a ring any more, for a controlled or a
/// permanently controlled object, and drawing changes no game state. (The fixture's import has no
/// art for the invented ring types, so nothing is drawn for them.)
#[test]
fn claim_18_no_stand_in_marker_is_drawn_for_a_ring() {
    use glasnost_sim::save::state_hash;
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, ring_rules());
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, at, 8);
    let base = at.cell();
    let w = &mut s.play.game.world;
    let units: Vec<ObjectId> = (1..=2)
        .map(|dx| {
            let cell = CellXY::new(base.x + dx, base.y + 1);
            testkit::spawn(w, Kind::Vehicle, "MINER", me.0, cell, 0)
        })
        .collect();
    w.mind.victims.insert(
        units[0],
        Victim {
            controller: mcv,
            original_owner: None,
            line_until: 0,
        },
    );
    w.mind.permanent.insert(units[1]);
    assert!(glasnost_sim::mind::ring(w, units[0]).is_some());
    assert!(glasnost_sim::mind::ring(w, units[1]).is_some());
    let before = state_hash(w);
    let d = s.draw(DrawList::new());
    assert_eq!(ring_inks(&d), Vec::<[u8; 4]>::new(), "no marker");
    assert_eq!(state_hash(&session(&c).play.game.world), before);
}

/// An invented shroud sprite: piece 15 (full cover) dark, every other
/// piece clear, over the whole canvas.
fn shroud_sprite() -> crate::mapview::cover::CoverSprites {
    shroud_sprite_with_full(0)
}

fn shroud_sprite_with_full(value: u8) -> crate::mapview::cover::CoverSprites {
    use glasnost_fmt::image::IndexedImage;
    use glasnost_render::shroud::{
        CANVAS_HEIGHT, CANVAS_WIDTH, CoverFrame, CoverSprite, FULL_COVER, PIECES,
    };
    let (w, h) = (CANVAS_WIDTH as u32, CANVAS_HEIGHT as u32);
    let frames = (0..PIECES)
        .map(|i| {
            let v = if i == usize::from(FULL_COVER) {
                value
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
    crate::mapview::cover::CoverSprites {
        shroud: Some(CoverSprite { frames }),
        fog: None,
    }
}

fn gpu_device() -> Option<glasnost_render::gpu::SharedDevice> {
    use glasnost_render::gpu::{SharedGpuError, shared_device};
    match shared_device() {
        Ok(device) => Some(device),
        Err(SharedGpuError::NoAdapter(e))
            if std::env::var("GLASNOST_REQUIRE_GPU").as_deref() != Ok("1") =>
        {
            eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
            None
        }
        Err(e) => panic!("GPU device unavailable: {e}"),
    }
}

/// A frame of `c` drawn through `draw` offscreen, RGBA.
pub(super) fn gpu_frame(
    device: &glasnost_render::wgpu::Device,
    queue: &glasnost_render::wgpu::Queue,
    draw: &mut crate::game::GpuDraw,
    c: &mut Client,
) -> Vec<u8> {
    let (w, h) = (c.size.0 as u32, c.size.1 as u32);
    // The batch's palettes and atlas go to every draw's device.
    c.painter.dirty = true;
    let mut encoder = device.create_command_encoder(&Default::default());
    draw.prepare(device, queue, c, (w, h), &mut encoder);
    queue.submit([encoder.finish()]);
    glasnost_render::offscreen::render_rgba(device, queue, w, h, |pass| draw.draw(pass))
}

/// The client hands changed radar images to one draw alone. Compare
/// all the pixels of the battlefield, which both draws fully receive.
fn battlefield(w: i32, m: Rect) -> impl Fn(&[u8]) -> Vec<u8> {
    move |rgba| {
        let mut pixels = Vec::with_capacity((m.w * m.h * 4) as usize);
        for y in m.y..m.y + m.h {
            let at = ((y * w + m.x) * 4) as usize;
            pixels.extend_from_slice(&rgba[at..at + (m.w * 4) as usize]);
        }
        pixels
    }
}

/// A lit item (S-0110 claims 5 and 6: its row follows the light alpha)
/// over twice the view around it, of three rows of plain colours, so that
/// every light-alpha change shows on the battlefield.
pub(super) fn draw_lit_ground(s: &mut Session) {
    use glasnost_render::compose::{DepthTest, Paint, Profile, Shade};
    use glasnost_render::scene::{Group, Item, ItemDepth};
    let v = s.view();
    let (w, h) = (v.size.0 * 2, v.size.1 * 2);
    let image = s.scene_mut().add_image(
        glasnost_fmt::image::IndexedImage::new(w, h, vec![1; (w * h) as usize]).unwrap(),
    );
    let base = s.scene_mut().add_row([0x001F; 256]);
    assert_eq!(s.scene_mut().add_row([0x07E0; 256]), base + 1);
    assert_eq!(s.scene_mut().add_row([0xF800; 256]), base + 2);
    s.scene_mut().items.push(Item {
        image,
        x: v.origin.0 - v.size.0 as i32 / 2,
        y: v.origin.1 - v.size.1 as i32 / 2,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Lit(Shade::new(base, 3, 1000)),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
}

/// design: render (#119) (the light alpha kept between frames): a draw
/// that keeps its light alpha from frame to frame shows what a new draw
/// shows, after the shroud closes and opens again, after the view
/// scrolls, and on a frame where nothing changed.
#[test]
fn render_perf_119_a_kept_light_alpha_follows_the_shroud_and_the_view() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    let Some(g) = gpu_device() else { return };
    let (device, queue) = (g.device, g.queue);
    let size = (800, 600);
    let mut c = client(size, 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    s.loaded.covers = shroud_sprite();
    draw_lit_ground(s);
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let field = battlefield(size.0, session(&c).map_rect());
    let mut check = |c: &mut Client, what: &str| {
        let k = field(&gpu_frame(&device, &queue, &mut kept, c));
        let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
        let f = field(&gpu_frame(&device, &queue, &mut fresh, c));
        let first = k.chunks(4).zip(f.chunks(4)).position(|(a, b)| a != b);
        assert!(first.is_none(), "{what}: pixel {first:?} differs");
        k
    };
    // Nothing is explored before the first tick: the view is all dark.
    let before = check(&mut c, "the first frame");
    let s = session_mut(&mut c);
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos;
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, at, 4);
    let opened = check(&mut c, "the shroud opened");
    assert!(before != opened, "the opened shroud shows");
    assert!(opened == check(&mut c, "nothing changed"));
    // A scroll draws the scene again, without the item.
    session_mut(&mut c).scroll((90, 45));
    let _ = c.frame();
    draw_lit_ground(session_mut(&mut c));
    let scrolled = check(&mut c, "the view scrolled");
    let s = session_mut(&mut c);
    glasnost_sim::econ::shroud::crate_darkness(&mut s.play.game.world, me);
    let closed = check(&mut c, "the shroud closed");
    assert!(closed != scrolled, "the closed shroud shows");
}

/// design: render (#118) (the kept light alpha moved with a scrolled view,
/// only the uncovered strips made again): a draw that keeps its light alpha
/// shows what a new draw shows after scrolls in both axes and both
/// directions, a jump past the whole view, and a scroll in the same frame as
/// the shroud opening inside the part of the view both frames show, or
/// closing everywhere.
/// spec: S-0110 claims 5 to 7 and 10 (the light-alpha values of the view after its covers)
#[test]
fn render_perf_118_b_scrolled_light_alpha_follows_the_shroud_and_the_view() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    let Some(g) = gpu_device() else { return };
    let (device, queue) = (g.device, g.queue);
    let size = (800, 600);
    let mut c = client(size, 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let mcv = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    s.loaded.covers = shroud_sprite();
    let me = s.play.me();
    let at = s.play.world().obj(mcv).unwrap().pos;
    // An explored patch whose edges cross the view, so that every scroll
    // moves light-alpha changes.
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, at, 3);
    draw_lit_ground(s);
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let field = battlefield(size.0, session(&c).map_rect());
    let mut check = |c: &mut Client, what: &str| {
        let k = field(&gpu_frame(&device, &queue, &mut kept, c));
        let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
        let f = field(&gpu_frame(&device, &queue, &mut fresh, c));
        let first = k.chunks(4).zip(f.chunks(4)).position(|(a, b)| a != b);
        assert!(first.is_none(), "{what}: pixel {first:?} differs");
        k
    };
    // A scroll draws the scene again, without the item: it is put back.
    let scroll = |c: &mut Client, d: (i32, i32)| -> bool {
        let before = session(c).view().origin;
        session_mut(c).scroll(d);
        let _ = c.frame();
        draw_lit_ground(session_mut(c));
        session(c).view().origin != before
    };
    let mut last = check(&mut c, "the first frame");
    let mut moved = 0;
    for d in [
        (30, 0),
        (-47, 0),
        (0, 15),
        (0, -31),
        (61, -17),
        (-13, 29),
        (7, 7),
        (-120, -90),
    ] {
        moved += usize::from(scroll(&mut c, d));
        last = check(&mut c, &format!("a scroll by {d:?}"));
    }
    assert!(moved >= 6, "only {moved} scrolls moved the view");
    // A scroll and the shroud opening inside both frames' part of the view.
    let o = session(&c).view().origin;
    assert!(scroll(&mut c, (23, 11)), "the view scrolls");
    let s = session_mut(&mut c);
    let open = glasnost_sim::world::Pos {
        x: at.x + 5 * 256,
        y: at.y - 2 * 256,
        z: at.z,
    };
    glasnost_sim::econ::shroud::area_reveal(&mut s.play.game.world, me, open, 3);
    let opened = check(&mut c, "a scroll as the shroud opens");
    assert!(opened != last, "the opened shroud shows");
    assert_ne!(session(&c).view().origin, o);
    // A jump from one corner of the map to the other, past the whole view:
    // no part is shown by both frames.
    scroll(&mut c, (-5000, -5000));
    let _ = check(&mut c, "a corner");
    let o = session(&c).view().origin;
    scroll(&mut c, (5000, 5000));
    let jumped = session(&c).view().origin;
    let _ = check(&mut c, "a jump");
    let (w, h) = session(&c).view().size;
    assert!(
        (jumped.0 - o.0).unsigned_abs() >= w || (jumped.1 - o.1).unsigned_abs() >= h,
        "the jump from {o:?} to {jumped:?} leaves part of the view shown"
    );
    // Back, as the shroud closes everywhere.
    scroll(&mut c, (-5000, -5000));
    let s = session_mut(&mut c);
    glasnost_sim::econ::shroud::crate_darkness(&mut s.play.game.world, me);
    let closed = check(&mut c, "a scroll as the shroud closes");
    assert!(closed != opened, "the closed shroud shows");
}

/// design: render (#138) (the frames of ticks no frame sees are put off to
/// the next frame or pick; the battlefield a frame keeps holds only while
/// the scene's stamp stands, #112): after ticks whose frames were put off,
/// the next frame shows the redrawn scene, through a draw that keeps its
/// battlefield as through a new draw; a pick draws the owed frame first.
#[test]
fn render_perf_138_a_frame_after_put_off_ticks_shows_them() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    let Some(g) = gpu_device() else { return };
    let (device, queue) = (g.device, g.queue);
    let size = (800, 600);
    let mut c = client(size, 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    // A drawing no redraw makes: the redraw after a tick takes it away.
    draw_lit_ground(session_mut(&mut c));
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let m = session(&c).map_rect();
    let field = battlefield(size.0, m);
    let first = field(&gpu_frame(&device, &queue, &mut kept, &mut c));
    let s = session_mut(&mut c);
    s.put_off_frames = true;
    for _ in 0..3 {
        s.step();
    }
    s.put_off_frames = false;
    let owed = s.frame_owed();
    let stamp = s.scene_stamp();
    let k = field(&gpu_frame(&device, &queue, &mut kept, &mut c));
    if owed {
        assert_ne!(
            session(&c).scene_stamp(),
            stamp,
            "the owed frame moves the stamp on"
        );
    }
    assert!(!session(&c).frame_owed(), "the frame drew the owed frame");
    let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let f = field(&gpu_frame(&device, &queue, &mut fresh, &mut c));
    let differs = k.chunks(4).zip(f.chunks(4)).position(|(a, b)| a != b);
    assert!(differs.is_none(), "pixel {differs:?} differs");
    assert!(k != first, "the ticks' redraw shows");
    // A pick after ticks whose frames were put off reads the redrawn scene.
    let s = session_mut(&mut c);
    s.put_off_frames = true;
    s.step();
    s.put_off_frames = false;
    let p = glasnost_ui::geom::Point::new(m.x + m.w / 2, m.y + m.h / 2);
    let _ = s.under(p);
    assert!(!s.frame_owed(), "the pick drew the owed frame");
}

/// design: render (#149) (the session's live drawing keeps no copy of the
/// start world: the game's world is lent to it while it draws, and in
/// between it holds an empty world in its place): after the start and after
/// ticks the live drawing's own world holds no object, no cell and no
/// shroud; while it draws it sees the game's world, which comes back whole.
#[test]
fn render_perf_149_the_live_drawing_keeps_no_start_world() {
    use glasnost_sim::save::state_hash;
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let held = |c: &Client| {
        let live = session(c).loaded.live.as_ref().expect("a live drawing");
        let w = &live.world;
        (
            w.objects.len(),
            w.cells.grid.len(),
            w.econ.shroud.houses.len(),
        )
    };
    assert_eq!(held(&c), (0, 0, 0), "no copy of the start world is kept");
    for _ in 0..4 {
        session_mut(&mut c).step();
        let _ = c.frame();
    }
    assert_eq!(held(&c), (0, 0, 0), "nor after ticks and frames");
    let s = session_mut(&mut c);
    let game = state_hash(&s.play.game.world);
    let objects = s.play.game.world.objects.len();
    let seen = s
        .with_live(|live, _, _| (live.world.objects.len(), state_hash(&live.world)))
        .expect("a live drawing");
    assert!(objects > 0, "the game has objects");
    assert_eq!(
        seen,
        (objects, game.clone()),
        "the drawing sees the game's world"
    );
    assert_eq!(
        state_hash(&session(&c).play.game.world),
        game,
        "the game's world comes back"
    );
    assert_eq!(held(&c), (0, 0, 0), "and the drawing keeps none");
}

/// A synthetic vehicle and its selection bracket (S-0102 claims 19 and
/// 21, S-0111 claim 3) outside the small view's scroll margin.
fn network_resize_vehicle(s: &mut Session) -> ObjectId {
    use crate::mapview::combat::{BRACKET_SPRITE, OVERLAY_PALETTE};
    use glasnost_convert::{ImportOptions, art::TypeArt, convert, inputs, kinds::Kind as ArtKind};
    use glasnost_fmt::{
        image::IndexedImage,
        shp::{ShpWriter, WriteFrame},
    };

    s.loaded.import = convert(
        &inputs::Inputs {
            base: Some(inputs::InputFile {
                name: "rules.ini".into(),
                origin: "test".into(),
                bytes: b"[VehicleTypes]\n0=GUNNER\n[GUNNER]\n".to_vec(),
            }),
            ..Default::default()
        },
        &ImportOptions::default(),
    );
    let gunner = crate::mapview::build::find_type(&s.loaded.import, ArtKind::Vehicles, b"GUNNER")
        .expect("the imported gunner");
    s.loaded.import.arts.insert(
        (ArtKind::Vehicles, gunner),
        TypeArt {
            image: b"TESTCAR".to_vec(),
            sprite: Some(b"testcar.shp".to_vec()),
            ..Default::default()
        },
    );
    let sprite = |width: u16, height: u16| {
        ShpWriter {
            width,
            height,
            frames: (0..2)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(
                        width.into(),
                        height.into(),
                        vec![1; usize::from(width * height)],
                    )
                    .unwrap(),
                    compression: 1,
                })
                .collect(),
        }
        .write()
    };
    s.loaded.assets.insert(b"testcar.shp", sprite(8, 8));
    s.loaded.assets.insert(BRACKET_SPRITE, sprite(36, 10));
    s.loaded.assets.insert(OVERLAY_PALETTE, vec![0; 768]);
    let me = s.play.me();
    testkit::spawn(
        &mut s.play.game.world,
        Kind::Vehicle,
        "GUNNER",
        me.0,
        fixture::at(14, -14),
        0,
    )
}

/// spec: S-0201 claims 15 and 16, S-0316 claims 5, 9 and 13. A network
/// tick may create a bolt while drawing is suppressed. A resize must not
/// draw that tick or consume the bolt's shape draws until drawing resumes.
/// The newly exposed vehicle still has its body under its status extras
/// (S-0102 claim 1, S-0111 claims 1 and 3).
#[test]
fn network_resize_defers_the_stale_view_and_bolt_draws() {
    use crate::mapview::live::sim_code;
    use glasnost_render::{projection::project_lifted, scene::Group};
    use glasnost_sim::combat::effects::Effect;
    use glasnost_sim::world::Pos;

    for (paused, focused) in [(true, true), (false, false)] {
        let mut c = client((800, 600), 100);
        start_by_keyboard_with(&mut c, fixture::rules());
        let firer = own(&c, Kind::Vehicle)[0];
        let s = session_mut(&mut c);
        s.network = true;
        let vehicle = network_resize_vehicle(s);
        let middle = Pos::centre(fixture::at(0, 0), 0);
        s.set_centre(project_lifted(middle.x, middle.y, middle.z));
        assert!(s.focused && !s.paused);
        s.step();
        s.draw_owed_frame();
        s.play.selection = vec![vehicle];
        s.update_marks();
        let old = s.view();
        let p = s.play.world().obj(vehicle).unwrap().pos;
        let (x, y) = project_lifted(p.x, p.y, p.z);
        assert!(x - 4 > old.origin.0 + old.size.0 as i32 + 384);
        let drawn = |s: &Session, group| {
            s.scene()
                .items
                .iter()
                .any(|i| i.object == Some(sim_code(vehicle)) && i.group == group)
        };
        let live = s.loaded.live.as_ref().unwrap();
        let index = s.play.world().obj(vehicle).unwrap().type_index;
        assert!(
            live.import_index(Kind::Vehicle, index).is_some(),
            "network vehicle type {index} missing from the drawing, unresolved types {:?}, frame owed {}, tick {}, full map {}",
            live.undrawn_types,
            live.owes_frame(),
            s.play.world().tick,
            live.keep_all_objects
        );
        assert!(
            drawn(s, Group::Vehicles),
            "the initial network frame keeps the gunner outside the scroll margin"
        );
        assert!(!drawn(s, Group::Status), "the status view is still narrow");
        s.paused = paused;
        s.focused = focused;
        let tick = s.play.world().tick;
        assert!(s.step_by(|game| {
            game.step();
            let from = Pos::centre(fixture::at(0, 0), 0);
            game.world.effects.push(Effect::Bolt {
                firer,
                weapon: 0,
                slot: 0,
                burst: 0,
                from,
                to: Pos::centre(fixture::at(5, 3), 0),
                building: None,
                vehicle_on_map: false,
            });
            true
        }));
        assert!(s.play.world().tick > tick);
        let live = s.loaded.live.as_ref().unwrap();
        assert_eq!(live.bolt_counts().0, 1);
        let stamp = live.body_stamp();
        let rng = live.cosmetic().clone();
        let size = (2400, 1600);
        s.resize(size, Scale::fit(100, size));
        s.begin_frame();
        s.update_marks();
        s.end_frame();
        let live = s.loaded.live.as_ref().unwrap();
        assert_eq!(live.body_stamp(), stamp);
        assert_eq!(live.cosmetic(), &rng);
        assert!(live.objects_view_stale());
        let new = s.view();
        assert!((new.origin.0..new.origin.0 + new.size.0 as i32).contains(&x));
        assert!((new.origin.1..new.origin.1 + new.size.1 as i32).contains(&y));
        assert!(
            drawn(s, Group::Status),
            "the enlarged view shows the bracket"
        );
        assert!(
            drawn(s, Group::Vehicles),
            "the kept frame supplies its body"
        );

        s.paused = false;
        s.focused = true;
        s.begin_frame();
        s.update_marks();
        s.end_frame();
        let live = s.loaded.live.as_ref().unwrap();
        assert_ne!(live.body_stamp(), stamp);
        assert_ne!(live.cosmetic(), &rng, "the visible bolt needs shape draws");
        assert!(!live.objects_view_stale());
        assert!(drawn(s, Group::Status) && drawn(s, Group::Vehicles));

        // spec: S-0316 claims 5 and 9. A camera jump within the same
        // network tick reuses the already drawn bolt.
        let rng = live.cosmetic().clone();
        let size = (800, 600);
        s.resize(size, Scale::fit(100, size));
        s.with_live(|live, inputs, scene| live.redraw(inputs, scene));
        let small = s.view();
        s.scroll((1000, 0));
        assert!(s.view().origin.0 - small.origin.0 > 384);
        s.update_marks();
        let live = s.loaded.live.as_ref().unwrap();
        assert_eq!(live.cosmetic(), &rng);
        assert!(!live.objects_view_stale());
    }
}

/// spec: S-0214 claim 35 (e), S-0111 claim 3. After a jump beyond the
/// scroll cushion the hover, cursor and hit test share the new scene.
#[test]
fn a_camera_jump_picks_once_after_rebuilding_the_bodies() {
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    // spec: S-0214 claim 35 (e). No hover lookup during an order block.
    super::access_tests::steps(&mut c, 400, |c| {
        !glasnost_sim::orders::blocked(session(c).play.world())
    });
    let s = c.session.as_mut().unwrap();
    s.focused = true;
    s.set_test_cursor(504, (8, 8));
    s.scroll((-5000, -5000));
    s.with_live(|live, inputs, scene| live.redraw(inputs, scene));
    let before = s.loaded.live.as_ref().unwrap().body_stamp();
    s.scroll((5000, 5000));
    let map = s.map_rect();
    let p = Point::new(map.x + map.w / 2, map.y + map.h / 2);
    s.pointer_moved(p);
    s.pick_work = (0, 0);
    s.begin_frame();
    s.update_marks();
    assert_ne!(s.loaded.live.as_ref().unwrap().body_stamp(), before);
    assert_eq!(s.pick_work, (1, 1));
    s.update_cursor(&mut c.painter);
    let _ = s.under(p);
    assert_eq!(s.pick_work, (1, 1));
    s.end_frame();
}

/// spec: S-0110 claims 3, 5, 7 and 9. A reload with the same pixels
/// and offsets keeps the light and shares the newly loaded images.
#[test]
fn kept_light_adopts_equal_cover_images_after_reload() {
    use crate::mapview::cover::ShroudKey;
    use glasnost_render::shroud::FULL_COVER;
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let s = session_mut(&mut c);
    s.loaded.covers = shroud_sprite();
    let mut key = ShroudKey::default();
    let state = s.shroud_state(&s.view());
    assert!(!s.refresh_light_art(&mut key));
    s.update_shroud_inputs(&mut key, state, s.light_glows());
    s.loaded.covers = shroud_sprite();
    let shares_images = |key: &ShroudKey| {
        let kept = &key.cover_art.shroud.as_ref().unwrap().frames;
        let loaded = &s.loaded.covers.shroud.as_ref().unwrap().frames;
        kept.iter()
            .zip(loaded)
            .all(|(a, b)| std::ptr::eq(a.as_ref().unwrap().image(), b.as_ref().unwrap().image()))
    };
    assert!(!shares_images(&key));
    assert!(s.refresh_light_art(&mut key) && s.shroud_inputs_match(&mut key, &state));
    assert!(shares_images(&key));
    assert!(s.refresh_light_art(&mut key));

    // The image is still shared, but moving it changes the light.
    s.loaded.covers.shroud.as_mut().unwrap().frames[usize::from(FULL_COVER)]
        .as_mut()
        .unwrap()
        .x += 1;
    assert!(!s.refresh_light_art(&mut key));
}

/// spec: S-0110 claims 3, 5 and 9. Identical cover indices can name
/// different art, both in place and after replacing the sprite during a pan.
#[test]
fn kept_light_follows_changed_cover_images_even_when_the_indices_match() {
    use glasnost_fmt::image::IndexedImage;
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    use glasnost_render::shroud::FULL_COVER;
    let Some(g) = gpu_device() else { return };
    let (device, queue) = (g.device, g.queue);
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let s = session_mut(&mut c);
    s.loaded.covers = shroud_sprite();
    draw_lit_ground(s);
    let covers = s.shroud_covers();
    assert!(covers.iter().any(|c| c.shroud == FULL_COVER));
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    let field = battlefield(c.size.0, session(&c).map_rect());
    let first = field(&gpu_frame(&device, &queue, &mut kept, &mut c));
    kept.take_stats();
    let s = session_mut(&mut c);
    s.loaded.covers.shroud.as_mut().unwrap().frames[usize::from(FULL_COVER)]
        .as_mut()
        .unwrap()
        .set_image(IndexedImage::new(60, 30, vec![220; 1800]).unwrap());
    assert_eq!(covers, s.shroud_covers());
    let changed = field(&gpu_frame(&device, &queue, &mut kept, &mut c));
    assert_eq!(kept.take_stats().map.light_uploads, 1);
    assert!(first != changed);
    let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    assert!(changed == field(&gpu_frame(&device, &queue, &mut fresh, &mut c)));

    let s = session_mut(&mut c);
    let origin = s.view().origin;
    s.loaded.covers = shroud_sprite();
    s.scroll((19, 9));
    assert_ne!(origin, s.view().origin);
    // A scroll may rebuild the scene. Put the lit test surface back.
    let _ = c.frame();
    draw_lit_ground(session_mut(&mut c));
    let moved = field(&gpu_frame(&device, &queue, &mut kept, &mut c));
    assert_ne!(kept.take_stats().map.light_uploads, 0);
    assert!(moved != changed);
    let mut fresh = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    assert!(moved == field(&gpu_frame(&device, &queue, &mut fresh, &mut c)));
    assert!(!c.cpu_map);
}

/// spec: S-0110 claims 3, 5 and 7, Import mapping. A pan through an
/// explored area or missing cover art still draws the map, but the
/// default light texture stays as it is.
#[test]
fn scrolling_default_light_needs_no_more_alpha_uploads() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    let Some(g) = gpu_device() else { return };
    let (device, queue) = (g.device, g.queue);
    let mut c = client((800, 600), 100);
    start_by_keyboard_with(&mut c, fixture::rules());
    let s = session_mut(&mut c);
    let me = s.play.me();
    s.play.game.world.houses[usize::from(me.0)].econ.setup.dummy = true;
    s.loaded.covers = shroud_sprite();
    let mut kept = crate::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    gpu_frame(&device, &queue, &mut kept, &mut c);
    kept.take_stats();
    for (dx, explored, piece) in [
        (31, true, Some(0)),
        (-23, false, None),
        (17, false, Some(127)),
    ] {
        let s = session_mut(&mut c);
        s.play.game.world.houses[usize::from(me.0)].econ.setup.dummy = explored;
        if !explored {
            s.loaded.covers = piece.map_or_else(Default::default, shroud_sprite_with_full);
        }
        let origin = s.view().origin;
        s.scroll((dx, 0));
        assert_ne!(origin, s.view().origin);
        assert!(!s.shroud_covers().is_empty());
        assert!(s.light_alpha().iter().all(|&a| a == 127));
        gpu_frame(&device, &queue, &mut kept, &mut c);
        let stats = kept.take_stats();
        assert!(stats.map.passes > 0);
        assert_eq!(
            stats.map.light_uploads, 0,
            "explored {explored}, full piece {piece:?}"
        );
    }
    assert!(!c.cpu_map);
}

/// design: watch mode. A refresh with exactly the same applied sight
/// can keep the covers. A change to one sight bit must invalidate them.
#[test]
fn stationary_fog_watch_compares_sight_across_refreshes() {
    use crate::mapview::cover::ShroudKey;
    use glasnost_sim::econ::shroud::Applied;
    use glasnost_ui::watch::{Action, Vision};
    let mut c = client((800, 600), 100);
    super::watch_tests::start_watch(&mut c);
    let s = session_mut(&mut c);
    let house = glasnost_ui::watch::players(s.play.world()).next().unwrap();
    s.watch_action(Action::Profile(house), None);
    s.watch_action(Action::Vision(Vision::Fog), None);
    let mut key = ShroudKey::default();
    let view = s.view();
    s.update_shroud_inputs(&mut key, s.shroud_state(&view), s.light_glows());
    let previous = key.sight_active.clone().unwrap();
    assert!(s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
    // Refresh through a tick in which no object changes its coverage.
    assert!(s.step_by(|game| {
        game.world.tick += 1;
        true
    }));
    assert_eq!(s.view(), view);
    let mut current = ShroudKey::default();
    s.update_shroud_inputs(&mut current, s.shroud_state(&view), s.light_glows());
    let refreshed = current.sight_active.as_ref().unwrap();
    assert!(!Arc::ptr_eq(&previous, refreshed));
    assert!(s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
    assert!(Arc::ptr_eq(key.sight_active.as_ref().unwrap(), refreshed));
    let w = &mut s.play.game.world;
    let at = w
        .cells
        .grid
        .iter()
        .map(|(c, _)| w.cells.idx(c).unwrap())
        .find(|&i| (key.sight_active.as_ref().unwrap()[i / 64] >> (i % 64)) & 1 == 0)
        .expect("an unseen cell");
    let obj = w
        .objects
        .values_mut()
        .find(|o| o.owner == Some(house))
        .unwrap();
    obj.econ.sight.sight = Some(Applied {
        owner: Some(house),
        houses: vec![house],
        cells: vec![at as u32],
    });
    assert!(s.step_by(|game| {
        game.world.tick += 1;
        true
    }));
    assert!(!s.shroud_inputs_match(&mut key, &s.shroud_state(&view)));
}

/// design: render (#118, #119). Time just the light lap of offscreen
/// frames. Swap two S-0409 exploration states without advancing a tick, so
/// the only GPU map upload after warmup is the S-0110 light change.
#[test]
#[ignore = "timing probe, run in release with --ignored --nocapture"]
fn probe_frame_light() {
    use glasnost_render::offscreen::OFFSCREEN_FORMAT;
    use glasnost_ui::watch::{Action, Vision};

    let g = glasnost_render::gpu::shared_device().expect("a GPU for the timing probe");
    for mode in ["still", "reveal", "watch"] {
        let mut c = client((800, 600), 100);
        if mode == "watch" {
            super::watch_tests::start_watch(&mut c);
            let s = session_mut(&mut c);
            let h = glasnost_ui::watch::players(s.play.world()).next().unwrap();
            s.watch_action(Action::Profile(h), None);
            s.watch_action(Action::Vision(Vision::Fog), None);
            assert!(s.shroud_covers().iter().any(|c| c.fog.is_some()));
        } else {
            start_by_keyboard_with(&mut c, fixture::rules());
        }
        let s = session_mut(&mut c);
        s.loaded.covers = shroud_sprite();
        draw_lit_ground(s);
        let mut patch = if mode == "reveal" {
            let h = s.play.me();
            let w = &mut s.play.game.world;
            let pos = w
                .objects
                .values()
                .find(|o| o.kind == Kind::Vehicle && o.owner == Some(h) && o.on_map)
                .unwrap()
                .pos;
            let i = usize::from(h.0);
            let old = w.econ.shroud.houses[i].as_ref().unwrap().marks.clone();
            glasnost_sim::econ::shroud::area_reveal(w, h, pos, 2);
            Some((i, old))
        } else {
            None
        };
        let size = s.view().size;
        let mut draw = crate::game::GpuDraw::new(&g.device, OFFSCREEN_FORMAT);
        draw.lap_clock = Some(crate::game::bench::now);
        let mut times = Vec::new();
        let mut bytes = 0u64;
        let mut writes = 0;
        for i in 0..68 {
            if let Some((index, marks)) = &mut patch {
                let w = &mut session_mut(&mut c).play.game.world;
                std::mem::swap(
                    &mut w.econ.shroud.houses[*index].as_mut().unwrap().marks,
                    marks,
                );
            }
            gpu_frame(&g.device, &g.queue, &mut draw, &mut c);
            let stats = draw.take_stats().map;
            if i >= 4 {
                times.push(draw.laps.light * 1000.0);
                bytes += stats.upload_bytes;
                writes += stats.light_uploads;
            }
        }
        assert!(!c.cpu_map);
        assert_eq!(writes > 0, mode == "reveal");
        times.sort_by(f64::total_cmp);
        println!(
            "light {mode} {size:?}: {:.3} us median, {} writes, {} map bytes/frame",
            times[times.len() / 2],
            writes,
            bytes / times.len() as u64
        );
    }
}
