//! The cell pass's cull on the GPU map path (design: render (#113)): a
//! frame visits only the cell-pass items near the view, and what it keeps
//! of them between frames follows every change that moves them: a rebuilt
//! cell pass, a resized image, another filter, a cell pass of another
//! length. Each frame draws as the CPU reference does, exactly (S-0101
//! F4b; S-0102 claims 9 and 10). Needs a GPU adapter (software is fine);
//! skipped without one unless `GLASNOST_REQUIRE_GPU=1`.

#![cfg(not(target_arch = "wasm32"))]

use glasnost_fmt::image::IndexedImage;
use glasnost_render::compose::{ComposeQuirks, DEPTH_REFERENCE, DepthTest, Paint, Profile};
use glasnost_render::gpu;
use glasnost_render::map_gpu::{COLOR_FORMAT, MapRenderer, targets};
use glasnost_render::offscreen::read_texture;
use glasnost_render::scene::{Filter, Group, Item, ItemDepth, Scene, View};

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

const SIZE: (u32, u32) = (128, 72);

/// An invented image with transparent pixels on a diagonal grid.
fn image(w: u32, h: u32, seed: u32) -> IndexedImage {
    let px = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                if (x + y + seed).is_multiple_of(9) {
                    0
                } else {
                    ((seed * 17 + x * 3 + y * 5) % 255 + 1) as u8
                }
            })
        })
        .collect();
    IndexedImage::new(w, h, px).unwrap()
}

fn item(image: u32, x: i32, y: i32, test: DepthTest, bias: i32, group: Group) -> Item {
    Item {
        image,
        x,
        y,
        test,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias,
            companion: None,
        },
        paint: Paint::Row(usize::from(group == Group::Smudges)),
        group,
        provisional: false,
        object: None,
        stack: None,
    }
}

/// A cell pass of 20 × 20 overlapping ground pieces and smudges over a
/// world of about 600 × 300 pixels, then a few objects.
fn scene() -> Scene {
    let mut s = Scene::default();
    for k in 0..2u16 {
        s.add_row(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(97).wrapping_add(k * 5000)
        }));
    }
    let piece = s.add_image(image(34, 18, 1));
    let smudge = s.add_image(image(12, 9, 2));
    for cy in 0..20 {
        for cx in 0..20 {
            let (x, y) = (cx * 30 - 10, cy * 15 - 8);
            s.items.push(item(
                piece,
                x,
                y,
                DepthTest::Writer,
                -(cx + cy),
                Group::Tiles,
            ));
            if (cx + cy) % 3 == 0 {
                s.items.push(item(
                    smudge,
                    x + 9,
                    y + 4,
                    DepthTest::Ignore,
                    0,
                    Group::Smudges,
                ));
            }
        }
    }
    s.cell_pass_len = s.items.len();
    let body = s.add_image(image(16, 30, 3));
    for k in 0..6 {
        s.items.push(item(
            body,
            k * 37,
            k * 11,
            DepthTest::Reader,
            -60,
            Group::Vehicles,
        ));
    }
    s
}

/// Draws `s` through `r` at a view at `origin` with `filter`; returns the
/// pixels that differ from the CPU reference and the items visited.
fn draw(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    r: &mut MapRenderer,
    s: &Scene,
    origin: (i32, i32),
    filter: &Filter,
) -> (usize, usize) {
    let view = View {
        origin,
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let q = ComposeQuirks::default();
    let cpu = s.compose(&view, filter, &q).to_rgba();
    r.sync(device, queue, s).expect("the scene syncs");
    let (color, depth) = targets(device, SIZE, COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    let _ = r.take_stats();
    r.render(
        device,
        queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        s,
        &view,
        filter,
        &q,
    );
    queue.submit([encoder.finish()]);
    let visited = r.take_stats().items;
    let gpu = read_texture(device, queue, &color, SIZE.0, SIZE.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    (differing, visited)
}

/// design: render (#113): a frame visits the cell-pass items near the view only, and the cull
/// kept between frames follows a moved view, a rebuilt cell pass (S-0101 F4b: a moved item is
/// drawn where it now is), a resized image, another filter and a shorter cell pass: every frame
/// as the CPU draws it.
#[test]
fn the_cell_pass_cull_follows_every_change() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    let all = Filter::default();
    let cell = s.cell_pass_len;
    let mut check = |s: &Scene, origin, filter: &Filter, what: &str| {
        let (differing, visited) = draw(&device, &queue, &mut r, s, origin, filter);
        assert_eq!(differing, 0, "{what}: as the CPU draws it");
        visited
    };
    let visited = check(&s, (0, 0), &all, "the first frame");
    assert!(
        visited < cell / 4,
        "the first frame visits {visited} items of a cell pass of {cell}"
    );
    check(&s, (230, 110), &all, "the view moved");
    check(&s, (-40, -20), &all, "the view at the corner");
    // The grid has exactly the same dimensions, but two buckets must
    // forget their old indices. Neither dropped nor extra visits are OK.
    s.items.swap(1, cell - 1);
    s.cell_pass_rev += 1;
    s.cell_pass_paint_rev += 1;
    assert_eq!(
        check(&s, (0, 0), &all, "the same grid with two items exchanged"),
        visited,
    );
    // The cell pass rebuilt with its pieces moved far: the view now shows
    // pieces that were far from it.
    for it in &mut s.items[..cell] {
        it.x -= 300;
        it.y -= 150;
    }
    s.cell_pass_rev += 1;
    check(&s, (-40, -20), &all, "a rebuilt cell pass");
    // A cell-pass image resized: smudges whose old rectangles were far to
    // the left of the view now reach into it.
    assert!(s.resize_image(1, image(200, 120, 9)));
    check(&s, (-40, -20), &all, "a resized image");
    // Another filter: the tiles hidden, then the smudges.
    let no_tiles = Filter {
        groups: Group::ALL
            .into_iter()
            .filter(|&g| g != Group::Tiles)
            .collect(),
        provisional: true,
    };
    check(&s, (-40, -20), &no_tiles, "the tiles hidden");
    let no_smudges = Filter {
        groups: Group::ALL
            .into_iter()
            .filter(|&g| g != Group::Smudges)
            .collect(),
        provisional: true,
    };
    check(&s, (-40, -20), &no_smudges, "the smudges hidden");
    // A shorter cell pass, its last items now the object pass's.
    s.cell_pass_len = cell / 2;
    s.cell_pass_rev += 1;
    check(&s, (100, 60), &all, "a shorter cell pass");
}

/// design: perf (#548): a cell pass whose items keep their places and
/// images but take other rows (a relight, a retint) keeps its cull, with no
/// new revision, and draws as the CPU draws it, the new rows and all.
#[test]
fn a_repainted_cell_pass_keeps_its_cull() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    let all = Filter::default();
    let cell = s.cell_pass_len;
    let (differing, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(differing, 0, "the first frame");
    let before = s.compose(
        &View {
            origin: (0, 0),
            size: SIZE,
            reference: DEPTH_REFERENCE,
        },
        &all,
        &ComposeQuirks::default(),
    );
    for it in &mut s.items[..cell] {
        it.paint = match it.paint {
            Paint::Row(k) => Paint::Row(1 - k),
            other => other,
        };
    }
    s.cell_pass_paint_rev += 1;
    let after = s.compose(
        &View {
            origin: (0, 0),
            size: SIZE,
            reference: DEPTH_REFERENCE,
        },
        &all,
        &ComposeQuirks::default(),
    );
    assert_ne!(before.to_rgba(), after.to_rgba(), "the rows show");
    let (differing, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(differing, 0, "the repainted cell pass");
    let (differing, _) = draw(&device, &queue, &mut r, &s, (200, 100), &all);
    assert_eq!(differing, 0, "the repainted cell pass, the view moved");
}

/// Non-geometric cell-pass attribute mutations (`Item::test`, `Item::depth`,
/// `Item::group`, `Item::provisional`) made via `Scene::cell_pass_items_mut`
/// (or bumping `Scene::cell_pass_paint_rev`) invalidate the cached cell-pass
/// prefix and match the CPU reference with 0 differing pixels.
#[test]
fn cell_pass_attribute_mutations_invalidate_prefix_and_match_cpu() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    for k in 0..3u16 {
        s.add_row(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(113).wrapping_add(k * 7000 + 5)
        }));
    }
    let wall = s.add_image(image(48, 36, 1));
    let target = s.add_image(image(40, 28, 7));
    // Foreground writer at bias -20, followed by a cell-pass item initially
    // behind it (Reader, Flat, bias +20, Group::Tiles, provisional = false).
    s.items.push(Item {
        image: wall,
        x: 16,
        y: 12,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -20,
            companion: None,
        },
        paint: Paint::Row(0),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });
    s.items.push(Item {
        image: target,
        x: 20,
        y: 16,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 20,
            companion: None,
        },
        paint: Paint::Row(1),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    s.cell_pass_len = s.items.len();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let all = Filter::default();
    let q = ComposeQuirks::default();

    // Prime the cull and cell-pass prefix cache.
    let cpu0 = s.compose(&view, &all, &q).to_rgba();
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(diff, 0, "initial frame");

    // 1. Mutate `Item::test` (Reader -> Ignore) via `cell_pass_items_mut()`.
    s.cell_pass_items_mut()[1].test = DepthTest::Ignore;
    let cpu1 = s.compose(&view, &all, &q).to_rgba();
    assert_ne!(cpu1, cpu0, "Reader -> Ignore must change visible pixels");
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(diff, 0, "after Item::test mutation");

    // 2. Mutate `Item::depth` (back to Reader, profile Flat -> Upright, bias +20 -> -80).
    {
        let items = s.cell_pass_items_mut();
        items[1].test = DepthTest::Reader;
        items[1].depth = ItemDepth::Profile {
            profile: Profile::Upright,
            bias: -80,
            companion: None,
        };
    }
    let cpu2 = s.compose(&view, &all, &q).to_rgba();
    assert_ne!(cpu2, cpu0, "depth bias/profile change must draw in front");
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(diff, 0, "after Item::depth mutation (in front)");

    // Also test bumping `cell_pass_paint_rev` manually when changing depth bias back behind.
    s.items[1].depth = ItemDepth::Profile {
        profile: Profile::Slope,
        bias: 80,
        companion: None,
    };
    s.cell_pass_paint_rev = s.cell_pass_paint_rev.wrapping_add(1);
    let cpu2b = s.compose(&view, &all, &q).to_rgba();
    assert_ne!(cpu2b, cpu2, "depth bias change must hide item again");
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(diff, 0, "after manual cell_pass_paint_rev depth mutation");

    // Bring item to front for visibility-attribute tests (`group` and `provisional`).
    s.cell_pass_items_mut()[1].test = DepthTest::Ignore;
    let no_smudges = Filter {
        groups: Group::ALL
            .into_iter()
            .filter(|&g| g != Group::Smudges)
            .collect(),
        provisional: true,
    };
    let cpu3_before = s.compose(&view, &no_smudges, &q).to_rgba();
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &no_smudges);
    assert_eq!(diff, 0, "before Item::group mutation");

    // 3. Mutate `Item::group` (Tiles -> Smudges, hidden by `no_smudges`).
    s.cell_pass_items_mut()[1].group = Group::Smudges;
    let cpu3_after = s.compose(&view, &no_smudges, &q).to_rgba();
    assert_ne!(cpu3_after, cpu3_before, "Item::group change must hide item");
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &no_smudges);
    assert_eq!(diff, 0, "after Item::group mutation");

    // 4. Mutate `Item::provisional` (false -> true, hidden when filter.provisional = false).
    s.cell_pass_items_mut()[1].group = Group::Tiles;
    let non_provisional = Filter {
        groups: Group::ALL.to_vec(),
        provisional: false,
    };
    let cpu4_before = s.compose(&view, &non_provisional, &q).to_rgba();
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &non_provisional);
    assert_eq!(diff, 0, "before Item::provisional mutation");

    s.cell_pass_items_mut()[1].provisional = true;
    let cpu4_after = s.compose(&view, &non_provisional, &q).to_rgba();
    assert_ne!(
        cpu4_after, cpu4_before,
        "Item::provisional change must hide item"
    );
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &non_provisional);
    assert_eq!(diff, 0, "after Item::provisional mutation");
}

#[cfg(debug_assertions)]
#[test]
fn debug_check_catches_unrevisioned_cell_pass_attribute_mutation() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    let all = Filter::default();
    let (diff, _) = draw(&device, &queue, &mut r, &s, (0, 0), &all);
    assert_eq!(diff, 0);
    // Mutate `test` directly WITHOUT calling `cell_pass_items_mut` or bumping `cell_pass_paint_rev`.
    s.items[0].test = DepthTest::Ignore;
    let panic = catch_unwind(AssertUnwindSafe(|| {
        draw(&device, &queue, &mut r, &s, (0, 0), &all)
    }))
    .expect_err("the cached prefix must reject an unrevisioned attribute change");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .expect("expected a panic message");
    assert!(
        message.contains("cell-pass item 0 attributes changed while Scene::cell_pass_paint_rev"),
        "unexpected panic: {message}"
    );
}

/// design: perf (#548): a timing probe of a frame of a 200 × 200 cell pass
/// whose revision is new each frame (the cull filed again) and of one
/// whose revision stays. Run it in release with `--ignored --nocapture`.
#[test]
#[ignore = "a timing probe (#548)"]
fn probe_cell_pass_revision() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(97)));
    let piece = s.add_image(image(60, 30, 1));
    for cy in 0..200 {
        for cx in 0..200 {
            s.items.push(item(
                piece,
                (cx - cy) * 30,
                (cx + cy) * 15,
                DepthTest::Writer,
                -(cx + cy),
                Group::Tiles,
            ));
        }
    }
    s.cell_pass_len = s.items.len();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    let (color, depth) = targets(&device, (1920, 1080), COLOR_FORMAT);
    let depth = depth.create_view(&Default::default());
    let view = View {
        origin: (0, 2000),
        size: (1920, 1080),
        reference: DEPTH_REFERENCE,
    };
    let q = ComposeQuirks::default();
    for bump in [true, false] {
        let mut total = 0.0;
        for f in 0..105 {
            if bump {
                s.cell_pass_rev += 1;
            }
            let start = std::time::Instant::now();
            let mut encoder = device.create_command_encoder(&Default::default());
            r.render(
                &device,
                &queue,
                &mut encoder,
                &color,
                &depth,
                &s,
                &view,
                &Filter::default(),
                &q,
            );
            let took = start.elapsed().as_secs_f64() * 1000.0;
            queue.submit([encoder.finish()]);
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the GPU finishes");
            if f >= 5 {
                total += took;
            }
        }
        println!(
            "cell pass of {} items, revision new each frame {bump}: recording {:.3} ms a frame",
            s.cell_pass_len,
            total / 100.0
        );
    }
}
