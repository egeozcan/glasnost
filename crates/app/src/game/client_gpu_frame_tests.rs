//! The battlefield drawn on the GPU through the window's path (`GpuDraw`)
//! on synthetic data (invented rules and map, `glasnost_ai::fixture`, and
//! an invented image): a frame whose scene, view, filter and light did not
//! change keeps the battlefield it drew last, and each kind of change draws
//! it anew, as a drawer made for that frame alone does (design: render
//! (#112)). Needs a GPU adapter (software is fine); skipped without one
//! unless `GLASNOST_REQUIRE_GPU=1`.

use super::access_tests::{client, own, session, session_mut, start_by_keyboard};
use super::*;
use crate::game::window::{AtlasRetired, GpuDraw, MAX_INFLIGHT_RETRIES};
use glasnost_fmt::image::IndexedImage;
use glasnost_render::compose::{DepthTest, Paint, Profile};
use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};
use glasnost_render::scene::{Group, Item, ItemDepth};
use glasnost_render::{gpu, wgpu};
use glasnost_sim::rules::Kind;

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let required = std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1");
    match gpu::shared_device() {
        Ok(g) => Some((g.device, g.queue)),
        Err(gpu::SharedGpuError::NoAdapter(e)) if !required => {
            eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
            None
        }
        Err(gpu::SharedGpuError::NoAdapter(e)) => panic!("GLASNOST_REQUIRE_GPU=1 but {e}"),
        Err(e) => panic!("device opens: {e}"),
    }
}

/// One frame through `draw`: the picture (RGBA, the client's size) and the
/// drawer's counts for it.
fn frame(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    draw: &mut GpuDraw,
    c: &mut Client,
) -> (Vec<u8>, crate::game::DrawStats) {
    let size = (c.size.0 as u32, c.size.1 as u32);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("test frame"),
    });
    draw.prepare(device, queue, c, size, &mut encoder);
    queue.submit([encoder.finish()]);
    let rgba = render_rgba(device, queue, size.0, size.1, |pass| draw.draw(pass));
    assert!(!c.cpu_map, "the GPU battlefield did not fail");
    (rgba, draw.take_stats())
}

/// The same frame through a drawer made for it alone.
fn fresh(device: &wgpu::Device, queue: &wgpu::Queue, c: &mut Client) -> Vec<u8> {
    let mut draw = GpuDraw::new(device, OFFSCREEN_FORMAT);
    c.painter.dirty = true;
    frame(device, queue, &mut draw, c).0
}

/// The battlefield's pixels of a picture of the client's size.
fn battlefield(c: &Client, rgba: &[u8]) -> Vec<u8> {
    let m = session(c).map_rect();
    let w = c.size.0;
    let mut out = Vec::new();
    for y in m.y..m.y + m.h {
        let at = ((y * w + m.x) * 4) as usize;
        out.extend_from_slice(&rgba[at..at + (m.w * 4) as usize]);
    }
    out
}

/// An invented image of `w` × `h` with indices from `seed`.
fn image(w: u32, h: u32, seed: u8) -> IndexedImage {
    let px = (0..h)
        .flat_map(|y| (0..w).map(move |x| (u32::from(seed) + x * 3 + y * 5) as u8 | 1))
        .collect();
    IndexedImage::new(w, h, px).unwrap()
}

/// An invented image drawn over the view's top left part with every pixel
/// painted, on an invented palette row; returns the image's index.
fn invented_item(s: &mut Session, at: (i32, i32), seed: u8) -> u32 {
    let o = s.view().origin;
    let scene = s.scene_mut();
    let row = scene.add_row(std::array::from_fn(|i| {
        (i as u16)
            .wrapping_mul(97)
            .wrapping_add(u16::from(seed) * 1000)
    }));
    let id = scene.add_image(image(48, 40, seed));
    scene.items.push(Item {
        image: id,
        x: o.0 + at.0,
        y: o.1 + at.1,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(row),
        group: Group::Effects,
        provisional: false,
        object: None,
        stack: None,
    });
    id
}

/// design: render (#112): an unchanged frame records no battlefield and shows the one drawn
/// last; a rewritten image, an added item, a moved view, a new selection (the marks' redraw
/// between ticks), a tick and a resized window each draw it anew, as a fresh drawer does, and
/// the frame after is kept again.
#[test]
fn an_unchanged_frame_keeps_the_battlefield_and_a_change_draws_it_anew() {
    use crate::mapview::combat::{BRACKET_SPRITE, OVERLAY_PALETTE, PIP_SPRITE};
    use glasnost_fmt::shp::{ShpWriter, WriteFrame};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let unit = own(&c, Kind::Vehicle)[0];
    let s = session_mut(&mut c);
    // A selected unit's bracket and pips (S-0111 claim 3), as in the play notes' tests.
    let sprite = |frames: usize, (w, h): (u32, u32)| {
        ShpWriter {
            width: w as u16,
            height: h as u16,
            frames: (0..frames)
                .map(|_| WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(w, h, vec![1; (w * h) as usize]).unwrap(),
                    compression: 1,
                })
                .collect(),
        }
        .write()
    };
    s.loaded.assets.insert(PIP_SPRITE, sprite(21, (4, 4)));
    s.loaded.assets.insert(BRACKET_SPRITE, sprite(2, (36, 10)));
    s.loaded.assets.insert(OVERLAY_PALETTE, vec![0; 768]);
    let first = invented_item(s, (60, 60), 1);
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    // The first frames settle what a game's start leaves to the first frame.
    for _ in 0..2 {
        frame(&device, &queue, &mut kept, &mut c);
    }
    let (mut last, stats) = frame(&device, &queue, &mut kept, &mut c);
    assert_eq!(
        stats.map.passes, 0,
        "an unchanged frame records no battlefield"
    );
    let want = fresh(&device, &queue, &mut c);
    assert_eq!(
        battlefield(&c, &last),
        battlefield(&c, &want),
        "an unchanged frame shows the battlefield drawn last"
    );
    type Change = (&'static str, bool, Box<dyn Fn(&mut Client)>);
    let changes: Vec<Change> = vec![
        (
            "an image rewritten",
            true,
            Box::new(move |c| {
                let s = session_mut(c);
                assert!(s.scene_mut().replace_image(first, image(48, 40, 77)));
            }),
        ),
        (
            "an item added",
            true,
            Box::new(|c| {
                invented_item(session_mut(c), (200, 120), 2);
            }),
        ),
        (
            "the view moved",
            true,
            Box::new(|c| {
                // The centre is limited to the map (S-0101 claim 8): a step that it allows.
                let s = session_mut(c);
                let (x, y) = s.centre();
                let moved = [
                    (24, 12),
                    (-24, -12),
                    (24, -12),
                    (-24, 12),
                    (24, 0),
                    (-24, 0),
                ]
                .into_iter()
                .any(|(dx, dy)| {
                    s.set_centre((x + dx, y + dy));
                    s.centre() != (x, y)
                });
                assert!(moved, "the view moves");
            }),
        ),
        (
            "a unit selected",
            false,
            Box::new(move |c| session_mut(c).play.selection = vec![unit]),
        ),
        ("a tick", false, Box::new(|c| session_mut(c).step())),
        (
            "the window resized",
            false,
            Box::new(|c| c.resize((720, 560))),
        ),
    ];
    for (what, shows, change) in changes {
        change(&mut c);
        let (got, stats) = frame(&device, &queue, &mut kept, &mut c);
        assert!(
            stats.map.passes > 0,
            "{what}: the battlefield is drawn anew"
        );
        let want = fresh(&device, &queue, &mut c);
        assert_eq!(
            battlefield(&c, &got),
            battlefield(&c, &want),
            "{what}: as a fresh drawer draws it"
        );
        if shows {
            assert_ne!(got, last, "{what}: the picture changed");
        }
        let (again, stats) = frame(&device, &queue, &mut kept, &mut c);
        assert_eq!(stats.map.passes, 0, "{what}: the frame after is kept");
        assert_eq!(again, got, "{what}: and shows the same");
        last = got;
    }
}

/// The frame after a change is drawn anew as a fresh drawer draws it, and
/// the frame after that is kept and shows the same.
fn drawn_anew_then_kept(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    kept: &mut GpuDraw,
    c: &mut Client,
    what: &str,
) {
    let (got, stats) = frame(device, queue, kept, c);
    assert!(
        stats.map.passes > 0,
        "{what}: the battlefield is drawn anew"
    );
    let want = fresh(device, queue, c);
    assert_eq!(
        battlefield(c, &got),
        battlefield(c, &want),
        "{what}: as a fresh drawer draws it"
    );
    let (again, stats) = frame(device, queue, kept, c);
    assert_eq!(stats.map.passes, 0, "{what}: the frame after is kept");
    assert_eq!(again, got, "{what}: and shows the same");
}

/// One frame prepared and then dropped, as the window's frame is when it
/// gets no surface texture: its encoder is neither submitted nor its
/// frame drawn.
fn dropped(device: &wgpu::Device, queue: &wgpu::Queue, draw: &mut GpuDraw, c: &mut Client) {
    let size = (c.size.0 as u32, c.size.1 as u32);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("dropped frame"),
    });
    draw.prepare(device, queue, c, size, &mut encoder);
    drop(encoder);
}

/// design: render (#521): a frame dropped before it is drawn (no surface texture) leaves the
/// target without the battlefield it recorded, so the next frame with the same scene, view and
/// filter draws it again, as a fresh drawer does, and the frame after that is kept: after a
/// change to the scene, and after a resize, whose new target holds nothing yet.
#[test]
fn a_dropped_frame_leaves_the_battlefield_to_the_next() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    invented_item(session_mut(&mut c), (60, 60), 1);
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    // The first frames settle what a game's start leaves to the first frame.
    for _ in 0..2 {
        frame(&device, &queue, &mut kept, &mut c);
    }
    invented_item(session_mut(&mut c), (200, 120), 2);
    dropped(&device, &queue, &mut kept, &mut c);
    drawn_anew_then_kept(&device, &queue, &mut kept, &mut c, "an item added, dropped");
    c.resize((720, 560));
    dropped(&device, &queue, &mut kept, &mut c);
    drawn_anew_then_kept(&device, &queue, &mut kept, &mut c, "a resize, dropped");
}

/// design: render (#112, #478): a view without shroud covers (a watch game) keeps an unchanged
/// battlefield as a view with covers does; a tick draws it anew and the frame after is kept
/// again. A played view whose covers go away (no light to keep) draws it anew once, then keeps it.
#[test]
fn a_view_without_covers_keeps_an_unchanged_battlefield() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    super::watch_tests::start_watch(&mut c);
    assert_eq!(session(&c).play.local, None, "a watch game");
    assert!(session(&c).shroud_covers().is_empty(), "no covers");
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    for _ in 0..2 {
        frame(&device, &queue, &mut kept, &mut c);
    }
    let (last, stats) = frame(&device, &queue, &mut kept, &mut c);
    assert_eq!(
        stats.map.passes, 0,
        "an unchanged watched frame records no battlefield"
    );
    let want = fresh(&device, &queue, &mut c);
    assert_eq!(
        battlefield(&c, &last),
        battlefield(&c, &want),
        "an unchanged watched frame shows the battlefield drawn last"
    );
    session_mut(&mut c).step();
    drawn_anew_then_kept(&device, &queue, &mut kept, &mut c, "a watched tick");

    // A played view with covers, then without them.
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    assert!(
        !session(&c).shroud_covers().is_empty(),
        "a played view has covers"
    );
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    for _ in 0..3 {
        frame(&device, &queue, &mut kept, &mut c);
    }
    session_mut(&mut c).play.local = None;
    assert!(
        session(&c).shroud_covers().is_empty(),
        "the covers went away"
    );
    drawn_anew_then_kept(&device, &queue, &mut kept, &mut c, "the covers gone");
}

// design: watch mode. Changes of viewpoint in one tick must invalidate
// the kept battlefield and radar together. Exercise covered pans too.
#[test]
fn watch_zoom_and_vision_match_a_new_gpu_drawer_before_the_next_tick() {
    use glasnost_ui::watch::{Action, Vision};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((805, 605), 125);
    super::watch_tests::start_watch(&mut c);
    let houses: Vec<_> = glasnost_ui::watch::players(session(&c).play.world()).collect();
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    c.new_device();
    frame(&device, &queue, &mut kept, &mut c);
    for action in [
        Action::ZoomOut,
        Action::ZoomOut,
        Action::ZoomOut,
        Action::Profile(houses[0]),
        Action::Vision(Vision::Fog),
        Action::Home,
        Action::Cycle(true),
        Action::Vision(Vision::All),
        Action::Vision(Vision::Player),
        Action::Overview,
        Action::ResetZoom,
    ] {
        let s = session_mut(&mut c);
        s.watch_action(action, None);
        if action == Action::Home {
            s.scroll((17, 9));
        }
        let (got, _) = frame(&device, &queue, &mut kept, &mut c);
        c.new_device();
        let want = fresh(&device, &queue, &mut c);
        assert!(got == want, "{action:?} left stale pixels");
        let (again, stats) = frame(&device, &queue, &mut kept, &mut c);
        assert_eq!(stats.map.passes, 0, "{action:?} didn't keep the frame");
        assert!(again == got, "{action:?} not stable");
    }
}

/// Builds a synthetic 2× HD vehicle-destroyed effect sheet so `has_hd_map_art()`
/// is active on a synthetic session.
fn synthetic_hd_effect_sheet() -> crate::art::Sheet {
    use crate::art::EffectGrid;
    let mut fx_img = image::RgbaImage::new(8, 8);
    for y in 0..8u32 {
        for x in 0..8u32 {
            fx_img.put_pixel(
                x,
                y,
                image::Rgba([(x * 30 + 10) as u8, (y * 30 + 10) as u8, 220, 255]),
            );
        }
    }
    let mut fx_png = std::io::Cursor::new(Vec::new());
    fx_img
        .write_to(&mut fx_png, image::ImageFormat::Png)
        .unwrap();
    let grid: EffectGrid =
        serde_json::from_str(r#"{"file":"fx.png","columns":1,"rows":1,"scale":2}"#).unwrap();
    grid.decode(fx_png.get_ref()).unwrap()
}

/// Renders one frame at the client's physical display factor (`size * factor`).
fn draw_phys(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    draw: &mut GpuDraw,
    c: &mut Client,
) -> (Vec<u8>, crate::game::DrawStats) {
    let f = c.display().factor.max(1) as u32;
    let view = (c.size.0 as u32, c.size.1 as u32);
    let phys = (view.0 * f, view.1 * f);
    draw.set_screen(f, phys);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("hd frame"),
    });
    draw.prepare(device, queue, c, view, &mut encoder);
    queue.submit([encoder.finish()]);
    let rgba = render_rgba(device, queue, phys.0, phys.1, |pass| draw.draw(pass));
    (rgba, draw.take_stats())
}

/// Renders one physical-resolution frame through a brand-new `GpuDraw`.
fn fresh_phys(device: &wgpu::Device, queue: &wgpu::Queue, c: &mut Client) -> Vec<u8> {
    let mut draw = GpuDraw::new(device, OFFSCREEN_FORMAT);
    c.new_device();
    draw_phys(device, queue, &mut draw, c).0
}

/// Prepares one physical-resolution frame and drops its encoder unsubmitted.
fn dropped_phys(device: &wgpu::Device, queue: &wgpu::Queue, draw: &mut GpuDraw, c: &mut Client) {
    let f = c.display().factor.max(1) as u32;
    let view = (c.size.0 as u32, c.size.1 as u32);
    let phys = (view.0 * f, view.1 * f);
    draw.set_screen(f, phys);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("dropped hd frame"),
    });
    draw.prepare(device, queue, c, view, &mut encoder);
    drop(encoder);
}

/// Injects an `S=2` HD RGBA sprite (`w*2` × `h*2` physical pixels, `w` × `h`
/// logical pixels) with distinct adjacent physical subpixels at `offset` inside
/// the current view origin.
fn add_hd_2x_rgba_item(s: &mut Session, offset: (i32, i32), logical: (u32, u32), seed: u8) -> u32 {
    let o = s.view().origin;
    let pw = logical.0 * 2;
    let ph = logical.1 * 2;
    let row = s.scene_mut().add_row([0; 256]);
    let mut rgba = Vec::with_capacity((pw * ph * 4) as usize);
    for y in 0..ph {
        for x in 0..pw {
            rgba.extend_from_slice(&[
                ((x * 70 + u32::from(seed) * 19 + 15) & 0xff) as u8,
                ((y * 70 + u32::from(seed) * 31 + 15) & 0xff) as u8,
                240u8.wrapping_sub(seed.wrapping_mul(17)),
                255,
            ]);
        }
    }
    let id = s
        .scene_mut()
        .add_rgba_scaled(pw, ph, 2, rgba, None)
        .unwrap();
    s.scene_mut().items.push(Item {
        image: id,
        x: o.0 + offset.0,
        y: o.1 + offset.1,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(row),
        group: Group::Effects,
        provisional: false,
        object: None,
        stack: None,
    });
    id
}

#[test]
fn hd_layout_first_density_selection_network_suppression_and_gpu_cpu_roundtrip() {
    use crate::game::window::fit_cpu_rgba_to_limit;
    let Some((device, queue)) = device() else {
        return;
    };

    let hd_sheet = synthetic_hd_effect_sheet();

    // 1. Round 3 P0 regression check: observer desktop -> compact layout switch at 2048px limit.
    // Desktop logical (1100, 550): observer sidebar reduces map width to <= 1024 so 2x fits 2048.
    let mut c = client((1100, 550), 100);
    super::watch_tests::start_watch(&mut c);
    c.cpu_map = false;
    c.set_window((2200, 1100), 2.0);
    {
        let s = session_mut(&mut c);
        s.loaded
            .live
            .as_mut()
            .unwrap()
            .set_vehicle_effect(hd_sheet.clone());
    }
    let _ = c.prepare_frame_with_limit(Some(2048));
    let s1 = session(&c).render_scale();
    let v1 = session(&c).view();
    assert_eq!(
        s1, 2,
        "desktop observer map {}x{} should fit 2x within 2048",
        v1.size.0, v1.size.1
    );
    assert!(
        v1.size.0 <= 1024 && v1.size.0 * s1 <= 2048 && v1.size.1 * s1 <= 2048,
        "initial observer layout {}x{} @ {}x must fit 2048",
        v1.size.0,
        v1.size.1,
        s1
    );

    // Shrink height from 550 -> 400 logical at host_scale 2.0 -> triggers compact full-width map
    // (width 1100 > 1024), so 2x > 2048 must clamp down to s2 == 1.
    c.set_window((2200, 800), 2.0);
    let _ = c.prepare_frame_with_limit(Some(2048));
    let s2 = session(&c).render_scale();
    let v2 = session(&c).view();
    assert_eq!(
        s2, 1,
        "compact full-width observer map {}x{} must clamp to 1x within 2048",
        v2.size.0, v2.size.1
    );
    assert!(
        v2.size.0 > 1024 && v2.size.0 * s2 <= 2048 && v2.size.1 * s2 <= 2048,
        "post-compact-switch layout {}x{} @ {}x must fit 2048",
        v2.size.0,
        v2.size.1,
        s2
    );

    // 2. Paused and unfocused network suppression keep pending density gated
    //    and isolated from `owes_frame()` until both active and focused.
    let mut net_c = client((800, 600), 100);
    start_by_keyboard(&mut net_c);
    net_c.cpu_map = false;
    net_c.set_window((1600, 1200), 2.0);
    {
        let s = session_mut(&mut net_c);
        s.loaded
            .live
            .as_mut()
            .unwrap()
            .set_vehicle_effect(hd_sheet.clone());
        s.network = true;
        s.paused = true;
        s.focused = true;
    }
    let _ = net_c.prepare_frame_with_limit(Some(4096));
    assert_eq!(session(&net_c).render_scale(), 2);
    {
        let live = session(&net_c).loaded.live.as_ref().unwrap();
        assert!(
            live.density_stale(),
            "paused network session must defer density redraw"
        );
        assert!(
            !live.owes_frame(),
            "pending density alone must not trigger owes_frame()"
        );
    }
    // Unpause while unfocused: unfocused network suppression must STILL defer density redraw.
    {
        let s = session_mut(&mut net_c);
        s.paused = false;
        s.focused = false;
    }
    let _ = net_c.prepare_frame_with_limit(Some(4096));
    {
        let live = session(&net_c).loaded.live.as_ref().unwrap();
        assert!(
            live.density_stale(),
            "unfocused network session must defer density redraw"
        );
        assert!(
            !live.owes_frame(),
            "unfocused pending density must remain isolated from owes_frame()"
        );
    }
    // Regain focus: pending density redraw is now consumed cleanly.
    session_mut(&mut net_c).focused = true;
    let _ = net_c.prepare_frame_with_limit(Some(4096));
    assert!(
        !session(&net_c)
            .loaded
            .live
            .as_ref()
            .unwrap()
            .density_stale(),
        "focused unpaused network session must consume pending density"
    );

    // 3. Density-only transition (1x -> 2x -> 1x), kept S=2 frame subpixels,
    //    and GPU -> CPU -> GPU ownership roundtrip.
    let mut hd_c = client((800, 600), 100);
    start_by_keyboard(&mut hd_c);
    hd_c.cpu_map = false;
    hd_c.set_window((1600, 1200), 2.0);
    {
        let s = session_mut(&mut hd_c);
        s.play.local = None; // Uncover the battlefield so shroud does not mask test pixels.
        s.loaded.live.as_mut().unwrap().set_vehicle_effect(hd_sheet);
    }
    let mut draw = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    // Settle the initial density=2 redraw first so subsequent manual scene injection stays intact.
    let _ = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(session(&hd_c).render_scale(), 2);
    add_hd_2x_rgba_item(session_mut(&mut hd_c), (40, 40), (2, 2), 0);
    let (pic2x, stats_2x_drawn) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(session(&hd_c).render_scale(), 2);
    assert!(stats_2x_drawn.map.passes >= 1);
    // Distinct 2x physical subpixels inside the 4x4 physical region at logical (40,40) -> phys (80,80).
    let pw = (hd_c.size.0 as usize) * 2;
    let map = session(&hd_c).map_rect();
    let px = ((map.x + 40) * 2) as usize;
    let py = ((map.y + 40) * 2) as usize;
    let p00 = &pic2x[(py * pw + px) * 4..(py * pw + px) * 4 + 3];
    let p10 = &pic2x[(py * pw + px + 1) * 4..(py * pw + px + 1) * 4 + 3];
    assert_ne!(
        p00, p10,
        "2x physical render must resolve distinct subpixels"
    );

    // Kept frame (`passes == 0`) at S = 2 must preserve distinct physical subpixels.
    let (pic2x_kept, stats_kept) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(stats_kept.map.passes, 0, "unchanged S=2 frame must be kept");
    assert_eq!(pic2x_kept, pic2x);
    let k00 = &pic2x_kept[(py * pw + px) * 4..(py * pw + px) * 4 + 3];
    let k10 = &pic2x_kept[(py * pw + px + 1) * 4..(py * pw + px + 1) * 4 + 3];
    assert_ne!(
        k00, k10,
        "kept S=2 frame must still resolve distinct physical subpixels"
    );

    // Density-only transition: same logical size (800x600) at 1x vs 2x invalidates MapDrawn.
    hd_c.resize((800, 600));
    let (_, stats_1x) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(session(&hd_c).render_scale(), 1);
    assert!(stats_1x.map.passes >= 1);
    hd_c.set_window((1600, 1200), 2.0);
    let (_, stats_back_to_2x) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(session(&hd_c).render_scale(), 2);
    assert!(
        stats_back_to_2x.map.passes >= 1,
        "1x -> 2x density transition must redraw the battlefield"
    );

    // GPU -> CPU -> GPU roundtrip restores MAP_IMAGE ownership cleanly.
    let (pic_gpu_before, _) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    hd_c.cpu_map = true;
    let _ = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(
        session(&hd_c).render_scale(),
        1,
        "CPU fallback must keep render_scale at 1"
    );
    hd_c.cpu_map = false;
    let (pic_gpu_after, stats_after) = draw_phys(&device, &queue, &mut draw, &mut hd_c);
    assert_eq!(session(&hd_c).render_scale(), 2);
    assert!(stats_after.map.passes >= 1);
    assert_eq!(pic_gpu_before, pic_gpu_after);

    // 4. Bounded 1x CPU fallback clamps oversized buffers to <= max_tex and handles zero dims.
    let (bw, bh, buf) = fit_cpu_rgba_to_limit(4096, 1024, vec![42; 4096 * 1024 * 4], 2048);
    assert_eq!((bw, bh), (2048, 512));
    assert_eq!(buf.len(), (bw * bh * 4) as usize);
    assert_eq!(
        fit_cpu_rgba_to_limit(0, 100, Vec::new(), 2048),
        (0, 0, Vec::new())
    );
    assert_eq!(
        fit_cpu_rgba_to_limit(100, 0, Vec::new(), 2048),
        (0, 0, Vec::new())
    );
}

/// Dropped-encoder recovery with density switch and queued HD 2x RGBA uploads /
/// atlas repack: dropping an unsubmitted encoder never corrupts subsequent
/// rendering, matches a fresh `GpuDraw`, resolves distinct 2x physical
/// subpixels, and keeps the next frame (`passes == 0`) with those subpixels
/// intact.
#[test]
fn a_dropped_hd_frame_with_density_switch_and_rgba_uploads_recovers_cleanly() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    c.cpu_map = false;
    c.resize((800, 600));
    {
        let s = session_mut(&mut c);
        s.play.local = None;
        s.loaded
            .live
            .as_mut()
            .unwrap()
            .set_vehicle_effect(synthetic_hd_effect_sheet());
    }
    let mut kept = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    // Settle at S = 1 first.
    for _ in 0..2 {
        let _ = draw_phys(&device, &queue, &mut kept, &mut c);
    }
    assert_eq!(session(&c).render_scale(), 1);

    // 1. Switch 1x -> 2x and drop the encoder unsubmitted.
    c.set_window((1600, 1200), 2.0);
    dropped_phys(&device, &queue, &mut kept, &mut c);
    assert_eq!(session(&c).render_scale(), 2);

    // Next frame must draw anew, match a fresh drawer, and then be kept.
    let (got_switch, stats_switch) = draw_phys(&device, &queue, &mut kept, &mut c);
    assert!(
        stats_switch.map.passes >= 1,
        "dropped 1x->2x switch must redraw on next frame"
    );
    let want_switch = fresh_phys(&device, &queue, &mut c);
    assert_eq!(
        got_switch, want_switch,
        "dropped 1x->2x matches fresh drawer"
    );
    let (kept_switch, stats_kept_switch) = draw_phys(&device, &queue, &mut kept, &mut c);
    assert_eq!(stats_kept_switch.map.passes, 0);
    assert_eq!(kept_switch, got_switch);

    // 2. Add newly queued HD 2x RGBA sprites (including a larger sprite to force
    //    fresh RGBA uploads / repack) and drop the encoder unsubmitted.
    add_hd_2x_rgba_item(session_mut(&mut c), (40, 40), (4, 4), 1);
    add_hd_2x_rgba_item(session_mut(&mut c), (80, 50), (32, 32), 2);
    dropped_phys(&device, &queue, &mut kept, &mut c);

    // Next frame must render the queued HD sprites identically to a fresh GpuDraw.
    let (got_hd, stats_hd) = draw_phys(&device, &queue, &mut kept, &mut c);
    assert!(
        stats_hd.map.passes >= 1,
        "dropped HD RGBA upload frame must redraw on next frame"
    );
    let want_hd = fresh_phys(&device, &queue, &mut c);
    assert_eq!(
        got_hd, want_hd,
        "dropped HD RGBA upload matches fresh drawer"
    );

    let pw = (c.size.0 as usize) * 2;
    let map = session(&c).map_rect();
    let px = ((map.x + 40) * 2) as usize;
    let py = ((map.y + 40) * 2) as usize;
    let p00 = &got_hd[(py * pw + px) * 4..(py * pw + px) * 4 + 3];
    let p10 = &got_hd[(py * pw + px + 1) * 4..(py * pw + px + 1) * 4 + 3];
    assert_ne!(
        p00, p10,
        "rendered HD frame after dropped encoder must resolve distinct 2x subpixels"
    );

    // Subsequent unchanged frame must be kept (`passes == 0`) while still resolving distinct subpixels.
    let (again_hd, stats_again) = draw_phys(&device, &queue, &mut kept, &mut c);
    assert_eq!(
        stats_again.map.passes, 0,
        "subsequent HD frame must be kept"
    );
    assert_eq!(again_hd, got_hd);
    let a00 = &again_hd[(py * pw + px) * 4..(py * pw + px) * 4 + 3];
    let a10 = &again_hd[(py * pw + px + 1) * 4..(py * pw + px + 1) * 4 + 3];
    assert_ne!(
        a00, a10,
        "kept HD frame after dropped encoder must still resolve distinct 2x subpixels"
    );
}

/// `frame_rgba()` snapshots must preserve watch `zoom.side` and GPU
/// `render_scale` / `density_stale`, and `cpu_map = true` must never activate
/// `render_scale > 1`.
#[test]
fn snapshot_preserves_zoom_side_and_density_and_cpu_map_stays_1x() {
    let mut c = client((800, 600), 100);
    super::watch_tests::start_watch(&mut c);
    c.cpu_map = false;
    c.set_window((1600, 1200), 2.0);
    session_mut(&mut c)
        .loaded
        .live
        .as_mut()
        .unwrap()
        .set_vehicle_effect(synthetic_hd_effect_sheet());

    // Device frame establishes zoom.side = 2048 and GPU render_scale = 2.
    let _ = c.prepare_frame_with_limit(Some(2048));
    assert_eq!(session(&c).watch_zoom_side(), 2048);
    assert_eq!(session(&c).render_scale(), 2);

    // Snapshot (`frame_rgba`) must NOT clobber zoom.side to i32::MAX or mutate render_scale.
    let _ = c.frame_rgba();
    assert_eq!(
        session(&c).watch_zoom_side(),
        2048,
        "frame_rgba() must preserve zoom.side"
    );
    assert_eq!(
        session(&c).render_scale(),
        2,
        "frame_rgba() must not mutate GPU render_scale"
    );

    // `prepare_frame()` (no explicit device limit) also preserves zoom.side.
    let _ = c.prepare_frame();
    assert_eq!(
        session(&c).watch_zoom_side(),
        2048,
        "prepare_frame() must preserve zoom.side"
    );

    // CPU fallback (`cpu_map = true`) must keep render_scale == 1 even at factor 2 with HD art.
    c.cpu_map = true;
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert_eq!(
        session(&c).render_scale(),
        1,
        "cpu_map = true must select render_scale == 1"
    );
    assert_eq!(session(&c).watch_zoom_side(), 4096);
    // Snapshot while cpu_map = true leaves both unchanged too.
    let _ = c.frame_rgba();
    assert_eq!(session(&c).watch_zoom_side(), 4096);
    assert_eq!(session(&c).render_scale(), 1);
}

/// `Batch2d.icon_pages` are freed on menu exit, game switch, or empty painter
/// pages, and cleanly re-uploaded when returning to a game or starting a new
/// game with HD icons.
#[test]
fn gpu_draw_clears_and_reuploads_icon_pages_across_menus_and_games() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    c.cpu_map = false;
    let hd_icon = image::RgbaImage::from_pixel(16, 16, image::Rgba([220, 40, 80, 255]));
    assert!(c.painter.add_hd_rgba_icon(9999, (8, 8), &hd_icon));
    assert_eq!(c.painter.icon_pages.len(), 1);

    let mut draw = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    // 1. Initial in-game frame uploads the HD icon page.
    let (_, stats_1) = frame(&device, &queue, &mut draw, &mut c);
    assert!(draw.has_uploaded_icon_pages());
    assert!(stats_1.batch.uploads >= 1);

    // 2. Subsequent steady in-game frame does not re-upload the clean icon page.
    let (_, stats_2) = frame(&device, &queue, &mut draw, &mut c);
    assert!(draw.has_uploaded_icon_pages());
    assert_eq!(stats_2.batch.upload_bytes, 0);

    // 3. Leaving to menu clears Batch2d.icon_pages and does not re-upload them.
    c.shell.screen = Screen::Menu;
    let (_, stats_menu) = frame(&device, &queue, &mut draw, &mut c);
    assert!(
        !draw.has_uploaded_icon_pages(),
        "leaving a game must clear uploaded icon pages"
    );
    let menu_bytes = stats_menu.batch.upload_bytes;

    // 4. Returning to the same game re-uploads the cleared icon page cleanly.
    c.shell.screen = Screen::Game;
    let (_, stats_return) = frame(&device, &queue, &mut draw, &mut c);
    assert!(draw.has_uploaded_icon_pages());
    assert!(
        stats_return.batch.upload_bytes > menu_bytes,
        "returning to game must re-upload cleared icon pages"
    );

    // 5. Switching directly to a new game serial clears old pages and touches/re-uploads new ones.
    c.game_serial += 1;
    assert!(
        !c.painter.icon_pages[0].dirty(),
        "page starts clean before game switch"
    );
    let (_, stats_new_game) = frame(&device, &queue, &mut draw, &mut c);
    assert!(draw.has_uploaded_icon_pages());
    assert!(
        stats_new_game.batch.uploads >= 1 && stats_new_game.batch.upload_bytes > 0,
        "direct game switch must clear old icon pages and re-upload new game's HD icons"
    );

    // 6. Emptying painter.icon_pages while in game frees Batch2d.icon_pages.
    c.painter.icon_pages.clear();
    let _ = frame(&device, &queue, &mut draw, &mut c);
    assert!(
        !draw.has_uploaded_icon_pages(),
        "empty painter.icon_pages must clear uploaded Batch2d icon pages"
    );
}

#[test]
fn fixed_display_survives_enter_game_and_keeps_one_to_one_ui_scale() {
    let mut c = client((1280, 720), AUTO_SCALE);
    c.set_display(Display {
        physical: (5120, 2880),
        host_scale: 4.0,
        factor: 4,
    });
    assert_eq!(c.display().factor, 4);
    assert_eq!(c.size, (1280, 720));
    assert_eq!(c.ui_scale(), Scale::one((1280, 720)));

    // Starting a game calls `enter_game() -> apply_settings() -> refit_display()`.
    start_by_keyboard(&mut c);
    assert_eq!(c.display().factor, 4);
    assert_eq!(c.size, (1280, 720));
    assert_eq!(c.ui_scale(), Scale::one((1280, 720)));
    assert_eq!(session(&c).ui_scale(), Scale::one((1280, 720)));

    // Direct `apply_settings()` calls must also leave the pinned display intact.
    c.apply_settings();
    assert_eq!(c.display().factor, 4);
    assert_eq!(c.size, (1280, 720));
    assert_eq!(c.ui_scale(), Scale::one((1280, 720)));

    // Switching back to a real host window clears `fixed_display` so desktop
    // Auto display-scale and UI-scale fitting resume normally.
    c.set_window((5120, 2880), 4.0);
    assert_eq!(c.display().factor, crate::game::display::MAX_FACTOR);
    assert_ne!(c.ui_scale(), Scale::one(c.size));
}

#[test]
fn enhanced_visuals_and_sprite_filter_activate_hidpi_render_scale_on_1x_assets() {
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    c.cpu_map = false;
    c.set_window((1600, 1200), 2.0);

    // Default (classic 1× assets, enhanced_visuals = false, Crisp): stays at 1×.
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert_eq!(session(&c).render_scale(), 1);
    assert_eq!(
        session(&c).render_options(),
        glasnost_render::map_gpu::RenderOptions::default()
    );

    // Enabling enhanced_visuals immediately enables 2× HiDPI map rendering & true-color options.
    c.settings.enhanced_visuals = true;
    c.apply_settings();
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert_eq!(session(&c).render_scale(), 2);
    assert!(session(&c).render_options().true_color);
    assert!(session(&c).render_options().hidpi_spots);
    assert!(!session(&c).render_options().sharp_filter);

    // Disabling enhanced_visuals and enabling Sharp sprite filter keeps 2× for sharp-bilinear filtering.
    c.settings.enhanced_visuals = false;
    c.settings.sprite_filter = crate::settings::SpriteFilter::Sharp;
    c.apply_settings();
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert_eq!(session(&c).render_scale(), 2);
    assert!(!session(&c).render_options().true_color);
    assert!(session(&c).render_options().sharp_filter);

    // Returning to Crisp drops cleanly back to 1×.
    c.settings.sprite_filter = crate::settings::SpriteFilter::Crisp;
    c.apply_settings();
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert_eq!(session(&c).render_scale(), 1);
}

/// Our own client behaviour: xBRZ art is loaded only where the battlefield
/// can be drawn above 1x, and a game keeps the density its art was loaded
/// for until the next game, whatever the setting becomes.
#[test]
fn xbrz_follows_what_the_game_loaded_not_the_setting() {
    use crate::settings::SpriteFilter;
    let mut c = client((800, 600), 100);
    c.cpu_map = false;
    c.settings.sprite_filter = SpriteFilter::Xbrz;
    assert!(!c.loads_xbrz(), "nothing to gain at 1x");
    c.set_window((1600, 1200), 2.0);
    assert!(c.loads_xbrz());
    c.cpu_map = true;
    assert!(!c.loads_xbrz(), "the CPU battlefield is drawn at 1x");
    c.cpu_map = false;
    c.settings.sprite_filter = SpriteFilter::Sharp;
    assert!(!c.loads_xbrz());

    // A game loaded without the art gains nothing from the setting alone.
    c.settings.sprite_filter = SpriteFilter::Crisp;
    start_by_keyboard(&mut c);
    c.cpu_map = false;
    let scale = |c: &mut Client, filter| {
        c.settings.sprite_filter = filter;
        c.apply_settings();
        let _ = c.prepare_frame_with_limit(Some(4096));
        session(c).render_scale()
    };
    assert_eq!(scale(&mut c, SpriteFilter::Xbrz), 1);
    // One loaded with it keeps 2x, where every pixel of the art shows.
    session_mut(&mut c).loaded.options.xbrz_upscale = true;
    for filter in SpriteFilter::ALL {
        assert_eq!(scale(&mut c, filter), 2, "{filter:?}");
    }
}

/// Our own client behaviour: the settings screen says what a chosen sprite
/// filter waits for, and nothing when it shows already.
#[test]
fn the_settings_say_what_a_sprite_filter_waits_for() {
    use glasnost_ui::settings::{Row, SettingsHit};
    let mut c = client((800, 600), 100);
    c.cpu_map = false;
    let step = |c: &mut Client, row, d| {
        c.settings_click(SettingsHit::Step(row, d));
        (c.settings.sprite_filter, c.settings_note.clone())
    };
    use crate::settings::SpriteFilter::{Crisp, Sharp, Xbrz};
    let scale = "Sprite filters show at a display scale of 2x or more.".to_owned();
    let next = "xBRZ 2x upscaling changes from the next game on.".to_owned();
    // At 1x no filter shows, in or out of a game.
    let one = Row::SpriteFilter;
    assert_eq!(step(&mut c, one, 1), (Sharp, scale.clone()));
    assert_eq!(step(&mut c, one, 1), (Xbrz, scale.clone()));
    // At 2x they do; with no game running there is none to wait out.
    c.set_window((1600, 1200), 2.0);
    assert_eq!(step(&mut c, one, -1), (Sharp, String::new()));
    assert_eq!(step(&mut c, one, 1), (Xbrz, String::new()));
    assert_eq!(step(&mut c, one, -1).0, Sharp);
    assert_eq!(step(&mut c, one, -1), (Crisp, String::new()));

    // A game loaded without the art waits for the next one; leaving xBRZ
    // again changes nothing.
    start_by_keyboard(&mut c);
    c.cpu_map = false;
    assert_eq!(step(&mut c, one, 1), (Sharp, String::new()));
    assert_eq!(step(&mut c, one, 1), (Xbrz, next.clone()));
    assert_eq!(step(&mut c, one, -1), (Sharp, String::new()));
    // One loaded with it keeps it until then, after a reset as well.
    session_mut(&mut c).loaded.options.xbrz_upscale = true;
    assert_eq!(step(&mut c, one, 1), (Xbrz, String::new()));
    c.settings_click(SettingsHit::Reset);
    assert_eq!((c.settings.sprite_filter, &c.settings_note), (Crisp, &next));
}

#[test]
fn suppressed_network_preflight_and_f05_late_retirement_recovery() {
    use crate::art::GpuDegradeTier;
    use crate::settings::VfxQuality;

    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    c.cpu_map = false;

    // 1. VfxQuality changes while suppressed stay queued and produce zero wakeups.
    {
        let s = session_mut(&mut c);
        s.network = true;
        s.paused = true;
        s.focused = true;
        assert!(s.redraw_suppressed());
    }
    c.settings.vfx_quality = VfxQuality::Low;
    c.apply_settings();
    let _ = c.prepare_frame_with_limit(Some(4096));
    {
        let s = session(&c);
        assert!(s.loaded.live.as_ref().unwrap().vfx_quality_stale());
        assert!(
            !s.needs_immediate_redraw(),
            "suppressed network session must schedule zero wakeups"
        );
    }

    // 2. Unpause -> unsuppressed redraw installs VfxQuality and clears pending work in 1 pass.
    session_mut(&mut c).paused = false;
    assert!(session(&c).needs_immediate_redraw());
    let _ = c.prepare_frame_with_limit(Some(4096));
    assert!(
        !session(&c)
            .loaded
            .live
            .as_ref()
            .unwrap()
            .vfx_quality_stale()
    );
    assert_eq!(
        session(&c)
            .loaded
            .live
            .as_ref()
            .unwrap()
            .installed_vfx_quality(),
        VfxQuality::Low
    );

    // 3. GPU preflight under suppression (R07) & F05 late retirement (>4 retries):
    let Some((dev, queue)) = device() else {
        return;
    };
    let (mut draw, events) = retirement_draw(&dev);
    let complete = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET);

    // Suppressed preflight failure must not degrade or permanently fall back.
    session_mut(&mut c).paused = true;
    let _ = frame(&dev, &queue, &mut draw, &mut c);
    assert!(
        !c.cpu_map,
        "suppressed preflight failure must not permanently fallback"
    );
    assert_eq!(session(&c).gpu_degrade_tier(), GpuDegradeTier::Normal);
    assert!(session(&c).pending_gpu_recheck);
    assert!(!session(&c).needs_immediate_redraw());

    session_mut(&mut c).paused = false;
    wait_for_retirement(&dev, &queue, &mut draw, &mut c);
    assert!(events.try_recv().is_err());
    let tick = session(&c).play.game.world.tick;
    complete();
    assert_eq!(draw.retired_atlas_bytes().total_bytes(), 0);
    assert_eq!(draw.retired_atlas_bytes().completed_epoch(), 1);
    deliver_one_redraw(&events, &mut c);
    let (_, stats) = frame(&dev, &queue, &mut draw, &mut c);
    assert!(stats.map.passes > 0, "the GPU drew the recovered frame");
    assert_eq!(session(&c).play.game.world.tick, tick);
    assert_eq!(session(&c).gpu_degrade_tier(), GpuDegradeTier::Normal);
    assert!(!session(&c).pending_gpu_recheck);
    assert!(!session(&c).needs_immediate_redraw());
}

const TEST_ATLAS_BUDGET: u64 = 32 * 1024 * 1024;

fn retirement_draw(device: &wgpu::Device) -> (GpuDraw, std::sync::mpsc::Receiver<AtlasRetired>) {
    let mut draw = GpuDraw::new(device, OFFSCREEN_FORMAT);
    let (post, events) = std::sync::mpsc::channel();
    draw.set_retire_wake(Some(Arc::new(move |event| post.send(event).unwrap())));
    // The scene fits cold, but not with a full retired indexed atlas.
    draw.set_test_atlas_budgets(Some((1024, TEST_ATLAS_BUDGET, TEST_ATLAS_BUDGET)));
    (draw, events)
}

fn wait_for_retirement(
    dev: &wgpu::Device,
    queue: &wgpu::Queue,
    draw: &mut GpuDraw,
    c: &mut Client,
) {
    for _ in 0..MAX_INFLIGHT_RETRIES {
        frame(dev, queue, draw, c);
        assert!(session(c).needs_immediate_redraw());
    }
    frame(dev, queue, draw, c);
    assert_eq!(
        session(c).gpu_degrade_tier(),
        crate::art::GpuDegradeTier::Normal
    );
    assert!(session(c).pending_gpu_recheck);
    assert!(session(c).gpu_recheck_waiting_retire);
    assert!(!session(c).needs_immediate_redraw(), "must stop polling");
}

fn deliver_one_redraw(events: &std::sync::mpsc::Receiver<AtlasRetired>, c: &mut Client) {
    let event = events.try_recv().expect("completion posted a wake");
    assert!(events.try_recv().is_err(), "only one wake per wait");
    assert!(session(c).gpu_recheck_waiting_retire);
    assert!(event.handle(c), "request a redraw without input");
    assert!(!session(c).gpu_recheck_waiting_retire);
    assert!(session(c).needs_immediate_redraw());
    assert!(
        !event.handle(c),
        "a duplicate must not request another frame"
    );
}

#[test]
fn paused_local_retirement_polls_after_last_submit_and_wakes_once() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    let Some((dev, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    session_mut(&mut c).paused = true;
    let tick = session(&c).play.game.world.tick;
    let (mut draw, events) = retirement_draw(&dev);
    let mut completion = Some(
        draw.retired_atlas_bytes()
            .begin_retire(0, TEST_ATLAS_BUDGET),
    );
    let ready = Arc::new(AtomicBool::new(false));
    let gpu_ready = Arc::clone(&ready);
    let (polled, polls) = mpsc::channel();
    draw.retire_poll = Some(Box::new(move || {
        let finished = gpu_ready.load(Ordering::Acquire);
        polled.send(finished).unwrap();
        if finished {
            completion.take().expect("only one completion")();
        }
    }));

    wait_for_retirement(&dev, &queue, &mut draw, &mut c);
    let timeout = Duration::from_secs(5);
    assert!(!polls.recv_timeout(timeout).expect("native poller started"));
    assert!(events.try_recv().is_err());
    // The last frame has submitted. Only the worker can dispatch the callback.
    ready.store(true, Ordering::Release);
    let event = events.recv_timeout(timeout).expect("idle completion wake");
    assert!(polls.try_iter().any(|finished| finished));
    assert_eq!(
        polls.recv_timeout(timeout),
        Err(RecvTimeoutError::Disconnected)
    );
    assert_eq!(draw.retired_atlas_bytes().completed_epoch(), 1);
    assert_eq!(draw.retired_atlas_bytes().total_bytes(), 0);
    assert!(event.handle(&mut c));
    assert!(session(&c).needs_immediate_redraw());
    let (_, stats) = frame(&dev, &queue, &mut draw, &mut c);
    assert!(stats.map.passes > 0);
    assert_eq!(
        session(&c).gpu_degrade_tier(),
        crate::art::GpuDegradeTier::Normal
    );
    assert_eq!(session(&c).play.game.world.tick, tick);
    assert!(!session(&c).pending_gpu_recheck);
    assert!(!session(&c).needs_immediate_redraw());
    assert!(events.try_recv().is_err());
}

#[test]
fn dropping_draw_cancels_native_retirement_with_work_outstanding() {
    use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
    use std::time::Duration;

    let Some((dev, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let (mut draw, events) = retirement_draw(&dev);
    // Keep the queue's reference alive across teardown. The worker sends
    // once, then owns its sender until the poll adapter is dropped.
    let _outstanding = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET);
    let (started, worker) = mpsc::channel();
    let mut first = true;
    draw.retire_poll = Some(Box::new(move || {
        if std::mem::take(&mut first) {
            started.send(()).unwrap();
        }
    }));
    wait_for_retirement(&dev, &queue, &mut draw, &mut c);
    let timeout = Duration::from_secs(5);
    worker.recv_timeout(timeout).expect("native poller started");
    drop(draw);
    assert_eq!(
        worker.recv_timeout(timeout),
        Err(RecvTimeoutError::Disconnected)
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Disconnected)));
}

#[test]
fn retirement_during_registration_and_later_completions_share_one_wake() {
    let Some((dev, queue)) = device() else {
        return;
    };
    let mut c = client((800, 600), 100);
    start_by_keyboard(&mut c);
    let (mut draw, events) = retirement_draw(&dev);
    let first = draw.retired_atlas_bytes().begin_retire(64, 0);
    let last = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET);
    // Some bytes remain, so only the epoch guard can catch the missed callback.
    draw.before_retire_arm = Some(Box::new(first));
    wait_for_retirement(&dev, &queue, &mut draw, &mut c);
    let event = events
        .try_recv()
        .expect("immediate wake during registration");
    last();
    assert!(events.try_recv().is_err());
    assert!(event.handle(&mut c));
    assert!(session(&c).needs_immediate_redraw());
    let (_, stats) = frame(&dev, &queue, &mut draw, &mut c);
    assert!(stats.map.passes > 0);
    assert!(!session(&c).needs_immediate_redraw());
}

#[test]
fn stale_retirement_cannot_consume_the_replacement_games_wait() {
    let Some((dev, queue)) = device() else {
        return;
    };
    let mut old = client((800, 600), 100);
    start_by_keyboard(&mut old);
    let (mut draw, events) = retirement_draw(&dev);
    let finish_old = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET);
    wait_for_retirement(&dev, &queue, &mut draw, &mut old);

    let mut new = client((800, 600), 100);
    new.game_serial = old.game_serial;
    start_by_keyboard(&mut new);
    assert_ne!(old.game_serial, new.game_serial);
    finish_old();
    let stale = events.try_recv().expect("old game's queued wake");
    // Reuse the same drawer. The new game gets its own full retry window
    // even though the old game never acquired a GPU map or icon pages.
    let first = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET / 2);
    let second = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET / 2);
    let last = draw
        .retired_atlas_bytes()
        .begin_retire(0, TEST_ATLAS_BUDGET);
    wait_for_retirement(&dev, &queue, &mut draw, &mut new);
    assert!(!stale.handle(&mut new));
    assert!(session(&new).gpu_recheck_waiting_retire);
    assert!(!session(&new).needs_immediate_redraw());
    first();
    second();
    deliver_one_redraw(&events, &mut new);
    // One full atlas still remains. A single recheck must arm a fresh wait
    // without restarting the active retry loop.
    frame(&dev, &queue, &mut draw, &mut new);
    assert!(session(&new).gpu_recheck_waiting_retire);
    assert!(!session(&new).needs_immediate_redraw());
    last();
    deliver_one_redraw(&events, &mut new);
    let (_, stats) = frame(&dev, &queue, &mut draw, &mut new);
    assert!(stats.map.passes > 0);
    assert!(!session(&new).pending_gpu_recheck);
}
