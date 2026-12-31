//! Local lane for readable text and the display scale (never in CI;
//! design: readable text and display scale (lead's request 2026-11-10)).
//! With `GLASNOST_GAME_DIR` set, drives the windowless client through the
//! main menu, the settings, the skirmish setup, a game (a status line and a
//! sidebar tip) and the end screen, on a window of 1280 × 800 logical
//! pixels at display factors 1 and 2, and writes each screen as the window
//! would show it to `local-lane/side/hidpi/shots/<phase>/` (git-ignored;
//! the pictures hold game art and are never committed): `<screen>-1x.png`
//! and `<screen>-2x.png`, plus `game-gpu-<f>x.png` through the window's GPU
//! path. `GLASNOST_HIDPI_PHASE` names the phase folder (default `after`).
//! Prints counts and timings only.
//!
//! Run with `cargo test -p glasnost-app --test hidpi_lane -- --ignored
//! --nocapture`.

#![cfg(not(target_arch = "wasm32"))]

use std::rc::Rc;
use std::time::Instant;

use glasnost_app::game::client::{Client, run_job};
use glasnost_app::game::display::upscale;
use glasnost_app::game::play::Button;
use glasnost_app::mapview::png;
use glasnost_sim::rules::Kind;
use glasnost_sim::targeting::Modifiers;
use glasnost_ui::geom::{Point, Rect};
use glasnost_ui::menu::MenuHit;
use glasnost_ui::setup::SetupHit;
use glasnost_ui::shell::Screen;
use glasnost_vfs::source::{FileSource, Unopened};
use glasnost_vfs::{ByteSource, MountOptions, PickedFile};

/// The window's size in logical pixels (a common laptop size).
const LOGICAL: (i32, i32) = (1280, 800);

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

fn run_jobs(c: &mut Client) {
    while let Some(job) = c.job.take() {
        let done = pollster::block_on(run_job(job));
        c.done(done);
    }
}

/// A click at the middle of a control laid out in the interface's logical
/// pixels.
fn click(c: &mut Client, r: Rect) {
    let r = c.ui_scale().rect(r);
    let p = Point::new(r.x + r.w / 2, r.y + r.h / 2);
    c.pointer_moved(p);
    c.pointer_down(Button::Left, p);
    c.pointer_up(Button::Left, p, Modifiers::default());
}

/// Advances the game by `n` ticks (the clock jumps a second per call).
fn ticks(c: &mut Client, clock: &mut i64, n: usize) {
    for _ in 0..n {
        *clock += 1000;
        c.update(*clock);
        if c.shell.screen != Screen::Game {
            break;
        }
    }
}

struct Shots {
    dir: std::path::PathBuf,
    factor: i32,
}

impl Shots {
    /// The screen as the window shows it, in physical pixels.
    fn save(&self, c: &mut Client, name: &str) {
        let rgba = c.frame_rgba();
        let (w, h) = c.size;
        let f = c.display().factor as u32;
        let (w, h, rgba) = (
            w as u32 * f,
            h as u32 * f,
            upscale(&rgba, (w as u32, h as u32), f),
        );
        let file = format!("{name}-{}x.png", self.factor);
        std::fs::write(self.dir.join(&file), png::png(w, h, &rgba)).unwrap();
        println!("wrote {file} ({w} x {h})");
    }
}

/// Opens a client on a window of [`LOGICAL`] at the host scale factor
/// `factor`, as the window layer does (`Client::set_window`); the
/// display-scale setting is Auto.
fn window(factor: i32) -> Client {
    let mut c = Client::new();
    c.set_window((LOGICAL.0 * factor, LOGICAL.1 * factor), f64::from(factor));
    c
}

/// The game frame drawn through the window's GPU path (`GpuDraw`) at the
/// client's display factor offscreen, when there is an adapter, compared
/// with the CPU frame upscaled: `game-gpu-<f>x.png`.
fn gpu_shot(shots: &Shots, c: &mut Client) {
    use glasnost_render::gpu;
    use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};
    use glasnost_render::wgpu;
    let Some((device, queue)) = gpu::shared_device().ok().map(|g| (g.device, g.queue)) else {
        println!("no GPU adapter: no GPU shot");
        return;
    };
    // The CPU frame first (the battlefield composed on the CPU).
    let cpu = c.frame_rgba();
    let f = c.display().factor as u32;
    let view = (c.size.0 as u32, c.size.1 as u32);
    let cpu = upscale(&cpu, view, f);
    let (w, h) = (view.0 * f, view.1 * f);
    let mut draw = glasnost_app::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    draw.set_screen(f, (w, h));
    c.cpu_map = false;
    c.painter.dirty = true;
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("lane frame"),
    });
    draw.prepare(&device, &queue, c, view, &mut encoder);
    queue.submit([encoder.finish()]);
    let rgba = render_rgba(&device, &queue, w, h, |pass| draw.draw(pass));
    assert!(!c.cpu_map, "the GPU battlefield did not fail");
    let render_scale = c.session.as_ref().unwrap().render_scale();
    c.cpu_map = true;
    let file = format!("game-gpu-{f}x.png");
    std::fs::write(shots.dir.join(&file), png::png(w, h, &rgba)).unwrap();
    // Outside the battlefield (the interface) the two paths agree exactly;
    // inside `map_rect()`, an HD battlefield (`render_scale > 1`) resolves
    // physical-resolution detail absent from the 1x-upscaled CPU frame.
    let m = c.session.as_ref().unwrap().map_rect();
    let (mut differ, mut n) = (0u64, 0u64);
    let (mut map_differ, mut map_n) = (0u64, 0u64);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let v = glasnost_ui::geom::Point::new(x / f as i32, y / f as i32);
            let at = ((y * w as i32 + x) * 4) as usize;
            if m.contains(v) {
                map_n += 1;
                if rgba[at..at + 3] != cpu[at..at + 3] {
                    map_differ += 1;
                }
                continue;
            }
            n += 1;
            if rgba[at..at + 3] != cpu[at..at + 3] {
                differ += 1;
            }
        }
    }
    println!(
        "wrote {file} (render_scale={render_scale}x): {differ} of {n} interface pixels and {map_differ} of {map_n} battlefield pixels differ from the CPU frame upscaled"
    );
    if render_scale > 1 {
        assert!(
            map_differ > 0,
            "HD GPU battlefield at render_scale={render_scale}x must differ from 1x-upscaled CPU pixels inside map_rect()"
        );
    }
}

fn screens(dir: &std::path::Path, out: &std::path::Path, factor: i32) {
    let shots = Shots {
        dir: out.to_owned(),
        factor,
    };
    let mut c = window(factor);
    let t0 = Instant::now();
    c.mount(files(dir));
    run_jobs(&mut c);
    assert!(c.install.is_some(), "the install reads: {}", c.status);
    println!("install read in {} ms", t0.elapsed().as_millis());
    let _ = c.frame();
    shots.save(&mut c, "menu");

    let r = c.menu_targets.rect_of(&MenuHit::Settings).unwrap();
    click(&mut c, r);
    assert_eq!(c.shell.screen, Screen::Settings);
    shots.save(&mut c, "settings");
    c.key(glasnost_app::game::client::Key::Escape, true);
    c.key(glasnost_app::game::client::Key::Escape, false);
    assert_eq!(c.shell.screen, Screen::Menu);
    let _ = c.frame();

    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    assert_eq!(c.shell.screen, Screen::Setup);
    shots.save(&mut c, "setup");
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

    // Deploy the base unit where it stands; the first status line shows.
    let mut clock = 0i64;
    ticks(&mut c, &mut clock, 5);
    {
        let s = c.session.as_mut().unwrap();
        let local = s.play.me();
        let mcv = s
            .play
            .world()
            .objects
            .values()
            .find(|o| o.owner == Some(local) && o.kind == Kind::Vehicle && o.on_map)
            .map(|o| o.id);
        if let Some(id) = mcv {
            s.play.select_box(&[id], false);
        }
    }
    c.key(glasnost_app::game::client::Key::Char('d'), true);
    c.key(glasnost_app::game::client::Key::Char('d'), false);
    ticks(&mut c, &mut clock, 120);
    // Two status lines (the start's has gone by now): the game's own
    // message text, in the game font.
    let s = c.session.as_mut().unwrap();
    s.play.say("Game started.");
    s.play.say("Nothing to do there.");
    // A sidebar tip: the pointer rests on the first icon past the wait.
    let s = c.session.as_ref().unwrap();
    let slot = s.ui_scale().rect(s.layout().cameo(0));
    let p = Point::new(slot.x + slot.w / 2, slot.y + slot.h / 2);
    let _ = c.frame();
    c.pointer_moved(p);
    for ms in [16, 1000, 16, 16] {
        clock += ms;
        c.update(clock);
        let _ = c.frame();
    }
    shots.save(&mut c, "game");
    gpu_shot(&shots, &mut c);

    // Surrender and wait for the end screen.
    let s = c.session.as_mut().unwrap();
    s.play.surrender();
    ticks(&mut c, &mut clock, 4000);
    assert!(c.end().is_some(), "the end screen shows");
    shots.save(&mut c, "end");
}

#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn screens_at_one_and_two_times() {
    let Some(dir) = std::env::var_os("GLASNOST_GAME_DIR") else {
        eprintln!("GLASNOST_GAME_DIR not set: skipped");
        return;
    };
    let phase = std::env::var("GLASNOST_HIDPI_PHASE").unwrap_or_else(|_| "after".into());
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../local-lane/side/hidpi/shots")
        .join(phase);
    std::fs::create_dir_all(&out).unwrap();
    for factor in [1, 2] {
        screens(std::path::Path::new(&dir), &out, factor);
    }
}

/// Non-ignored synthetic HD HiDPI check: mounts a 2× HD effect and injects a
/// 2× RGBA sprite on a synthetic battlefield at display factor 2, runs
/// `GpuDraw`, and verifies `render_scale == 2`, physical-resolution differences
/// against the 1×-upscaled CPU snapshot inside `map_rect()`, and distinct
/// adjacent physical subpixels within a single logical battlefield pixel.
#[test]
fn synthetic_hd_battlefield_resolves_physical_subpixels_at_2x() {
    use glasnost_app::game::GpuDraw;
    use glasnost_app::game::session::Session;
    use glasnost_app::mapview::load::Loaded;
    use glasnost_render::compose::{DepthTest, Paint, Profile};
    use glasnost_render::gpu;
    use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};
    use glasnost_render::scene::{Group, Item, ItemDepth};
    use glasnost_render::wgpu;

    let required = std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1");
    let (device, queue) = match gpu::shared_device() {
        Ok(g) => (g.device, g.queue),
        Err(gpu::SharedGpuError::NoAdapter(e)) if !required => {
            eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
            return;
        }
        Err(gpu::SharedGpuError::NoAdapter(e)) => panic!("GLASNOST_REQUIRE_GPU=1 but {e}"),
        Err(e) => panic!("device opens: {e}"),
    };

    let mut setup = glasnost_ai::fixture::setup(7);
    setup.houses[0].ai = false;
    let loaded = Loaded::bare(
        glasnost_ai::fixture::map(),
        glasnost_ai::fixture::rules(),
        glasnost_ai::fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let mut s = Session::bare(loaded, "synthetic-hd".into(), None).unwrap();
    s.play.local = None;

    // Encode a synthetic 8x8 PNG representing a 4x4 logical @ 2x HD effect.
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
    s.attach_hd_vehicle_effect_png(fx_png.get_ref(), 2).unwrap();

    let mut c = Client::new();
    c.cpu_map = false;
    c.set_window((1600, 1200), 2.0);
    s.resize(c.size, c.ui_scale());
    c.session = Some(s);
    c.shell.screen = Screen::Game;

    let f = c.display().factor as u32;
    assert_eq!(f, 2);
    let view = (c.size.0 as u32, c.size.1 as u32);
    let (w, h) = (view.0 * f, view.1 * f);

    let mut draw = GpuDraw::new(&device, OFFSCREEN_FORMAT);
    draw.set_screen(f, (w, h));

    // Settle initial density=2 live redraw first.
    {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("synthetic hd settle"),
        });
        draw.prepare(&device, &queue, &mut c, view, &mut encoder);
        queue.submit([encoder.finish()]);
        let _ = render_rgba(&device, &queue, w, h, |pass| draw.draw(pass));
    }
    assert_eq!(
        c.session.as_ref().unwrap().render_scale(),
        2,
        "HD effect at 2x display factor must activate render_scale == 2"
    );

    // Inject a 4x4 physical (2x2 logical) 2x RGBA sprite with distinct adjacent subpixels.
    {
        let s = c.session.as_mut().unwrap();
        let o = s.view().origin;
        let row = s.scene_mut().add_row([0; 256]);
        let mut sprite_rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                sprite_rgba.extend_from_slice(&[x * 75 + 15, y * 75 + 15, 240, 255]);
            }
        }
        let id = s
            .scene_mut()
            .add_rgba_scaled(4, 4, 2, sprite_rgba, None)
            .unwrap();
        s.scene_mut().items.push(Item {
            image: id,
            x: o.0 + 40,
            y: o.1 + 40,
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
    }

    // 1x-upscaled CPU snapshot for comparison (must preserve GPU render_scale == 2).
    c.cpu_map = true;
    let cpu = upscale(&c.frame_rgba(), view, f);
    assert_eq!(c.session.as_ref().unwrap().render_scale(), 2);
    c.cpu_map = false;

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("synthetic hd frame"),
    });
    draw.prepare(&device, &queue, &mut c, view, &mut encoder);
    queue.submit([encoder.finish()]);
    let rgba = render_rgba(&device, &queue, w, h, |pass| draw.draw(pass));
    assert!(!c.cpu_map, "the GPU battlefield did not fail");
    assert_eq!(c.session.as_ref().unwrap().render_scale(), 2);

    let m = c.session.as_ref().unwrap().map_rect();
    let px = ((m.x + 40) * f as i32) as usize;
    let py = ((m.y + 40) * f as i32) as usize;
    let pw = w as usize;
    let p00 = &rgba[(py * pw + px) * 4..(py * pw + px) * 4 + 3];
    let p10 = &rgba[(py * pw + px + 1) * 4..(py * pw + px + 1) * 4 + 3];
    let p01 = &rgba[((py + 1) * pw + px) * 4..((py + 1) * pw + px) * 4 + 3];
    assert_ne!(
        p00, p10,
        "adjacent horizontal physical subpixels inside map_rect() must be distinct at 2x"
    );
    assert_ne!(
        p00, p01,
        "adjacent vertical physical subpixels inside map_rect() must be distinct at 2x"
    );

    let mut map_differ = 0u64;
    for y in (m.y * f as i32)..((m.y + m.h) * f as i32) {
        for x in (m.x * f as i32)..((m.x + m.w) * f as i32) {
            let at = ((y * w as i32 + x) * 4) as usize;
            if rgba[at..at + 3] != cpu[at..at + 3] {
                map_differ += 1;
            }
        }
    }
    assert!(
        map_differ > 0,
        "2x HD GPU battlefield must differ from 1x-upscaled CPU pixels inside map_rect()"
    );
}

/// Verifies that a generated Free Pack containing `glasnost-hd.mix` activates
/// `render_scale == 2` on a 2× HiDPI display and renders distinct physical 2×
/// subpixels on both the battlefield (2× tiles, 2× sprites, 2× voxels) and the
/// sidebar (2× true-colour HD icons).
#[test]
#[ignore = "requires GLASNOST_FREE_PACK"]
fn hd_free_pack_renders_at_2x_on_gpu() {
    use glasnost_render::gpu;
    use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};
    use glasnost_render::wgpu;

    let dir = std::path::PathBuf::from(
        std::env::var_os("GLASNOST_FREE_PACK").expect("set GLASNOST_FREE_PACK"),
    );
    assert!(
        dir.join("glasnost-hd.mix").exists(),
        "expected glasnost-hd.mix in {}",
        dir.display()
    );
    let Some((device, queue)) = gpu::shared_device().ok().map(|g| (g.device, g.queue)) else {
        println!("no GPU adapter: skipped");
        return;
    };

    let mut c = window(2);
    c.mount(files(&dir));
    run_jobs(&mut c);
    assert!(c.install.is_some(), "install failed: {}", c.status);
    let _ = c.frame();
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    assert_eq!(c.shell.screen, Screen::Setup);
    let _ = c.frame();
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    c.next_seed = 12345;
    click(&mut c, r);
    run_jobs(&mut c);
    assert_eq!(c.shell.screen, Screen::Game, "game failed: {}", c.status);

    // Deploy the starting MCV so both HD buildings, HD vehicles/voxels, HD
    // terrain tiles, and HD buildable sidebar icons are on screen together.
    let mut clock = 0i64;
    ticks(&mut c, &mut clock, 5);
    {
        let s = c.session.as_mut().unwrap();
        let local = s.play.me();
        let mcv = s
            .play
            .world()
            .objects
            .values()
            .find(|o| o.owner == Some(local) && o.kind == Kind::Vehicle && o.on_map)
            .map(|o| o.id);
        if let Some(id) = mcv {
            s.play.select_box(&[id], false);
        }
    }
    c.key(glasnost_app::game::client::Key::Char('d'), true);
    c.key(glasnost_app::game::client::Key::Char('d'), false);
    ticks(&mut c, &mut clock, 80);

    let f = c.display().factor as u32;
    assert_eq!(f, 2);
    let view = (c.size.0 as u32, c.size.1 as u32);
    let (w, h) = (view.0 * f, view.1 * f);

    c.cpu_map = true;
    let cpu = upscale(&c.frame_rgba(), view, f);
    c.cpu_map = false;
    c.painter.dirty = true;

    let mut draw = glasnost_app::game::GpuDraw::new(&device, OFFSCREEN_FORMAT);
    draw.set_screen(f, (w, h));
    // Two frames so the initial density transition settles cleanly.
    let mut rgba = Vec::new();
    for _ in 0..2 {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("hd free pack frame"),
        });
        draw.prepare(&device, &queue, &mut c, view, &mut encoder);
        queue.submit([encoder.finish()]);
        rgba = render_rgba(&device, &queue, w, h, |pass| draw.draw(pass));
    }
    assert!(!c.cpu_map, "GPU battlefield must succeed");
    assert_eq!(
        c.session.as_ref().unwrap().render_scale(),
        2,
        "HD Free Pack at display factor 2 must render at 2x"
    );

    if let Some(shot) = std::env::var_os("GLASNOST_HD_SHOT") {
        std::fs::write(&shot, png::png(w, h, &rgba)).unwrap();
        println!(
            "wrote HD screenshot to {}",
            std::path::Path::new(&shot).display()
        );
    }

    let m = c.session.as_ref().unwrap().map_rect();
    let (mut map_differ, mut sidebar_differ) = (0u64, 0u64);
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let v = Point::new(x / f as i32, y / f as i32);
            let at = ((y * w as i32 + x) * 4) as usize;
            if rgba[at..at + 3] != cpu[at..at + 3] {
                if m.contains(v) {
                    map_differ += 1;
                } else if v.x >= m.x + m.w {
                    sidebar_differ += 1;
                }
            }
        }
    }
    println!(
        "HD Free Pack 2x GPU diff vs 1x-upscaled CPU: map={map_differ} px, sidebar={sidebar_differ} px"
    );
    assert!(
        map_differ > 10_000,
        "2x HD battlefield must resolve crisp subpixels"
    );
    assert!(
        sidebar_differ > 1_000,
        "2x HD sidebar icons must resolve crisp subpixels"
    );
}
