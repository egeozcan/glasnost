//! The GPU map path draws a synthetic scene exactly as the CPU reference
//! compositor does (S-0102 claims 9 and 10, F1 to F3). Needs a GPU adapter
//! (software is fine); skipped without one unless `GLASNOST_REQUIRE_GPU=1`.

#![cfg(not(target_arch = "wasm32"))]

use glasnost_fmt::image::IndexedImage;
use glasnost_render::compose::{ComposeQuirks, DEPTH_REFERENCE, DepthTest, Paint, Profile};
use glasnost_render::gpu;
use glasnost_render::map_gpu::{MapRenderer, targets};
use glasnost_render::offscreen::read_texture;
use glasnost_render::scene::{Filter, Group, Item, ItemDepth, Scene, View};

fn gpu_required() -> bool {
    std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1")
}

fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
    match gpu::shared_device() {
        Ok(g) => Some((g.device, g.queue)),
        Err(gpu::SharedGpuError::NoAdapter(e)) if !gpu_required() => {
            eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
            None
        }
        Err(gpu::SharedGpuError::NoAdapter(e)) => panic!("GLASNOST_REQUIRE_GPU=1 but {e}"),
        Err(e) => panic!("device opens: {e}"),
    }
}

/// An invented diamond-ish image with a gradient of indices.
fn image(w: u32, h: u32, seed: u8) -> IndexedImage {
    let mut px = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let edge = (x + y) % 11 == 0;
            px.push(if edge {
                0
            } else {
                (seed as u32 + x * 3 + y * 5) as u8 | 1
            });
        }
    }
    IndexedImage::new(w, h, px).unwrap()
}

fn depth_image(w: u32, h: u32) -> IndexedImage {
    let px = (0..h)
        .flat_map(|y| (0..w).map(move |x| ((h - y) + x % 3) as u8))
        .collect();
    IndexedImage::new(w, h, px).unwrap()
}

fn scene() -> Scene {
    let mut s = Scene::default();
    let mut rows = Vec::new();
    for r in 0..3u16 {
        rows.push(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(97).wrapping_add(r * 1000)
        }));
    }
    for r in rows {
        s.add_row(r);
    }
    let td = s.add_image(depth_image(60, 30));
    let tile = s.add_image(image(60, 30, 3));
    for k in 0..12 {
        let (x, y) = ((k % 4) * 30, (k / 4) * 15 + (k % 2) * 7);
        s.items.push(Item {
            image: tile,
            x,
            y,
            test: DepthTest::Tile,
            depth: ItemDepth::Tile {
                depth: Some(td),
                reference_row: y + (k % 3),
            },
            // S-0010 claim 22: every third tile paints index 0 inside its diamond.
            paint: if k % 3 == 0 {
                Paint::Diamond(0)
            } else {
                Paint::Row(0)
            },
            group: Group::Tiles,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    let tall = s.add_image(image(20, 50, 40));
    let flat = s.add_image(image(30, 12, 90));
    for (k, (test, profile, bias, x, y)) in [
        (DepthTest::Writer, Profile::Upright, -17, 20, 10),
        (DepthTest::Writer, Profile::Flat, -2, 45, 30),
        (DepthTest::Writer, Profile::Slope, -3, 70, 5),
        (DepthTest::Reader, Profile::Upright, -3, 30, 20),
        (DepthTest::Reader, Profile::Flat, -30, 60, 40),
        (DepthTest::Reader, Profile::Upright, 4, 90, 30),
    ]
    .into_iter()
    .enumerate()
    {
        s.items.push(Item {
            image: if profile == Profile::Flat { flat } else { tall },
            x,
            y,
            test,
            depth: ItemDepth::Profile {
                profile,
                bias,
                companion: None,
            },
            paint: Paint::Row(1 + k % 2),
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    // S-0102 claim 25: a smudge neither reads nor writes depth.
    s.items.push(Item {
        image: flat,
        x: 50,
        y: 22,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(2),
        group: Group::Smudges,
        provisional: false,
        object: None,
        stack: None,
    });
    s
}

#[test]
fn gpu_matches_cpu_reference() {
    let Some((device, queue)) = device() else {
        return;
    };
    let s = scene();
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    for (origin, size) in [
        ((0, 0), (128, 72)),
        ((-7, 13), (100, 40)),
        ((5, -3), (64, 64)),
    ] {
        let view = View {
            origin,
            size,
            reference: DEPTH_REFERENCE,
        };
        let filter = Filter::default();
        let cpu = s
            .compose(&view, &filter, &ComposeQuirks::default())
            .to_rgba();
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &ComposeQuirks::default(),
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        if differing != 0 {
            let w = size.0 as usize;
            let flipped = (0..size.1 as usize)
                .flat_map(|y| {
                    let row = &gpu[(size.1 as usize - 1 - y) * w * 4..][..w * 4];
                    row.to_vec()
                })
                .collect::<Vec<u8>>();
            let flip_diff = cpu
                .chunks(4)
                .zip(flipped.chunks(4))
                .filter(|(a, b)| a[..3] != b[..3])
                .count();
            let first = cpu
                .chunks(4)
                .zip(gpu.chunks(4))
                .position(|(a, b)| a[..3] != b[..3])
                .unwrap();
            eprintln!(
                "flipped diff {flip_diff}; first at {} cpu {:?} gpu {:?}",
                first,
                &cpu[first * 4..first * 4 + 4],
                &gpu[first * 4..first * 4 + 4]
            );
        }
        assert_eq!(differing, 0, "view at {origin:?} size {size:?}");
    }
}

/// Images and palette rows added after the upload reach the GPU through
/// `sync`: the result still matches the CPU reference.
#[test]
fn sync_uploads_added_images_and_rows() {
    let Some((device, queue)) = device() else {
        return;
    };
    let full = scene();
    let mut head = Scene::default();
    head.add_row(full.rows[0]);
    head.images.extend(full.images[..2].iter().cloned());
    head.items.extend(
        full.items
            .iter()
            .filter(|i| i.image < 2 && i.paint == Paint::Row(0))
            .copied(),
    );
    let mut r = MapRenderer::new(
        &device,
        &queue,
        &head,
        glasnost_render::map_gpu::COLOR_FORMAT,
    )
    .expect("scene uploads");
    r.sync(&device, &queue, &full).expect("added images fit");
    let size = (128, 72);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let cpu = full
        .compose(&view, &filter, &ComposeQuirks::default())
        .to_rgba();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &full,
        &view,
        &filter,
        &ComposeQuirks::default(),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

/// Images rewritten in place after the upload (`Scene::replace_image`)
/// reach the GPU through `sync`, into their own slots: the result still
/// matches the CPU reference, and the image count does not grow.
#[test]
fn sync_rewrites_replaced_images() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let n = s.images.len();
    for id in [0u32, 2] {
        let (w, h) = (
            s.images[id as usize].width(),
            s.images[id as usize].height(),
        );
        assert!(s.replace_image(id, image(w, h, 77 + id as u8)));
    }
    assert!(
        !s.replace_image(1, image(1, 1, 3)),
        "a size change is refused"
    );
    assert_eq!(s.images.len(), n);
    r.sync(&device, &queue, &s).expect("rewrites fit");
    let size = (128, 72);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let cpu = s
        .compose(&view, &filter, &ComposeQuirks::default())
        .to_rgba();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &ComposeQuirks::default(),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

/// How many pixels of `r`'s drawing of `s` at a 128 × 72 view differ from
/// the CPU reference.
fn differing_from_cpu(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    r: &mut MapRenderer,
    s: &Scene,
) -> usize {
    let size = (128, 72);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let cpu = s
        .compose(&view, &filter, &ComposeQuirks::default())
        .to_rgba();
    let (color, depth) = targets(device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render(
        device,
        queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        s,
        &view,
        &filter,
        &ComposeQuirks::default(),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(device, queue, &color, size.0, size.1);
    cpu.chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count()
}

/// An item drawing image `image` flat at (`x`, `y`) with no depth test.
fn flat_item(image: u32, x: i32, y: i32) -> Item {
    Item {
        image,
        x,
        y,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(2),
        group: Group::Smudges,
        provisional: false,
        object: None,
        stack: None,
    }
}

/// Design: new facings and frames use the same incremental uploads as
/// ordinary sprites. Force colour planes and masks onto different layers.
#[test]
fn rgba_frames_survive_incremental_upload_and_growth() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::with_side(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
    )
    .unwrap();
    for i in 0..24 {
        let rgba = (0..16 * 20)
            .flat_map(|j| [(j + i) as u8, 177, 229, (j * 17) as u8])
            .collect();
        let id = s.add_rgba(16, 20, rgba, None).unwrap();
        s.items.push(flat_item(id, 15 * (i % 8), 18 * (i / 8)));
        r.sync(&device, &queue, &s).unwrap();
    }
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
    // Both planes of a transient turret frame can be retired and reused.
    let id = s.items.last().unwrap().image;
    assert_eq!(s.put_rgba(Some(id), 0, 0, vec![], None), Some(id));
    r.sync(&device, &queue, &s).unwrap();
    for (w, h, a) in [(12, 14, 255), (12, 14, 81), (14, 22, 128)] {
        let rgba = [16, 200, 80, a].repeat((w * h) as usize);
        assert_eq!(s.put_rgba(Some(id), w, h, rgba, None), Some(id));
        r.sync(&device, &queue, &s).unwrap();
        assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
    }
}

/// The cell pass caches its draw batches. A rewrite can change the
/// backdrop requirement even when neither rectangle moves or grows.
#[test]
fn rgba_cell_rewrite_switches_between_opaque_and_translucent() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    for _ in 0..3 {
        s.add_row([0xf800; 256]);
    }
    let bg = s.add_image(IndexedImage::new(8, 8, vec![1; 64]).unwrap());
    let pixels = |alpha| [0, 0, 200, alpha].repeat(64);
    let fg = s.add_rgba(8, 8, pixels(255), None).unwrap();
    s.items
        .extend([flat_item(bg, 10, 10), flat_item(fg, 10, 10)]);
    s.cell_pass_len = 2;
    let mut r =
        MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT).unwrap();
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
    for a in [128, 255] {
        s.put_rgba(Some(fg), 8, 8, pixels(a), None).unwrap();
        r.sync(&device, &queue, &s).unwrap();
        assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
    }
}

/// design: render (#105): images added while the atlas is full make it
/// grow: `sync` succeeds with no new renderer, and the images placed before
/// and after the growth are drawn as the CPU reference draws them.
#[test]
fn a_full_atlas_grows_in_sync() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut r = MapRenderer::with_side(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
    )
    .expect("scene uploads");
    let _ = r.take_stats();
    let layers = r.atlas_use().layers;
    let mut added = Vec::new();
    for k in 0..48u32 {
        let id = s.add_image(image(30, 20, k as u8));
        added.push(id);
        if k % 8 == 0 {
            r.sync(&device, &queue, &s)
                .expect("a full atlas grows instead of failing");
        }
    }
    r.sync(&device, &queue, &s)
        .expect("a full atlas grows instead of failing");
    assert!(
        r.atlas_use().layers > layers,
        "the atlas grew from {layers} layers"
    );
    let stats = r.take_stats();
    println!(
        "atlas growth {} writes, {} bytes",
        stats.uploads, stats.upload_bytes
    );
    // Only the 48 new images cross the CPU/GPU boundary on copy-capable backends.
    if matches!(
        device.adapter_info().backend,
        wgpu::Backend::Vulkan
            | wgpu::Backend::Metal
            | wgpu::Backend::Dx12
            | wgpu::Backend::BrowserWebGpu
    ) {
        assert_eq!((stats.uploads, stats.upload_bytes), (48, 48 * 30 * 20));
    }
    // The first and the last images added, and one between.
    for (n, &id) in [added[0], added[23], added[47]].iter().enumerate() {
        s.items.push(flat_item(id, 10 + 40 * n as i32, 45));
    }
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
}

/// design: render (#104, #105): an image rewritten at another size
/// (`Scene::resize_image`) moves to a new place, and a released one (0 × 0)
/// frees its place for later images; the result matches the CPU reference.
#[test]
fn resized_and_released_images_move_and_free_their_places() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let spare = s.add_image(image(40, 40, 9));
    let mut r = MapRenderer::with_side(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
    )
    .expect("scene uploads");
    let before = r.atlas_use();
    // The tall and flat images (2 and 3) change size; the spare one goes.
    assert!(s.resize_image(2, image(25, 40, 61)));
    assert!(s.resize_image(3, image(40, 14, 62)));
    assert!(s.resize_image(spare, IndexedImage::new(0, 0, Vec::new()).unwrap()));
    r.sync(&device, &queue, &s).expect("the rewrites fit");
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
    // The spare image's place is free again: as many images of its size fit
    // with no growth.
    let id = s.add_image(image(40, 40, 10));
    s.items.push(flat_item(id, 70, 20));
    r.sync(&device, &queue, &s).expect("the new image fits");
    assert_eq!(r.atlas_use().layers, before.layers, "no growth");
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
}

/// design: render (#105): images added later are packed by height class,
/// not in arrival order: tall and short images arriving in turn do not
/// leave every shelf as tall as the tall ones.
#[test]
fn later_images_are_packed_by_height_class() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row([0; 256]);
    s.add_image(image(1, 1, 1));
    let mut r = MapRenderer::with_side(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        256,
    )
    .expect("scene uploads");
    for k in 0..64u8 {
        s.add_image(image(8, 64, k));
        s.add_image(image(8, 8, k));
    }
    r.sync(&device, &queue, &s).expect("the images fit");
    // 64 tall images fill two 64-row shelves, 64 short ones (and the first
    // image) two or three 8-row shelves.
    let used = r.atlas_use();
    assert!(
        used.committed_px <= (128 + 24) * 256,
        "{} atlas pixels in shelves",
        used.committed_px
    );
}

/// An invented palette row, different for each `k`.
fn row(k: u16) -> [u16; 256] {
    std::array::from_fn(|i| {
        (i as u16)
            .wrapping_mul(31)
            .wrapping_add(k.wrapping_mul(613))
    })
}

/// design: render (#107): a palette row appended to the scene is written
/// into the row texture on its own, so one row costs one row's bytes, not
/// the whole texture's; rows appended past the texture's room still draw
/// as the CPU reference draws them.
#[test]
fn appended_rows_write_only_themselves() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for k in 0..40 {
        s.add_row(row(k));
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    r.take_stats();
    let one = s.add_row(row(100));
    r.sync(&device, &queue, &s).expect("the row fits");
    let stats = r.take_stats();
    assert!(
        stats.upload_bytes <= 256 * 4,
        "one appended row uploaded {} bytes",
        stats.upload_bytes
    );
    let mut item = flat_item(3, 10, 40);
    item.paint = Paint::Row(one);
    s.items.push(item);
    // Many more rows, synced now and then: the texture makes room for them.
    for k in 0..3000 {
        s.add_row(row(200 + k));
        if k % 500 == 0 {
            r.sync(&device, &queue, &s).expect("the rows fit");
        }
    }
    r.sync(&device, &queue, &s).expect("the rows fit");
    for (n, at) in [(1, s.rows.len() / 2), (2, s.rows.len() - 1)] {
        let mut item = flat_item(3, 10 + 40 * n, 40);
        item.paint = Paint::Row(at);
        s.items.push(item);
    }
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
}

/// design: render (#107): palette rows rewritten in place (a freed table's
/// rows taken by another) are written into the row texture again, those
/// rows only, and draw as the CPU reference draws them.
#[test]
fn rewritten_rows_write_only_themselves() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let first = s.rows.len();
    for k in 0..40 {
        s.add_row(row(k));
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    r.take_stats();
    let at = first + 5;
    assert!(s.replace_rows(at, &[row(300), row(301), row(302)]));
    r.sync(&device, &queue, &s).expect("the rows are written");
    let stats = r.take_stats();
    assert!(
        stats.upload_bytes > 0 && stats.upload_bytes <= 3 * 256 * 4,
        "three rewritten rows uploaded {} bytes",
        stats.upload_bytes
    );
    for (n, row) in [(0, at), (1, at + 2), (2, first + 20)] {
        let mut item = flat_item(3, 10 + 40 * n, 40);
        item.paint = Paint::Row(row);
        s.items.push(item);
    }
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);
}

/// spec: S-0102 claim 27 (cell-pass shadows store their depth; quirks.cell_pass_shadows_write_depth)
///
/// Two writer shadows at the same depth over a flat item: with the switch
/// on the overlap is darkened once, with it off twice, on the GPU as in the
/// CPU reference (the GPU halves expanded 8-bit channels, so channels are
/// compared within a small tolerance).
#[test]
fn overlapping_writer_shadows() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|_| 0xFFFF));
    let ground = s.add_image(IndexedImage::new(16, 4, vec![1; 64]).unwrap());
    let shade = s.add_image(IndexedImage::new(8, 4, vec![1; 32]).unwrap());
    let item = |image, x, bias, test, paint| Item {
        image,
        x,
        y: 0,
        test,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias,
            companion: None,
        },
        paint,
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    };
    s.items
        .push(item(ground, 0, 0, DepthTest::Writer, Paint::Row(0)));
    s.items
        .push(item(shade, 0, -4, DepthTest::Writer, Paint::Shadow));
    s.items
        .push(item(shade, 4, -4, DepthTest::Writer, Paint::Shadow));
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (16, 4);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    for on in [true, false] {
        let q = ComposeQuirks {
            cell_pass_shadows_write_depth: on,
        };
        let cpu = s.compose(&view, &Filter::default(), &q).to_rgba();
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &Filter::default(),
            &q,
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        // The overlap (x = 4 … 7) of row 0: once darkened with the switch on, twice off.
        let overlap = 4 * 4;
        let single = 4; // pixel 1 of row 0, inside one shadow only
        let (o, one) = (cpu[overlap], cpu[single]);
        if on {
            assert_eq!(o, one, "darkened once where the shadows overlap");
        } else {
            assert!(o < one, "darkened twice where the shadows overlap");
        }
        // The GPU halves rounded down (#79): the same packed pixel. The low display bits keep
        // the halved expansion (255, 127, 63), the CPU re-expands (255, 123, 57).
        for (a, b) in cpu.chunks(4).zip(gpu.chunks(4)) {
            assert_eq!(
                (a[0] >> 3, a[1] >> 2, a[2] >> 3),
                (b[0] >> 3, b[1] >> 2, b[2] >> 3),
                "switch {on}: cpu {a:?} gpu {b:?}"
            );
            for k in 0..3 {
                assert!(a[k].abs_diff(b[k]) <= 8, "switch {on}: cpu {a:?} gpu {b:?}");
            }
        }
    }
}

/// spec: S-0102 claim 32, F8 (translucent drawings blend each packed channel
/// with the colour already drawn, write no depth, and stack)
///
/// Overlapping translucent readers of all three codes over the synthetic
/// scene, one partly hidden behind a writer, draw the same on the GPU as on
/// the CPU, exactly.
#[test]
fn gpu_translucency_matches_cpu() {
    use glasnost_render::compose::{Shade, Translucency};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let tall = s.items[12].image;
    for (k, (code, x, y, bias)) in [
        (1, 25, 15, 40),
        (2, 35, 20, 40),
        (3, 45, 10, 40),
        (2, 15, 5, -60),
    ]
    .into_iter()
    .enumerate()
    {
        s.items.push(Item {
            image: tall,
            x,
            y,
            test: DepthTest::Reader,
            depth: ItemDepth::Profile {
                profile: Profile::Upright,
                bias,
                companion: None,
            },
            paint: Paint::Translucent(
                Shade::new(k % 3, 1, 1000),
                Translucency::from_code(code).unwrap(),
            ),
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    for (origin, size) in [((0, 0), (128, 72)), ((10, 4), (60, 50))] {
        let view = View {
            origin,
            size,
            reference: DEPTH_REFERENCE,
        };
        let filter = Filter::default();
        let q = ComposeQuirks::default();
        let cpu = s.compose(&view, &filter, &q).to_rgba();
        assert_ne!(
            cpu,
            scene().compose(&view, &filter, &q).to_rgba(),
            "the translucent drawings show"
        );
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "view at {origin:?}");
    }
}

/// spec: S-0102 claim 31, F2, F5 (a companion depth image: every row takes the anchor value minus
/// the signed sample; pixels outside its stored rectangle are not drawn and write no depth)
///
/// Writers and readers of all three profiles with companion images that
/// cover them partly, over the synthetic scene, draw the same on the GPU as
/// on the CPU, exactly, and a second companion added later reaches the GPU
/// through `sync`.
#[test]
fn gpu_companion_matches_cpu() {
    use glasnost_render::compose::SignedImage;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let tall = s.items[12].image;
    let bytes: Vec<u8> = (0..16 * 40)
        .map(|i| [0, 64, 65, 66, 1, 200][i % 6])
        .collect();
    s.signed
        .push(SignedImage::from_companion_bytes(16, 40, &bytes));
    let companion_item = |profile, test, x, y, bias, signed: u32, cx, cy| Item {
        image: tall,
        x,
        y,
        test,
        depth: ItemDepth::Profile {
            profile,
            bias,
            companion: Some((signed, cx, cy)),
        },
        paint: Paint::Row(1),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    };
    s.items.push(companion_item(
        Profile::Upright,
        DepthTest::Writer,
        24,
        12,
        -10,
        0,
        28,
        20,
    ));
    s.items.push(companion_item(
        Profile::Flat,
        DepthTest::Reader,
        34,
        18,
        -40,
        0,
        30,
        8,
    ));
    s.items.push(companion_item(
        Profile::Slope,
        DepthTest::Writer,
        60,
        2,
        -5,
        0,
        64,
        -10,
    ));
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let check = |s: &Scene, r: &mut MapRenderer| {
        for (origin, size) in [((0, 0), (128, 72)), ((20, 6), (50, 40))] {
            let view = View {
                origin,
                size,
                reference: DEPTH_REFERENCE,
            };
            let filter = Filter::default();
            let q = ComposeQuirks::default();
            let cpu = s.compose(&view, &filter, &q).to_rgba();
            assert_ne!(
                cpu,
                scene().compose(&view, &filter, &q).to_rgba(),
                "the companion drawings show"
            );
            let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
            let mut encoder = device.create_command_encoder(&Default::default());
            r.render(
                &device,
                &queue,
                &mut encoder,
                &color,
                &depth.create_view(&Default::default()),
                s,
                &view,
                &filter,
                &q,
            );
            queue.submit([encoder.finish()]);
            let gpu = read_texture(&device, &queue, &color, size.0, size.1);
            let differing = cpu
                .chunks(4)
                .zip(gpu.chunks(4))
                .filter(|(a, b)| a[..3] != b[..3])
                .count();
            assert_eq!(differing, 0, "view at {origin:?}");
        }
    };
    check(&s, &mut r);
    s.signed
        .push(SignedImage::from_companion_bytes(8, 8, &[70; 64]));
    s.items.push(companion_item(
        Profile::Upright,
        DepthTest::Reader,
        40,
        25,
        -60,
        1,
        42,
        40,
    ));
    r.sync(&device, &queue, &s)
        .expect("the added companion fits");
    check(&s, &mut r);
}

/// spec: S-0104 claim 15, S-0110 claim 5 (each pixel of a shaded drawing takes the row its
/// light-alpha value gives)
///
/// The same scene with every item shaded through the three-row table and a
/// light-alpha gradient over the view draws the same on the GPU as on the
/// CPU, and twice: a second view of the same size reuses the texture.
#[test]
fn gpu_light_alpha_matches_cpu() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for (k, item) in s.items.iter_mut().enumerate() {
        let shade = Shade::new(0, 3, [400, 1000, 2000][k % 3]);
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(shade),
            Paint::Row(_) => Paint::Lit(shade),
            p => p,
        };
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    for (origin, step) in [((0, 0), 1usize), ((-7, 13), 3)] {
        let view = View {
            origin,
            size,
            reference: DEPTH_REFERENCE,
        };
        let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
            .map(|i| ((i * step) % 256) as u8)
            .collect();
        let filter = Filter::default();
        let q = ComposeQuirks::default();
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some(&alpha),
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "view at {origin:?}");
    }
}

/// design: render (#119): light-alpha values under the tag the renderer
/// holds are neither compared nor uploaded; a new tag, a new view size or
/// untagged values are taken as given, so every frame matches the CPU.
#[test]
fn render_perf_119_tagged_light_alpha_follows_its_tag() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for item in &mut s.items {
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(Shade::new(0, 3, 1000)),
            Paint::Row(_) => Paint::Lit(Shade::new(0, 3, 1000)),
            p => p,
        };
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let values = |size: (u32, u32), step: usize| -> Vec<u8> {
        (0..(size.0 * size.1) as usize)
            .map(|i| ((i * step) % 256) as u8)
            .collect()
    };
    let small = (128u32, 72u32);
    let large = (96u32, 80u32);
    let (a, b) = (values(small, 1), values(small, 5));
    let c = values(large, 3);
    // (values, tag, uploads of the light alpha expected, view size)
    type Frame<'a> = (&'a [u8], Option<u64>, u64, (u32, u32));
    let frames: [Frame; 7] = [
        (&a, Some(1), 1, small),
        (&a, Some(1), 0, small),
        (&b, Some(2), 1, small),
        (&a, None, 1, small),
        (&a, Some(3), 0, small),
        (&c, Some(3), 1, large),
        (&c, Some(3), 0, large),
    ];
    for (k, &(alpha, tag, uploads, size)) in frames.iter().enumerate() {
        let view = View {
            origin: (-7, 13),
            size,
            reference: DEPTH_REFERENCE,
        };
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let _ = r.take_stats();
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit_tagged(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some((alpha, tag)),
        );
        queue.submit([encoder.finish()]);
        // The instances are written only when they change (#113), so the
        // light-alpha writes are counted on their own.
        let st = r.take_stats();
        assert_eq!(st.light_uploads as u64, uploads, "frame {k}: uploads");
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.to_vec()))
            .to_rgba();
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(x, y)| x[..3] != y[..3])
            .count();
        assert_eq!(differing, 0, "frame {k}");
    }
}

/// spec: S-0104 claim 15, S-0110 claim 5 (each pixel of a shaded drawing takes the row its
/// light-alpha value gives)
///
/// design: render (#152): a view of a new size with light-alpha values
/// writes them once, as a view of the same size does, not a 127 fill and
/// then the values; it still draws as the CPU reference draws it.
#[test]
fn a_resized_view_writes_its_light_alpha_once() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for (k, item) in s.items.iter_mut().enumerate() {
        let shade = Shade::new(0, 3, [400, 1000, 2000][k % 3]);
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(shade),
            Paint::Row(_) => Paint::Lit(shade),
            p => p,
        };
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    // One frame of `size` with the gradient of `step`: its stats and
    // how many pixels differ from the CPU's.
    let mut frame = |size: (u32, u32), step: usize| {
        let view = View {
            origin: (0, 0),
            size,
            reference: DEPTH_REFERENCE,
        };
        let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
            .map(|i| ((i * step) % 256) as u8)
            .collect();
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        r.take_stats();
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some(&alpha),
        );
        let stats = r.take_stats();
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        (stats, differing)
    };
    let (_, first) = frame((96, 64), 1);
    let (resized, at_resize) = frame((128, 72), 3);
    let (same, at_same) = frame((128, 72), 5);
    assert_eq!((first, at_resize, at_same), (0, 0, 0));
    assert_eq!(
        (resized.uploads, resized.upload_bytes),
        (same.uploads, same.upload_bytes),
        "a resized view's uploads against a same-size view's"
    );
}

/// spec: S-0616 claim 28 (a pixel particle: one opaque pixel of its own
/// colour, skipped at light-alpha 0, scaled by a / 128 below 127; a flat
/// reader with bias −50 − L(z), never writing depth)
///
/// Single-pixel items over the whole view, some hidden by the writers,
/// draw the same on the GPU as on the CPU under a light-alpha gradient.
#[test]
fn gpu_pixel_particles_match_cpu() {
    use glasnost_fmt::image::Rgb8;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let dot = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
    for k in 0..400i32 {
        s.items.push(Item {
            image: dot,
            x: (k * 37) % 128,
            y: (k * 11) % 72,
            test: DepthTest::Reader,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: -50 - (k % 7) * 5,
                companion: None,
            },
            paint: Paint::Pixel(Rgb8 {
                r: (k * 13 % 256) as u8,
                g: (k * 29 % 256) as u8,
                b: (255 - k % 256) as u8,
            }),
            group: Group::Effects,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
        .map(|i| ((i * 3) % 256) as u8)
        .collect();
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let cpu = s
        .compose_lit(&view, &filter, &q, Some(alpha.clone()))
        .to_rgba();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        Some(&alpha),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

/// spec: S-0102 claim 34 and F9 (an opaque, depth-passing pixel becomes S ∨ K after shade
/// selection; transparent and depth-rejected pixels stay untouched; a translucent drawing keeps
/// its blend and takes no mask, Open questions)
///
/// The scene with every lit item carrying a protection colour mask, some
/// oversized (bits into another channel) and one the all-ones triple, draws
/// the same on the GPU as on the CPU.
#[test]
fn gpu_protection_mask_matches_cpu() {
    use glasnost_render::compose::{PixelLayout, Shade, Translucency, protection_mask};
    let Some((device, queue)) = device() else {
        return;
    };
    let masks = [
        protection_mask([7, 19, 3], PixelLayout::Rgb565),
        protection_mask([255, 255, 255], PixelLayout::Rgb565),
        protection_mask([0, 0, 40], PixelLayout::Rgb565),
        0,
    ];
    let mut s = scene();
    for (k, item) in s.items.iter_mut().enumerate() {
        let shade = Shade::new(0, 3, [400, 1000, 2000][k % 3]).with_mask(masks[k % 4]);
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(shade),
            Paint::Row(_) => Paint::Lit(shade),
            p => p,
        };
    }
    let tall = s.items[12].image;
    s.items.push(Item {
        image: tall,
        x: 35,
        y: 20,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Upright,
            bias: 40,
            companion: None,
        },
        paint: Paint::Translucent(Shade::new(1, 1, 1000), Translucency::Half),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });
    // spec: S-0513 claim 29b (a translucent drawing of a protected object takes no mask: a shade
    // carrying one blends as its unmasked source on both paths)
    s.items.push(Item {
        image: tall,
        x: 60,
        y: 20,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Upright,
            bias: 40,
            companion: None,
        },
        paint: Paint::Translucent(
            Shade::new(0, 3, 2000).with_mask(masks[1]),
            Translucency::Quarter,
        ),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
        .map(|i| (i % 256) as u8)
        .collect();
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let cpu = s
        .compose_lit(&view, &filter, &q, Some(alpha.clone()))
        .to_rgba();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        Some(&alpha),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

/// spec: S-0518 claims 20 to 23, F7, F8 (opaque, additive and blended beam pixels: strict depth
/// test without depth write, overlapping samples composed in order, the pair's first light-alpha);
/// S-0514 claim 25, F8 (beam flash pixels); S-0607 claim 25, F5 (the wave reads the picture from
/// before it, 3-pixel view-edge margin)
///
/// Spot groups of every kind, some overlapping, some failing depth, one
/// between items and the rest after them, draw the same on the GPU as on the
/// CPU, exactly.
/// How many pixels of `r`'s drawing of `s` differ from the CPU reference,
/// for a 64 × 32 view whose top-left world pixel is `origin`.
fn differing_in_view(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    s: &Scene,
    origin: (i32, i32),
) -> usize {
    let mut r = MapRenderer::new(device, queue, s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (64, 32);
    let view = View {
        origin,
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let cpu = s.compose(&view, &filter, &q).to_rgba();
    let (color, depth) = targets(device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render(
        device,
        queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        s,
        &view,
        &filter,
        &q,
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(device, queue, &color, size.0, size.1);
    cpu.chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count()
}

/// The three palette rows of [`scene`] and nothing else.
fn rows_only() -> Scene {
    let mut s = Scene::default();
    for r in 0..3u16 {
        s.add_row(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(97).wrapping_add(r * 1000 + 1)
        }));
    }
    s
}

/// spec: S-0102 F1 (d = (C − w) mod 65536 for every world row), F2 (d is reduced before β is
/// added), F3 (tile depth (e + d(t + 30)) mod 65536): far from the depth reference's rows the
/// GPU path wraps the depth as the CPU reference does
#[test]
fn gpu_depth_wraps_as_the_cpu_does() {
    let Some((device, queue)) = device() else {
        return;
    };
    // World rows near 40000: d = (32768 − w) mod 65536 is near 58304,
    // while C − w is negative.
    let top = 40000;
    let mut s = rows_only();
    let body = s.add_image(image(40, 20, 7));
    let drawing = |test, bias, row, y| Item {
        image: body,
        x: 4,
        y,
        test,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias,
            companion: None,
        },
        paint: Paint::Row(row),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    };
    s.items.push(drawing(DepthTest::Writer, 0, 1, top + 4));
    // A nearer reader over the writer: drawn where its depth is less.
    s.items.push(drawing(DepthTest::Reader, -5, 2, top + 4));
    // A writer near world row 0, then a tile whose e + d(t + 30) passes
    // 65535 over it: reduced, the tile is nearer and drawn.
    s.items.push(drawing(DepthTest::Writer, 0, 1, 6));
    let td = s.add_image(IndexedImage::new(20, 10, vec![200; 200]).unwrap());
    let tile = s.add_image(image(20, 10, 3));
    s.items.push(Item {
        image: tile,
        x: 30,
        y: 10,
        test: DepthTest::Tile,
        depth: ItemDepth::Tile {
            depth: Some(td),
            // d(t + 30) = 65435, so e + d(t + 30) = 65635.
            reference_row: DEPTH_REFERENCE - 65435 - 30,
        },
        paint: Paint::Row(0),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    assert_eq!(differing_in_view(&device, &queue, &s, (0, top)), 0);
    assert_eq!(differing_in_view(&device, &queue, &s, (0, 0)), 0);
}

/// A drawing whose first palette row is missing is not drawn
/// (`compose::Frame::draw`), on the GPU path as on the CPU reference
#[test]
fn gpu_skips_a_drawing_without_its_palette_row() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = rows_only();
    let body = s.add_image(image(30, 20, 11));
    s.items.push(flat_item(body, 2, 2));
    s.items.push(Item {
        paint: Paint::Row(40),
        ..flat_item(body, 10, 6)
    });
    assert_eq!(differing_in_view(&device, &queue, &s, (0, 0)), 0);
}

/// design: render (#151): a magnetic wave pixel whose source lies beyond
/// the view reads the nearest view pixel, on the GPU path as on the CPU
/// reference
#[test]
fn gpu_wave_sources_beyond_the_view_match_cpu() {
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = rows_only();
    let ground = s.add_image(image(64, 32, 5));
    s.items.push(flat_item(ground, 0, 0));
    let mut spots = Vec::new();
    for y in 3..29 {
        for (x, shift) in [(60, (20, 0)), (3, (-30, 0)), (20, (0, 60)), (40, (0, -60))] {
            spots.push(Spot {
                x,
                y,
                bias: -100,
                kind: SpotKind::Wave { shift, k: 126 },
            });
        }
    }
    s.spots.push(SpotGroup {
        at: usize::MAX,
        group: Group::Effects,
        provisional: false,
        spots: spots.into(),
    });
    assert_eq!(differing_in_view(&device, &queue, &s, (0, 0)), 0);
}

#[test]
fn gpu_spots_match_cpu() {
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind, easing};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    let mut wave = Vec::new();
    for y in 0..40 {
        for x in 0..50 {
            wave.push(Spot {
                x: x + 2,
                y: y + 1,
                bias: (x % 7) * 40 - 120,
                kind: SpotKind::Wave {
                    shift: [(1, 0), (-2, 0), (0, 1), (0, -2)][((x + y) % 4) as usize],
                    k: 110 + 8 * ((x * y) % 10) as u16,
                },
            });
        }
    }
    s.spots.push(SpotGroup {
        at: 6,
        group: Group::Effects,
        provisional: false,
        spots: wave.into(),
    });
    let mut beams = Vec::new();
    for k in 0..90 {
        let (x, y) = (k + 3, 10 + k / 3);
        let bias = [-200, -2, 30, 400][(k % 4) as usize];
        let rgb = [
            (k * 37 % 256) as u8,
            (k * 91 % 256) as u8,
            (k * 13 % 256) as u8,
        ];
        let w = (k as u32 * 29) % 257;
        for kind in [
            SpotKind::Additive { rgb },
            SpotKind::Additive { rgb: [200, 40, 0] },
            SpotKind::Blended {
                rgb,
                line: easing(w),
                screen: easing(256 - w),
                alpha_from: (0, -1),
            },
            SpotKind::Opaque {
                colour: (k as u16).wrapping_mul(2971),
            },
            SpotKind::Flash { rgb },
        ]
        .into_iter()
        .skip((k % 3) as usize)
        {
            beams.push(Spot { x, y, bias, kind });
            beams.push(Spot {
                x,
                y: y + 1,
                bias,
                kind,
            });
        }
    }
    s.spots.push(SpotGroup {
        at: usize::MAX,
        group: Group::Effects,
        provisional: false,
        spots: beams.into(),
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    for (origin, step) in [((0, 0), 1usize), ((5, 3), 7)] {
        let view = View {
            origin,
            size,
            reference: DEPTH_REFERENCE,
        };
        let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
            .map(|i| [127, 0, 64, 200, 127][(i * step) % 5])
            .collect();
        let filter = Filter::default();
        let q = ComposeQuirks::default();
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        let plain = scene()
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        assert!(
            cpu.chunks(4)
                .zip(plain.chunks(4))
                .filter(|(a, b)| a != b)
                .count()
                > 300,
            "the spots show"
        );
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some(&alpha),
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "view at {origin:?}");
    }
}

/// #448. spec: S-0519 claim 27 and F8 (strike line pixels blended by F8 at the light-alpha value,
/// strictly nearer than the stored depth, left as they are at v = 0, capped at 255; the end
/// marker opaque with no depth test, and with quirks.airstrike_line_marker_over_shroud off not
/// drawn at v = 0): the GPU path gives the CPU reference's pixels
#[test]
fn gpu_strike_spots_match_cpu() {
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for (g, over_shroud) in [(0, true), (1, false)] {
        let mut marker = Vec::new();
        for k in 0..40 {
            marker.push(Spot {
                x: 4 + k + 50 * g,
                y: 20 + k % 6,
                bias: 900,
                kind: SpotKind::Marker {
                    colour: 0xF800,
                    over_shroud,
                },
            });
        }
        s.spots.push(SpotGroup {
            at: usize::MAX,
            group: Group::Effects,
            provisional: false,
            spots: marker.into(),
        });
    }
    let mut line = Vec::new();
    for k in 0..100 {
        let (x, y) = (k + 2, 18 + k / 4);
        let bias = [-200, -32, 30, 400][(k % 4) as usize];
        let rgb = [
            (190 + k % 66) as u8,
            (k * 7 % 111) as u8,
            (k * 3 % 31) as u8,
        ];
        for alpha in [255u8, 192, 128, 64, 100, 75, 50, 25]
            .into_iter()
            .skip((k % 5) as usize)
        {
            line.push(Spot {
                x,
                y,
                bias,
                kind: SpotKind::Strike { rgb, alpha },
            });
            line.push(Spot {
                x,
                y: y + 1,
                bias,
                kind: SpotKind::Strike { rgb, alpha },
            });
        }
    }
    s.spots.push(SpotGroup {
        at: usize::MAX,
        group: Group::Effects,
        provisional: false,
        spots: line.into(),
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    for (origin, step) in [((0, 0), 1usize), ((5, 3), 7)] {
        let view = View {
            origin,
            size,
            reference: DEPTH_REFERENCE,
        };
        let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
            .map(|i| [127, 0, 64, 200, 255][(i * step) % 5])
            .collect();
        let filter = Filter::default();
        let q = ComposeQuirks::default();
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        let plain = scene()
            .compose_lit(&view, &filter, &q, Some(alpha.clone()))
            .to_rgba();
        assert!(
            cpu.chunks(4)
                .zip(plain.chunks(4))
                .filter(|(a, b)| a != b)
                .count()
                > 100,
            "the spots show"
        );
        let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some(&alpha),
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "view at {origin:?}");
    }
}

/// spec: S-0102 F3 (a tile pixel's depth is (e + d(t + 30)) mod 65536); S-0010 claim 23 (the
/// depth data cover the tile's image). design: render (#151): a tile whose depth image is
/// smaller than the tile reads e = 0 past the depth image, on the GPU path as on the CPU
/// reference
#[test]
fn gpu_a_tile_depth_image_smaller_than_its_tile_matches_cpu() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = rows_only();
    let tile = s.add_image(image(40, 20, 3));
    // The depth image covers the tile's left half only, with e = 0; images
    // of e = 200 sit beside it in the atlas.
    let td = s.add_image(IndexedImage::new(20, 20, vec![0; 400]).unwrap());
    for _ in 0..3 {
        s.add_image(IndexedImage::new(20, 20, vec![200; 400]).unwrap());
    }
    let wall = s.add_image(IndexedImage::new(48, 28, vec![5; 48 * 28]).unwrap());
    // A writer under the tile, d(r) + 0 on rows 2 to 29.
    s.items.push(Item {
        image: wall,
        x: 0,
        y: 2,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(1),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });
    // The tile on rows 6 to 25 with d(t + 30) = d(29) − 100: nearer than
    // the writer at e = 0, farther at e = 200.
    s.items.push(Item {
        image: tile,
        x: 4,
        y: 6,
        test: DepthTest::Tile,
        depth: ItemDepth::Tile {
            depth: Some(td),
            reference_row: 29 + 100 - 30,
        },
        paint: Paint::Row(0),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    assert_eq!(differing_in_view(&device, &queue, &s, (0, 0)), 0);
}

/// spec: S-0104 claim 15 (the pixel's light-alpha value picks its row of the shade table).
/// design: render (#151): a pixel whose shade row is missing, past the table's first, is not
/// drawn and stores no depth, on the GPU path as on the CPU reference
#[test]
fn gpu_a_missing_shade_row_past_the_first_matches_cpu() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = rows_only();
    let body = s.add_image(image(40, 20, 9));
    // Rows 1 to 4 of a 3-row scene: rows 3 and 4 are missing.
    s.items.push(Item {
        test: DepthTest::Writer,
        paint: Paint::Lit(Shade::new(1, 4, 2000)),
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -10,
            companion: None,
        },
        ..flat_item(body, 4, 4)
    });
    // A reader over it, farther than the lit drawing: drawn only where the
    // lit drawing stored no depth.
    s.items.push(Item {
        test: DepthTest::Reader,
        paint: Paint::Row(2),
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -5,
            companion: None,
        },
        ..flat_item(body, 6, 6)
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (64u32, 32u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let alpha: Vec<u8> = (0..(size.0 * size.1) as usize)
        .map(|i| ((i * 5) % 256) as u8)
        .collect();
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let cpu = s
        .compose_lit(&view, &filter, &q, Some(alpha.clone()))
        .to_rgba();
    let plain = s.compose_lit(&view, &filter, &q, None).to_rgba();
    assert_ne!(cpu, plain, "some pixels take a missing row");
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        Some(&alpha),
    );
    queue.submit([encoder.finish()]);
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

#[test]
fn set_alpha_rect_uploads_only_dirty_subrect_and_matches_cpu() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for item in &mut s.items {
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(Shade::new(0, 3, 1000)),
            Paint::Row(_) => Paint::Lit(Shade::new(0, 3, 1000)),
            p => p,
        };
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    let view = View {
        origin: (-7, 13),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let mut alpha = vec![127u8; (size.0 * size.1) as usize];
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit_tagged(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        Some((&alpha, Some(1))),
    );
    queue.submit([encoder.finish()]);
    let _ = r.take_stats();

    // Mutate a 24x16 sub-rectangle of alpha and upload only that sub-rect.
    let rect = [17u32, 11u32, 24u32, 16u32];
    for y in rect[1]..rect[1] + rect[3] {
        for x in rect[0]..rect[0] + rect[2] {
            alpha[(y * size.0 + x) as usize] = ((x * 7 + y * 13) % 256) as u8;
        }
    }
    // Mismatched tag must be rejected without touching GPU state.
    assert!(!r.set_alpha_rect(&queue, size, &alpha, rect, 999, 2));
    assert!(r.set_alpha_rect(&queue, size, &alpha, rect, 1, 2));
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit_tagged(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        Some((&alpha, Some(2))),
    );
    queue.submit([encoder.finish()]);
    let st = r.take_stats();
    assert_eq!(st.light_uploads, 1);
    assert_eq!(st.upload_bytes, u64::from(rect[2] * rect[3]));
    let cpu = s
        .compose_lit(&view, &filter, &q, Some(alpha.clone()))
        .to_rgba();
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

#[test]
fn translucent_same_role_coalesces_draws_and_copies_and_matches_cpu() {
    use glasnost_render::compose::{Shade, Translucency};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(131) | 1));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(257) | 3));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(521) | 5));
    let bg = s.add_image(image(128, 72, 1));
    let puff = s.add_image(image(12, 12, 7));
    s.items.push(flat_item(bg, 0, 0));
    s.cell_pass_len = 1;
    // Six non-overlapping nearby translucent items with the same role.
    for k in 0..6i32 {
        s.items.push(Item {
            image: puff,
            x: 8 + k * 14,
            y: 20,
            test: DepthTest::Reader,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: -20,
                companion: None,
            },
            paint: Paint::Translucent(Shade::new(1, 1, 1000), Translucency::Half),
            group: Group::Effects,
            provisional: false,
            object: None,
            stack: None,
        });
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);
    let _ = r.take_stats();
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit(
        &device,
        &queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        &s,
        &view,
        &filter,
        &q,
        None,
    );
    queue.submit([encoder.finish()]);
    let st = r.take_stats();
    println!(
        "translucent {} draws, {} copies, {} passes",
        st.draws, st.copies, st.passes
    );
    assert_eq!(st.passes, 2, "one clear pass + one shared translucent pass");
    assert_eq!(st.draws, 2, "bg draw + one coalesced translucent draw");
    assert_eq!(st.copies, 1, "nearby copies coalesced within waste cap");
    let cpu = s.compose_lit(&view, &filter, &q, None).to_rgba();
    let gpu = read_texture(&device, &queue, &color, size.0, size.1);
    let differing = cpu
        .chunks(4)
        .zip(gpu.chunks(4))
        .filter(|(a, b)| a[..3] != b[..3])
        .count();
    assert_eq!(differing, 0);
}

#[test]
fn cell_pass_prefix_cache_reuses_prefix_and_invalidates_on_paint_rev() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(97) | 1));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(311) | 7));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(419) | 5));
    let tile = s.add_image(image(16, 16, 3));
    let unit = s.add_image(image(10, 10, 19));
    for y in 0..4i32 {
        for x in 0..4i32 {
            s.items.push(flat_item(tile, x * 16, y * 16));
        }
    }
    s.cell_pass_len = s.items.len();
    let obj_idx = s.items.len();
    s.items.push(Item {
        image: unit,
        x: 10,
        y: 10,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -10,
            companion: None,
        },
        paint: Paint::Row(1),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (64u32, 64u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);

    let run = |r: &mut MapRenderer, s: &Scene, what: &str| {
        let _ = r.take_stats();
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            s,
            &view,
            &filter,
            &q,
            None,
        );
        queue.submit([encoder.finish()]);
        let st = r.take_stats();
        let cpu = s.compose_lit(&view, &filter, &q, None).to_rgba();
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "{what}");
        st
    };

    let st1 = run(&mut r, &s, "first frame");
    assert_eq!(st1.items, 17);
    assert_eq!(st1.instances, 17);

    // Move only the object-pass item: prefix cache hit preserves `items == 17`
    // and uploads only the single moved object-pass instance (80 bytes).
    s.items[obj_idx].x = 22;
    let st2 = run(&mut r, &s, "prefix hit with moved object");
    assert_eq!(r.cell_prefix_hits(), 1);
    assert_eq!(st2.items, 17);
    assert_eq!(st2.instances, 17);
    assert_eq!(st2.uploads, 1);
    assert_eq!(st2.upload_bytes, 80);

    // Repaint cell pass in place and bump `cell_pass_paint_rev`.
    s.items[0].paint = Paint::Row(1);
    s.cell_pass_paint_rev += 1;
    let st3 = run(&mut r, &s, "invalidated by cell_pass_paint_rev");
    assert_eq!(r.cell_prefix_hits(), 1);
    assert_eq!(st3.items, 17);
    assert_eq!(st3.instances, 17);
    assert_eq!(st3.uploads, 1);
    assert_eq!(st3.upload_bytes, 17 * 80);

    // Grow the object pass beyond the initial 1,024-instance capacity.
    // The new buffer needs the terrain too, even on a prefix hit (S-0102 claim 1).
    let extra = Item {
        x: 42,
        y: 42,
        ..s.items[obj_idx]
    };
    s.items.resize(obj_idx + 1_025, extra);
    let grown = run(&mut r, &s, "prefix hit with a new instance buffer");
    assert_eq!(r.cell_prefix_hits(), 2);
    assert_eq!(grown.items, s.items.len());
    assert_eq!(grown.instances, s.items.len());
    assert_eq!(grown.uploads, 1);
    assert_eq!(grown.upload_bytes, 80 * grown.instances as u64);

    // The new buffer now holds the prefix. Only the moved object needs a write.
    s.items.truncate(obj_idx + 1);
    s.items[obj_idx].x = 34;
    let shrunk = run(&mut r, &s, "prefix hit after shrinking the object pass");
    assert_eq!(r.cell_prefix_hits(), 3);
    assert_eq!(shrunk.items, 17);
    assert_eq!(shrunk.instances, 17);
    assert_eq!(shrunk.uploads, 1);
    assert_eq!(shrunk.upload_bytes, 80);
}

#[test]
fn object_only_atlas_updates_keep_cell_pass_prefix_cache_hit() {
    use glasnost_render::compose::SignedImage;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(97) | 1));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(311) | 7));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(419) | 5));
    let tile = s.add_image(image(16, 16, 3));
    let tile_depth = s.add_image(depth_image(16, 16));
    let unit = s.add_image(image(10, 10, 19));
    for y in 0..4i32 {
        for x in 0..4i32 {
            s.items.push(Item {
                image: tile,
                x: x * 16,
                y: y * 16,
                test: DepthTest::Tile,
                depth: ItemDepth::Tile {
                    depth: Some(tile_depth),
                    reference_row: y * 16,
                },
                paint: Paint::Row(0),
                group: Group::Tiles,
                provisional: false,
                object: None,
                stack: None,
            });
        }
    }
    s.cell_pass_len = s.items.len();
    s.items.push(Item {
        image: unit,
        x: 6,
        y: 6,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -10,
            companion: None,
        },
        paint: Paint::Row(1),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (64u32, 64u32);
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);

    let render_and_check = |r: &mut MapRenderer, s: &Scene, what: &str| {
        let _ = r.take_stats();
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            s,
            &view,
            &filter,
            &q,
            None,
        );
        queue.submit([encoder.finish()]);
        let st = r.take_stats();
        let cpu = s.compose_lit(&view, &filter, &q, None).to_rgba();
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "{what}");
        st
    };

    // Frame 1: builds CellCull and CellPrefix.
    let _ = render_and_check(&mut r, &s, "initial frame");
    assert_eq!(r.cell_prefix_hits(), 0);

    // Append a brand-new object-pass image, sync, and draw the new object.
    let new_unit = s.add_image(image(12, 12, 55));
    s.items.push(Item {
        image: new_unit,
        x: 34,
        y: 24,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -15,
            companion: None,
        },
        paint: Paint::Row(2),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
    r.sync(&device, &queue, &s).expect("new object image fits");
    let st_new = render_and_check(&mut r, &s, "after appending object-pass image");
    assert_eq!(
        r.cell_prefix_hits(),
        1,
        "appending an object-only image must keep the cell-pass prefix cache hit"
    );
    assert_eq!(st_new.items, 18);
    assert_eq!(st_new.instances, 18);
    assert_eq!(st_new.uploads, 1);
    assert_eq!(st_new.upload_bytes, 80);

    // Append a brand-new object-pass signed companion image and sync.
    s.signed
        .push(SignedImage::from_companion_bytes(12, 12, &[68; 144]));
    s.items.push(Item {
        image: new_unit,
        x: 18,
        y: 36,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Upright,
            bias: -25,
            companion: Some((0, 18, 36)),
        },
        paint: Paint::Row(1),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });
    r.sync(&device, &queue, &s)
        .expect("new signed companion fits");
    let st_signed = render_and_check(&mut r, &s, "after appending object-pass signed companion");
    assert_eq!(
        r.cell_prefix_hits(),
        2,
        "appending an object-only signed companion must keep the cell-pass prefix cache hit"
    );
    assert_eq!(st_signed.uploads, 1);
    assert_eq!(st_signed.upload_bytes, 80);

    // Resize an object-pass image: cell-pass prefix stays hot.
    assert!(s.resize_image(unit, image(14, 8, 91)));
    r.sync(&device, &queue, &s)
        .expect("resized object image fits");
    let _ = render_and_check(&mut r, &s, "after resizing object-pass image");
    assert_eq!(
        r.cell_prefix_hits(),
        3,
        "resizing an object-only image must keep the cell-pass prefix cache hit"
    );

    // Resize the cell-pass tile depth image: MUST invalidate the cell-pass prefix.
    assert!(s.resize_image(tile_depth, depth_image(12, 12)));
    r.sync(&device, &queue, &s)
        .expect("resized tile depth image fits");
    let _ = render_and_check(&mut r, &s, "after resizing cell-pass tile depth image");
    assert_eq!(
        r.cell_prefix_hits(),
        3,
        "resizing a cell-pass tile depth image must invalidate the prefix"
    );
}

#[test]
fn set_alpha_rects_multi_rect_atomicity_and_untagged_fallback_match_cpu() {
    use glasnost_render::compose::Shade;
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = scene();
    for item in &mut s.items {
        item.paint = match item.paint {
            Paint::Diamond(_) => Paint::LitDiamond(Shade::new(0, 3, 1000)),
            Paint::Row(_) => Paint::Lit(Shade::new(0, 3, 1000)),
            p => p,
        };
    }
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("scene uploads");
    let size = (128u32, 72u32);
    let view = View {
        origin: (-7, 13),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let (color, depth) = targets(&device, size, glasnost_render::map_gpu::COLOR_FORMAT);

    let render_tagged = |r: &mut MapRenderer, alpha: &[u8], tag: Option<u64>, what: &str| {
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render_lit_tagged(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
            Some((alpha, tag)),
        );
        queue.submit([encoder.finish()]);
        let st = r.take_stats();
        let cpu = s
            .compose_lit(&view, &filter, &q, Some(alpha.to_vec()))
            .to_rgba();
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "{what}");
        st
    };

    // Initial full upload under tag 10.
    let mut alpha = vec![127u8; (size.0 * size.1) as usize];
    let _ = render_tagged(&mut r, &alpha, Some(10), "initial uniform alpha");

    // Mutate three separated odd-width rectangles at non-zero origins.
    let rects = [
        [3u32, 5u32, 13u32, 9u32],
        [41u32, 23u32, 19u32, 11u32],
        [97u32, 51u32, 27u32, 15u32],
    ];
    for (idx, &[x0, y0, rw, rh]) in rects.iter().enumerate() {
        for y in y0..y0 + rh {
            for x in x0..x0 + rw {
                alpha[(y * size.0 + x) as usize] =
                    ((x * 11 + y * 17 + (idx as u32 + 1) * 53) % 256) as u8;
            }
        }
    }
    let with_empty = [rects[0], [5, 5, 0, 10], rects[1], rects[2]];
    assert!(r.set_alpha_rects(&queue, size, &alpha, &with_empty, 10, 11));
    let st = render_tagged(&mut r, &alpha, Some(11), "three odd-width dirty rects");
    assert_eq!(st.light_uploads, 3);
    assert_eq!(
        st.upload_bytes,
        13 * 9 + 19 * 11 + 27 * 15,
        "only the three dirty sub-rectangles are uploaded"
    );

    // Atomicity check: two valid odd-width rects followed by one out-of-bounds rect
    // must return false, perform 0 uploads, and leave texture & old tag 11 untouched.
    let alpha_good = alpha.clone();
    let mut alpha_next = alpha.clone();
    let retry_rects = [[7u32, 40u32, 11u32, 7u32], [63u32, 7u32, 15u32, 13u32]];
    for &[x0, y0, rw, rh] in &retry_rects {
        for y in y0..y0 + rh {
            for x in x0..x0 + rw {
                alpha_next[(y * size.0 + x) as usize] = ((x * 23 + y * 29 + 7) % 256) as u8;
            }
        }
    }
    let invalid_batch = [retry_rects[0], retry_rects[1], [120, 60, 15, 5]];
    assert!(
        !r.set_alpha_rects(&queue, size, &alpha_next, &invalid_batch, 11, 12),
        "out-of-bounds final rect must fail atomically"
    );
    let failed_st = r.take_stats();
    assert_eq!(
        (
            failed_st.uploads,
            failed_st.light_uploads,
            failed_st.upload_bytes
        ),
        (0, 0, 0),
        "failed set_alpha_rects must perform 0 uploads"
    );
    // Rendering with old tag 11 must still hit the cached tag and match alpha_good.
    let st_old = render_tagged(
        &mut r,
        &alpha_good,
        Some(11),
        "old tag and texture untouched",
    );
    assert_eq!(st_old.light_uploads, 0);

    // Retry with only the valid rectangles under the old tag 11.
    assert!(r.set_alpha_rects(&queue, size, &alpha_next, &retry_rects, 11, 12));
    let st_retry = render_tagged(&mut r, &alpha_next, Some(12), "valid retry under old tag");
    assert_eq!(st_retry.light_uploads, 2);
    assert_eq!(st_retry.upload_bytes, 11 * 7 + 15 * 13);

    // Subsequent untagged render (tag = None) must upload cleanly (alpha_held was cleared)
    // and match CPU, both for the same buffer and a new buffer.
    let st_untagged_same = render_tagged(
        &mut r,
        &alpha_next,
        None,
        "untagged render after set_alpha_rects",
    );
    assert_eq!(st_untagged_same.light_uploads, 1);

    let alpha_other: Vec<u8> = (0..(size.0 * size.1) as usize)
        .map(|i| ((i * 19 + 43) % 256) as u8)
        .collect();
    let st_untagged_other =
        render_tagged(&mut r, &alpha_other, None, "untagged render with new alpha");
    assert_eq!(st_untagged_other.light_uploads, 1);

    // Adopting a tag on matching untagged held alpha skips upload and matches CPU.
    let st_retagged = render_tagged(&mut r, &alpha_other, Some(20), "re-tagged matching alpha");
    assert_eq!(st_retagged.light_uploads, 0);
}
