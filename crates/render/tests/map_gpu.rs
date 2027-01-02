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
fn cell_pass_prefix_miss_with_translucent_objects_matches_cpu() {
    use glasnost_render::compose::{Shade, Translucency};
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(97) | 1));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(311) | 7));
    s.add_row(std::array::from_fn(|i| (i as u16).wrapping_mul(419) | 5));
    let tile = s.add_image(image(16, 16, 3));
    let unit_a = s.add_image(image(10, 10, 19));
    let unit_b = s.add_image(image(10, 10, 37));
    let smoke = s.add_image(image(12, 12, 53));
    for y in 0..4i32 {
        for x in 0..4i32 {
            s.items.push(flat_item(tile, x * 16, y * 16));
        }
    }
    // Cell pass ends with a Writer item; the object pass begins with another
    // Writer item so prefix-miss frames must not merge across `cell_pass_len`.
    s.items.push(Item {
        image: unit_a,
        x: 2,
        y: 2,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -5,
            companion: None,
        },
        paint: Paint::Row(0),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    s.cell_pass_len = s.items.len();
    let first_obj = s.items.len();
    // 1. Opaque Writer (same Role as the last cell-pass item).
    s.items.push(Item {
        image: unit_a,
        x: 8,
        y: 8,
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
    // 2. Translucent smoke overlapping item 1 (forces multi-pass scheduling).
    s.items.push(Item {
        image: smoke,
        x: 8,
        y: 8,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -12,
            companion: None,
        },
        paint: Paint::Translucent(Shade::new(1, 1, 1000), Translucency::from_code(2).unwrap()),
        group: Group::Effects,
        provisional: false,
        object: None,
        stack: None,
    });
    // 3. Disjoint opaque Writer hoisted into Pass 0 by `schedule_passes`.
    s.items.push(Item {
        image: unit_b,
        x: 42,
        y: 42,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -10,
            companion: None,
        },
        paint: Paint::Row(2),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
    // 4. Translucent smoke overlapping item 3.
    s.items.push(Item {
        image: smoke,
        x: 40,
        y: 40,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -12,
            companion: None,
        },
        paint: Paint::Translucent(Shade::new(2, 1, 1000), Translucency::from_code(1).unwrap()),
        group: Group::Effects,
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

    let check = |r: &mut MapRenderer, s: &Scene, what: &str| {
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
        let cpu = s.compose_lit(&view, &filter, &q, None).to_rgba();
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "{what}");
    };

    check(&mut r, &s, "initial prefix-miss frame");
    s.items[first_obj].x = 12;
    check(&mut r, &s, "prefix-hit frame");
    assert_eq!(r.cell_prefix_hits(), 1);
    // Simulate radiation / cell lighting tick invalidating the cell prefix.
    s.items[0].paint = Paint::Row(1);
    s.cell_pass_paint_rev += 1;
    check(&mut r, &s, "prefix-miss frame after cell_pass_paint_rev");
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

#[test]
fn scaled_rgba_dummy_promotion_same_texel_resize_and_direct_reduction_parity() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    let row = s.add_row([0x001f; 256]);
    let base = s.add_image(image(8, 8, 5));
    s.items.push(Item {
        image: base,
        x: 4,
        y: 4,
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

    // Indexed-only scene keeps dummy RGBA atlas (0 active RGBA layers).
    let mut r = MapRenderer::new(&device, &queue, &s, glasnost_render::map_gpu::COLOR_FORMAT)
        .expect("indexed-only scene uploads");
    assert_eq!(r.atlas_use().rgba_layers, 0);

    // Promote dummy RGBA atlas by adding a 3x scaled RGBA sprite with coverage [0, 255, 0]
    // across a 3x3 physical block (logical 1x1). Center texel (1,1) is opaque (255),
    // corners are transparent (0). Direct 3x -> 1x reduction at S=1 MUST match CPU center sampling.
    let mut px3 = vec![0u8; 3 * 3 * 4];
    px3[16..20].copy_from_slice(&[255, 0, 0, 255]);
    let id3 = s.add_rgba_scaled(3, 3, 3, px3, None).unwrap();
    s.items.push(Item {
        image: id3,
        x: 20,
        y: 12,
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

    // Sync at S=1: dummy promoted and 3x sprite rendered at S=1 matches CPU reference exactly.
    r.sync_for_scale(&device, &queue, &s, 1)
        .expect("dummy RGBA atlas promotes cleanly");
    assert!(r.atlas_use().rgba_layers >= 2);
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);

    // Same-physical-texel resize changing logical scale (8x8 @ 2x -> 8x8 @ 1x, logical 4x4 -> 8x8)
    // at a 64-px CellCull bucket edge must invalidate CellCull and match CPU parity.
    let id_resize = s
        .add_rgba_scaled(8, 8, 2, [0, 255, 0, 255].repeat(64), None)
        .unwrap();
    s.items.push(Item {
        image: id_resize,
        x: 60,
        y: 16,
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
    // Include every item in the cell pass so `CellCull` is actually constructed.
    s.cell_pass_len = s.items.len();
    r.sync_for_scale(&device, &queue, &s, 1).unwrap();

    let render_view = |r: &mut MapRenderer, s: &Scene, origin: (i32, i32), size: (u32, u32)| {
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
            s,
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
        (gpu, differing)
    };

    // Establish `CellCull` on bucket 1 (`origin = (64, 0)`): `id_resize` is
    // currently logical 4x4 at [60..64), strictly inside bucket 0, so bucket 1
    // has no pixels of it.
    let (gpu_before, diff_before) = render_view(&mut r, &s, (64, 0), (64, 64));
    assert_eq!(diff_before, 0);
    assert!(
        gpu_before.chunks(4).all(|px| px[..3] == [0, 0, 0]),
        "logical 4x4 sprite at x=60 must stay inside bucket 0"
    );
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);

    // Change scale 2 -> 1 with identical physical 8x8 dimensions (logical 4x4 -> 8x8,
    // [60..68) crossing into bucket 1) without bumping `cell_pass_rev`.
    s.put_rgba_scaled(Some(id_resize), 8, 8, 1, [0, 0, 255, 255].repeat(64), None)
        .unwrap();
    r.sync_for_scale(&device, &queue, &s, 1).unwrap();
    let (gpu_after, diff_after) = render_view(&mut r, &s, (64, 0), (64, 64));
    assert_eq!(
        diff_after, 0,
        "same-texel logical scale change must invalidate CellCull and match CPU"
    );
    let blue_in_bucket1 = gpu_after
        .chunks(4)
        .filter(|px| px[..3] == [0, 0, 255])
        .count();
    assert_eq!(
        blue_in_bucket1,
        4 * 8,
        "logical 8x8 sprite at x=60 must spill 4x8 pixels into bucket 1"
    );
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r, &s),
        0,
        "same-texel logical scale change must invalidate cull and match CPU"
    );

    // Tight-budget in-place repack and terminal UploadError when even 1x cannot fit.
    let mut tiny_scene = Scene::default();
    tiny_scene.add_row([0; 256]);
    for _ in 0..8 {
        tiny_scene
            .add_rgba_scaled(32, 32, 1, [200, 100, 50, 255].repeat(32 * 32), None)
            .unwrap();
    }
    let retired = std::sync::Arc::new(glasnost_render::map_gpu::RetiredAtlasBytes::new());
    let too_tight = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &tiny_scene,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
        16 * 1024, // 16 KiB: smaller than even 2 layers of 64x64 RGBA (32 KiB)
        retired,
        1,
    );
    assert!(
        too_tight.is_err(),
        "impossible RGBA atlas budget must return terminal UploadError"
    );
}

/// Simultaneous RGBA resize + 0×0 release in one `sync_for_scale` batch must
/// not panic or corrupt strides when triggering `grow_rgba_side` or
/// `repack_rgba_in_place`, and must match CPU parity.
#[test]
fn simultaneous_rgba_resize_and_release_across_side_grow_and_inplace_repack() {
    use glasnost_render::map_gpu::RetiredAtlasBytes;
    use std::sync::Arc;

    let Some((device, queue)) = device() else {
        return;
    };

    // Part 1: simultaneous resize + 0×0 release triggering `grow_rgba_side`
    // (1024 -> 2048). Populate enough sprites so `old_layers >= 4` on the 1024
    // atlas, then verify `grow_rgba_side` shrinks layers to the minimal count
    // needed on 2048 (`rgba_layers < old_layers`).
    let mut s = rows_only();
    let a = s
        .add_rgba(32, 32, [240, 20, 20, 255].repeat(32 * 32), None)
        .unwrap();
    let b = s
        .add_rgba(32, 32, [20, 240, 20, 255].repeat(32 * 32), None)
        .unwrap();
    let c = s
        .add_rgba(32, 32, [20, 20, 240, 255].repeat(32 * 32), None)
        .unwrap();
    let d = s
        .add_rgba(32, 32, [240, 240, 20, 255].repeat(32 * 32), None)
        .unwrap();
    // Three 520×520 sprites occupy 1 per 1024×1024 layer (`used = 3`,
    // `old_layers >= 4`), yet all three fit together on a single 2048×2048 layer.
    let mut big_ids = Vec::new();
    for k in 0..3u8 {
        let big = s
            .add_rgba(
                520,
                520,
                [60 + k * 50, 120, 220 - k * 40, 255].repeat(520 * 520),
                None,
            )
            .unwrap();
        big_ids.push(big);
    }
    s.items.push(flat_item(big_ids[0], 96, 48));
    for (k, id) in [a, b, c, d].into_iter().enumerate() {
        s.items.push(flat_item(id, (k as i32) * 28, 4));
    }
    let mut r = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        2048,
        256 * 1024 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        1,
    )
    .expect("initial 1024 RGBA atlas");
    assert_eq!(r.atlas_use().rgba_side, 1024);
    let old_layers = r.atlas_use().rgba_layers;
    assert!(
        old_layers >= 4,
        "initial 1024 atlas must have at least 4 layers (got {old_layers})"
    );

    // Mutate all four in ONE batch before syncing:
    // - `a` grows past 1024 px wide -> triggers `grow_rgba_side` to 2048
    // - `b` is released to 0×0
    // - `c` shrinks to 12×10
    // - `d` grows to 40×36
    s.put_rgba(Some(a), 1100, 8, [200, 60, 180, 255].repeat(1100 * 8), None)
        .unwrap();
    s.put_rgba(Some(b), 0, 0, vec![], None).unwrap();
    s.put_rgba(Some(c), 12, 10, [40, 200, 220, 255].repeat(12 * 10), None)
        .unwrap();
    s.put_rgba(Some(d), 40, 36, [250, 160, 30, 255].repeat(40 * 36), None)
        .unwrap();
    r.sync_for_scale(&device, &queue, &s, 1)
        .expect("simultaneous resize + release during grow_rgba_side");
    assert_eq!(r.atlas_use().rgba_side, 2048);
    assert_eq!(r.atlas_use().rgba_layers, 2);
    assert!(
        r.atlas_use().rgba_layers < old_layers,
        "grow_rgba_side must shrink layers from {old_layers} to minimal count"
    );
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);

    // Part 2: simultaneous resize + 0×0 release triggering `repack_rgba_in_place`
    // under a tight 40 KiB budget on a 64×64×2 RGBA atlas (8192 px total capacity).
    // Start with 8 × 32×32 @ 2× (filling 100% of 64×64×2), then grow `ids[0]`
    // to 64×64 @ 2× and `ids[1]` to 64×32 @ 2× while releasing `ids[6]` and
    // shrinking `ids[7]`: even after pre-pass eviction, total 2× area is
    // 64*64 + 64*32 + 4*(32*32) = 10240 px > 8192 px, forcing `repack_rgba_in_place`
    // to step all 2× residents down to 1× in place.
    let mut s2 = rows_only();
    let mut ids = Vec::new();
    for k in 0..8u32 {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for py in 0..32usize {
            for px in 0..32usize {
                let c = if px % 2 == 1 && py % 2 == 1 {
                    [(30 + k * 25) as u8, 180, (240 - k * 25) as u8, 255]
                } else {
                    [20, 40, 60, 255]
                };
                let at = (py * 32 + px) * 4;
                rgba[at..at + 4].copy_from_slice(&c);
            }
        }
        let id = s2.add_rgba_scaled(32, 32, 2, rgba, None).unwrap();
        ids.push(id);
        s2.items.push(flat_item(id, (k as i32) * 14, 10));
    }
    let mut r2 = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s2,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
        40 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        2,
    )
    .expect("8 x 32x32 fit in 64x64x2");
    assert_eq!(r2.atlas_use().rgba_layers, 2);
    let before_committed_px = r2.atlas_use().rgba_committed_px;
    assert_eq!(before_committed_px, 64 * 64 * 2);

    // One batch: grow `ids[0]` to 64×64 (2×) and `ids[1]` to 64×32 (2×) —
    // impossible to fit at 2× in 64×64×2 even after pre-pass eviction — while
    // simultaneously releasing `ids[6]` to 0×0 and shrinking `ids[7]` to 12×12 (1×).
    let mut rgba_64x64 = vec![0u8; 64 * 64 * 4];
    for py in 0..64usize {
        for px in 0..64usize {
            let c = if px % 2 == 1 && py % 2 == 1 {
                [248, 80, 120, 255]
            } else {
                [10, 10, 10, 255]
            };
            let at = (py * 64 + px) * 4;
            rgba_64x64[at..at + 4].copy_from_slice(&c);
        }
    }
    let mut rgba_64x32 = vec![0u8; 64 * 32 * 4];
    for py in 0..32usize {
        for px in 0..64usize {
            let c = if px % 2 == 1 && py % 2 == 1 {
                [80, 220, 248, 255]
            } else {
                [25, 25, 25, 255]
            };
            let at = (py * 64 + px) * 4;
            rgba_64x32[at..at + 4].copy_from_slice(&c);
        }
    }
    s2.put_rgba_scaled(Some(ids[0]), 64, 64, 2, rgba_64x64, None)
        .unwrap();
    s2.put_rgba_scaled(Some(ids[1]), 64, 32, 2, rgba_64x32, None)
        .unwrap();
    s2.put_rgba(Some(ids[6]), 0, 0, vec![], None).unwrap();
    s2.put_rgba(
        Some(ids[7]),
        12,
        12,
        [60, 240, 60, 255].repeat(12 * 12),
        None,
    )
    .unwrap();
    r2.sync_for_scale(&device, &queue, &s2, 2)
        .expect("simultaneous resize + release during repack_rgba_in_place");
    assert_eq!(r2.atlas_use().rgba_layers, 2);
    assert_eq!(r2.atlas_use().rgba_side, 64);
    // At 1×, `ids[0]` (32×32), `ids[1]` (32×16), `ids[2..=5]` (4 × 16×16), and
    // `ids[7]` (12×12) pack into shelves of heights 32 + 16 + 16 + 12 = 76
    // (`76 * 64 = 4864` px), strictly below the initial 8192 px capacity.
    assert_eq!(
        r2.atlas_use().rgba_committed_px,
        (32 + 16 + 16 + 12) * 64,
        "repack_rgba_in_place must reduce 2x residents to 1x in place (committed_px = {}, before = {before_committed_px})",
        r2.atlas_use().rgba_committed_px
    );
    assert!(r2.atlas_use().rgba_committed_px < before_committed_px);
    // Already reduced to 1x residents, so exact CPU parity holds immediately
    // and after switching render_scale to 1.
    assert_eq!(differing_from_cpu(&device, &queue, &mut r2, &s2), 0);
    r2.sync_for_scale(&device, &queue, &s2, 1).unwrap();
    assert_eq!(differing_from_cpu(&device, &queue, &mut r2, &s2), 0);
}

/// Rewriting a canonical 1× RGBA sprite to a reduced 4× -> 1× sprite
/// (`reduced: false -> true` at identical `(rw, rh, scale)`) and back to
/// canonical 1× (`reduced: true -> false`) must use the right stride /
/// downsampling path and match CPU parity.
#[test]
fn rgba_canonical_1x_to_reduced_4x_and_back_preserves_parity() {
    use glasnost_render::map_gpu::RetiredAtlasBytes;
    use std::sync::Arc;

    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = rows_only();
    let id = s
        .add_rgba(16, 16, [0, 0, 248, 255].repeat(16 * 16), None)
        .unwrap();
    s.items.push(flat_item(id, 8, 8));

    // `side = 32` means a 4× (64×64) rewrite of this 16×16 logical sprite
    // cannot fit canonically and reduces to `(16, 16, scale = 1, reduced = true)`.
    let mut r = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        32,
        1024 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        1,
    )
    .expect("initial 1x sprite uploads");
    assert_eq!(differing_from_cpu(&device, &queue, &mut r, &s), 0);

    // Rewrite canonical 1× (16×16) -> 4× (64×64) reduced to 1× (16×16).
    // `center_texel(0, 1, 4) == 2`, so paint (2, 2) of each 4×4 block GREEN
    // and every other texel RED; wrong-stride raw upload would show RED.
    let mut rgba_4x = vec![0u8; 64 * 64 * 4];
    for py in 0..64usize {
        for px in 0..64usize {
            let c = if px % 4 == 2 && py % 4 == 2 {
                [0, 252, 0, 255]
            } else {
                [248, 0, 0, 255]
            };
            let at = (py * 64 + px) * 4;
            rgba_4x[at..at + 4].copy_from_slice(&c);
        }
    }
    s.put_rgba_scaled(Some(id), 64, 64, 4, rgba_4x, None)
        .unwrap();
    r.sync_for_scale(&device, &queue, &s, 1)
        .expect("1x -> reduced 4x->1x sync");
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r, &s),
        0,
        "reduced: false -> true must downsample cleanly"
    );

    // Rewrite back to canonical 1× (16×16): `reduced: true -> false` at same
    // `(rw, rh, scale) = (16, 16, 1)` hitting the fast path.
    s.put_rgba(Some(id), 16, 16, [248, 252, 0, 255].repeat(16 * 16), None)
        .unwrap();
    r.sync_for_scale(&device, &queue, &s, 1)
        .expect("reduced 4x->1x -> canonical 1x sync");
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r, &s),
        0,
        "reduced: true -> false must update reduced flag cleanly"
    );
}

/// Promoting the dummy RGBA atlas with a canonical 4× sprite under a tight
/// budget must step down `4× -> 1×` at `render_scale == 1` and `4× -> 2×`
/// (and `4× -> 2× -> 1×` under an even tighter budget) at `render_scale == 2`,
/// succeeding with exact CPU parity.
#[test]
fn promote_rgba_dummy_steps_down_4x_at_render_scale_1_and_2() {
    use glasnost_render::map_gpu::RetiredAtlasBytes;
    use std::sync::Arc;

    let Some((device, queue)) = device() else {
        return;
    };

    // Logical 16×16 sprite stored at canonical 4× (64×64 physical):
    // - 1× center texel `(2, 2)` of each 4×4 block is MAGENTA
    // - 2× center texels `(1, 1), (3, 1), (1, 3), (3, 3)` are R, G, B, Y
    // - all other texels are dark gray.
    let q0 = [255u8, 0, 0, 255];
    let q1 = [0u8, 255, 0, 255];
    let q2 = [0u8, 0, 255, 255];
    let q3 = [255u8, 255, 0, 255];
    let c1x = [206u8, 81, 247, 255];
    let mut rgba_4x = vec![0u8; 64 * 64 * 4];
    for py in 0..64usize {
        for px in 0..64usize {
            let c = match (px % 4, py % 4) {
                (2, 2) => c1x,
                (1, 1) => q0,
                (3, 1) => q1,
                (1, 3) => q2,
                (3, 3) => q3,
                _ => [40, 40, 40, 255],
            };
            let at = (py * 64 + px) * 4;
            rgba_4x[at..at + 4].copy_from_slice(&c);
        }
    }

    // Case 1: `render_scale == 1` with 4 KiB budget (`64×64×2` = 32 KiB fails,
    // `16×16×2` = 2 KiB fits) -> must step `4× -> 1×` instead of failing.
    let mut s1 = rows_only();
    let mut r1 = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s1,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
        4 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        1,
    )
    .expect("dummy RGBA atlas at render_scale=1");
    assert_eq!(r1.atlas_use().rgba_layers, 0);
    let id1 = s1
        .add_rgba_scaled(64, 64, 4, rgba_4x.clone(), None)
        .unwrap();
    s1.items.push(flat_item(id1, 8, 8));
    r1.sync_for_scale(&device, &queue, &s1, 1)
        .expect("promote_rgba_dummy steps 4x down to 1x at render_scale=1");
    assert_eq!(r1.atlas_use().rgba_side, 16);
    assert_eq!(r1.atlas_use().rgba_layers, 2);
    assert_eq!(r1.atlas_use().rgba_committed_px, 16 * 16);
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r1, &s1),
        0,
        "4x -> 1x promoted dummy must match CPU parity"
    );

    // Case 2: `render_scale == 2` with 12 KiB budget (`64×64×2` = 32 KiB fails,
    // `32×32×2` = 8 KiB fits) -> must step `4× -> 2×` (NOT jump to 1×).
    let mut s2 = rows_only();
    let mut r2 = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s2,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
        12 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        2,
    )
    .expect("dummy RGBA atlas at render_scale=2");
    assert_eq!(r2.atlas_use().rgba_layers, 0);
    let id2 = s2
        .add_rgba_scaled(64, 64, 4, rgba_4x.clone(), None)
        .unwrap();
    s2.items.push(flat_item(id2, 8, 8));
    r2.sync_for_scale(&device, &queue, &s2, 2)
        .expect("promote_rgba_dummy steps 4x down to 2x at render_scale=2");
    assert_eq!(r2.atlas_use().rgba_side, 32);
    assert_eq!(r2.atlas_use().rgba_layers, 2);
    assert_eq!(r2.atlas_use().rgba_committed_px, 32 * 32);

    // Verify 2× render shows all four distinct 2× subpixels sampled from 4×.
    let view2 = View {
        origin: (0, 0),
        size: (32, 32),
        reference: DEPTH_REFERENCE,
    };
    let phys2 = (64u32, 64u32);
    let (color2, depth2) = targets(&device, phys2, glasnost_render::map_gpu::COLOR_FORMAT);
    let cv2 = color2.create_view(&Default::default());
    let dv2 = depth2.create_view(&Default::default());
    let mut enc2 = device.create_command_encoder(&Default::default());
    r2.render_lit_scaled_into(
        &device,
        &queue,
        &mut enc2,
        (&color2, &cv2),
        &dv2,
        &s2,
        &view2,
        &Filter::default(),
        &ComposeQuirks::default(),
        None,
        2,
    );
    queue.submit([enc2.finish()]);
    let gpu2 = read_texture(&device, &queue, &color2, phys2.0, phys2.1);
    let px_at = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * phys2.0 as usize + x) * 4;
        [gpu2[i], gpu2[i + 1], gpu2[i + 2], gpu2[i + 3]]
    };
    assert_eq!(px_at(16, 16), q0);
    assert_eq!(px_at(17, 16), q1);
    assert_eq!(px_at(16, 17), q2);
    assert_eq!(px_at(17, 17), q3);

    // Dropping render_scale to 1 re-samples directly from canonical 4× -> 1×
    // and matches CPU parity exactly.
    r2.sync_for_scale(&device, &queue, &s2, 1).unwrap();
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r2, &s2),
        0,
        "4x -> 2x promoted dummy stepped down to 1x must match CPU parity"
    );

    // Case 3: `render_scale == 2` with 4 KiB budget (`64×64×2` = 32 KiB and
    // `32×32×2` = 8 KiB both fail, `16×16×2` = 2 KiB fits) -> must step
    // `4× -> 2× -> 1×` cleanly with exact CPU parity.
    let mut s3 = rows_only();
    let mut r3 = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s3,
        glasnost_render::map_gpu::COLOR_FORMAT,
        64,
        4 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        2,
    )
    .expect("dummy RGBA atlas at render_scale=2 tight budget");
    assert_eq!(r3.atlas_use().rgba_layers, 0);
    let id3 = s3.add_rgba_scaled(64, 64, 4, rgba_4x, None).unwrap();
    s3.items.push(flat_item(id3, 8, 8));
    r3.sync_for_scale(&device, &queue, &s3, 2)
        .expect("promote_rgba_dummy steps 4x -> 2x -> 1x at render_scale=2");
    assert_eq!(r3.atlas_use().rgba_side, 16);
    assert_eq!(r3.atlas_use().rgba_layers, 2);
    assert_eq!(r3.atlas_use().rgba_committed_px, 16 * 16);
    assert_eq!(
        differing_from_cpu(&device, &queue, &mut r3, &s3),
        0,
        "4x -> 2x -> 1x promoted dummy must match CPU parity"
    );
}

#[test]
fn scaled_indexed_sprite_and_diamond_tile_resolve_2x_subpixels() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    let mut row_px = [0u16; 256];
    row_px[0] = 0x001F; // blue (index 0 inside diamond)
    row_px[1] = 0xF800; // red
    row_px[2] = 0x07E0; // green
    row_px[3] = 0xFFE0; // yellow
    row_px[4] = 0xFFFF; // white
    let row = s.add_row(row_px);

    // 2× scaled indexed sprite: 4 × 4 physical -> 2 × 2 logical at (10, 10).
    let mut sprite_px = vec![0u8; 16];
    // Top-left logical pixel (0, 0) has 4 distinct physical subpixels.
    sprite_px[0] = 1;
    sprite_px[1] = 2;
    sprite_px[4] = 3;
    sprite_px[5] = 4;
    let sprite_id = s
        .add_image_scaled(IndexedImage::new(4, 4, sprite_px).unwrap(), 2)
        .unwrap();
    // 2× scaled diamond tile: 120 × 60 physical -> 60 × 30 logical at (0, 0).
    let tile_px = vec![0u8; 120 * 60];
    let tile_id = s
        .add_image_scaled(IndexedImage::new(120, 60, tile_px).unwrap(), 2)
        .unwrap();

    s.items.push(Item {
        image: tile_id,
        x: 0,
        y: 0,
        test: DepthTest::Tile,
        depth: ItemDepth::Tile {
            depth: None,
            reference_row: 0,
        },
        paint: Paint::Diamond(row),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    s.cell_pass_len = 1;
    s.items.push(Item {
        image: sprite_id,
        x: 10,
        y: 10,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -100,
            companion: None,
        },
        paint: Paint::Row(row),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });

    let mut r = MapRenderer::new_scaled(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        std::sync::Arc::new(glasnost_render::map_gpu::RetiredAtlasBytes::new()),
        2,
    )
    .unwrap();
    let view = View {
        origin: (0, 0),
        size: (64, 32),
        reference: DEPTH_REFERENCE,
    };
    let phys = (view.size.0 * 2, view.size.1 * 2);
    let (color, depth) = targets(&device, phys, glasnost_render::map_gpu::COLOR_FORMAT);
    let cv = color.create_view(&Default::default());
    let dv = depth.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    r.render_lit_scaled_into(
        &device,
        &queue,
        &mut enc,
        (&color, &cv),
        &dv,
        &s,
        &view,
        &Filter::default(),
        &ComposeQuirks::default(),
        None,
        2,
    );
    queue.submit([enc.finish()]);
    let gpu = read_texture(&device, &queue, &color, phys.0, phys.1);
    let px_at = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * phys.0 as usize + x) * 4;
        [gpu[i], gpu[i + 1], gpu[i + 2], gpu[i + 3]]
    };

    // Distinct 2× physical subpixels of the indexed sprite at logical (10, 10) -> phys (20, 20).
    let s00 = px_at(20, 20);
    let s10 = px_at(21, 20);
    let s01 = px_at(20, 21);
    let s11 = px_at(21, 21);
    assert_ne!(s00, s10);
    assert_ne!(s00, s01);
    assert_ne!(s10, s11);

    // 2× diamond boundary at row 0: in_diamond_scaled(120, 60) paints cols 58..62, not 57 or 62.
    assert_eq!(
        px_at(57, 0)[2],
        0,
        "outside 2x diamond must stay transparent"
    );
    assert!(
        px_at(58, 0)[2] > 200,
        "inside 2x diamond row 0 must paint blue"
    );
    assert!(
        px_at(61, 0)[2] > 200,
        "inside 2x diamond row 0 must paint blue"
    );
    assert_eq!(
        px_at(62, 0)[2],
        0,
        "outside 2x diamond must stay transparent"
    );
}

#[test]
fn gpu_enhanced_true_color_shaded_palette_sharp_filter_and_hidpi_spots() {
    use glasnost_fmt::image::Rgb8;
    use glasnost_render::map_gpu::RenderOptions;
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind};

    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    // Row 0 and row 1 have exact 24-bit values that cannot be represented in RGB565
    // (101, 102, 103) and (201, 202, 203).
    let mut row0 = [Rgb8::default(); 256];
    let mut row1 = [Rgb8::default(); 256];
    row0[1] = Rgb8::new(101, 102, 103);
    row0[2] = Rgb8::new(20, 40, 220);
    row1[1] = Rgb8::new(201, 202, 203);
    row1[2] = Rgb8::new(40, 80, 240);
    let r0 = s.add_row_rgb(row0);
    let _r1 = s.add_row_rgb(row1);

    // 1. A 2×1 indexed sprite for sharp-bilinear filtering (left = index 1, right = index 2).
    let sharp_img = s.add_image(IndexedImage::new(2, 1, vec![1, 2]).unwrap());
    s.items.push(Item {
        image: sharp_img,
        x: 2,
        y: 2,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(r0),
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    });

    // 2. A 1×1 shaded-palette voxel pixel (index 1, mul = 192 (1.5×), spec = 20).
    let shaded_id = s
        .put_shaded_palette_scaled(None, 2, 2, 2, [192, 20, 0, 255].repeat(4), &[1; 4])
        .unwrap();
    s.items.push(Item {
        image: shaded_id,
        x: 8,
        y: 2,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Row(r0),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });

    // 3. An additive HiDPI beam spot at logical (12, 2) over black.
    s.spots.push(SpotGroup {
        at: s.items.len(),
        group: Group::Effects,
        provisional: false,
        spots: std::sync::Arc::new(vec![Spot {
            x: 12,
            y: 2,
            bias: -10,
            kind: SpotKind::Additive {
                rgb: [101, 151, 201],
            },
        }]),
    });

    let view = View {
        origin: (0, 0),
        size: (16, 8),
        reference: DEPTH_REFERENCE,
    };
    let phys = (view.size.0 * 2, view.size.1 * 2);
    let (color, depth) = targets(&device, phys, glasnost_render::map_gpu::COLOR_FORMAT);
    let cv = color.create_view(&Default::default());
    let dv = depth.create_view(&Default::default());

    let mut r = MapRenderer::new_scaled(
        &device,
        &queue,
        &s,
        glasnost_render::map_gpu::COLOR_FORMAT,
        std::sync::Arc::new(glasnost_render::map_gpu::RetiredAtlasBytes::new()),
        2,
    )
    .unwrap();

    // First draw classic (5-6-5, nearest): (101, 102, 103) quantizes via 5-6-5.
    let classic_opts = RenderOptions::default();
    let mut enc = device.create_command_encoder(&Default::default());
    r.render_lit_scaled_opts_into(
        &device,
        &queue,
        &mut enc,
        (&color, &cv),
        &dv,
        &s,
        &view,
        &Filter::default(),
        &ComposeQuirks::default(),
        None,
        2,
        classic_opts,
    );
    queue.submit([enc.finish()]);
    let classic_px = read_texture(&device, &queue, &color, phys.0, phys.1);
    let at = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
        let i = (y * phys.0 as usize + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    // Leftmost pixel of sharp_img at logical (2, 2) -> phys (4, 4) is 5-6-5 quantized.
    let c_left = at(&classic_px, 4, 4);
    assert_ne!([c_left[0], c_left[1], c_left[2]], [101, 102, 103]);

    // Now sync & draw with true_color + sharp_filter + hidpi_spots!
    let enh_opts = RenderOptions {
        true_color: true,
        sharp_filter: true,
        hidpi_spots: true,
    };
    r.sync_for_scale_opts(&device, &queue, &s, 2, enh_opts)
        .unwrap();
    let mut enc = device.create_command_encoder(&Default::default());
    r.render_lit_scaled_opts_into(
        &device,
        &queue,
        &mut enc,
        (&color, &cv),
        &dv,
        &s,
        &view,
        &Filter::default(),
        &ComposeQuirks::default(),
        None,
        2,
        enh_opts,
    );
    queue.submit([enc.finish()]);
    let enh_px = read_texture(&device, &queue, &color, phys.0, phys.1);

    // 1. Exact 24-bit RGB preserved at the outer texel of sharp_img: (101, 102, 103).
    let e_left = at(&enh_px, 4, 4);
    assert_eq!(
        [e_left[0], e_left[1], e_left[2]],
        [101, 102, 103],
        "true_color must upload and sample exact 24-bit RGB rows"
    );

    // 2. Shaded-palette voxel at logical (8, 2) -> phys (16, 4):
    //    base (101, 102, 103) * 1.5 + 20 = (172, 173, 175).
    let v_px = at(&enh_px, 16, 4);
    assert!(
        v_px[0] >= 169 && v_px[0] <= 174 && v_px[2] >= 172 && v_px[2] <= 177,
        "shaded-palette voxel pixel was {v_px:?}, expected ~(172, 173, 175)"
    );

    // 3. HiDPI additive spot at logical (12, 2) -> phys (24, 4) produces smooth non-zero 24-bit light.
    let s_px = at(&enh_px, 24, 4);
    assert!(
        s_px[2] > s_px[1] && s_px[1] > s_px[0] && s_px[0] > 50,
        "HiDPI additive spot should preserve true-color channel ramp: {s_px:?}"
    );
}

/// The scene drawn at `scale` with `opts` on the GPU, as RGBA.
fn drawn_with(
    (device, queue): &(wgpu::Device, wgpu::Queue),
    s: &Scene,
    size: (u32, u32),
    scale: u32,
    opts: glasnost_render::map_gpu::RenderOptions,
    alpha: Option<&[u8]>,
) -> Vec<u8> {
    let format = glasnost_render::map_gpu::COLOR_FORMAT;
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let phys = (size.0 * scale, size.1 * scale);
    let (color, depth) = targets(device, phys, format);
    let mut r =
        MapRenderer::new_scaled(device, queue, s, format, Default::default(), scale).unwrap();
    r.sync_for_scale_opts(device, queue, s, scale, opts)
        .unwrap();
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render_lit_scaled_opts_into(
        device,
        queue,
        &mut encoder,
        (&color, &color.create_view(&Default::default())),
        &depth.create_view(&Default::default()),
        s,
        &view,
        &Filter::default(),
        &ComposeQuirks::default(),
        alpha.map(|a| (a, None)),
        scale,
        opts,
    );
    queue.submit([encoder.finish()]);
    read_texture(device, queue, &color, phys.0, phys.1)
}

/// Our own shading (enhanced visuals): an enhanced voxel's highlight fades
/// with the light as its colour does. In full shroud nothing of the voxel
/// shows, at every light the GPU draws what the CPU reference does, and
/// normal light keeps the whole highlight.
#[test]
fn an_enhanced_highlight_fades_into_the_shroud_as_on_the_cpu() {
    use glasnost_fmt::image::Rgb8;
    use glasnost_render::compose::Shade;
    use glasnost_render::map_gpu::RenderOptions;
    let Some(gpu) = device() else {
        return;
    };
    // A shade table from black through (100, 120, 90) at row 26 to twice it.
    let mut s = Scene::default();
    for r in 0..53u32 {
        let c = |v: u32| (v * r / 26).min(255) as u8;
        s.add_row_rgb([Rgb8::new(c(100), c(120), c(90)); 256]);
    }
    // Every light-alpha value along x; a strength of highlight per row.
    let size = (256u32, 24u32);
    let specs = [0u8, 1, 16, 51, 96, 255];
    let brightness = [400, 1000, 1700, 2000];
    for (k, &b) in brightness.iter().enumerate() {
        for (j, &spec) in specs.iter().enumerate() {
            let rgba = [128 + 16 * j as u8, spec, 0, 255].repeat(256);
            let image = s
                .put_shaded_palette_scaled(None, 256, 1, 1, rgba, &[1; 256])
                .unwrap();
            let mut item = flat_item(image, 0, (k * specs.len() + j) as i32);
            item.paint = Paint::Lit(Shade::new(0, 53, b));
            s.items.push(item);
        }
    }
    let alpha: Vec<u8> = (0..size.1).flat_map(|_| 0..=255u8).collect();
    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let quirks = ComposeQuirks::default();
    let cpu = s
        .compose_lit(&view, &filter, &quirks, Some(alpha.clone()))
        .to_rgba();
    let classic = drawn_with(&gpu, &s, size, 1, RenderOptions::default(), Some(&alpha));
    let differing = (0..cpu.len())
        .filter(|i| i % 4 != 3 && cpu[*i] != classic[*i])
        .count();
    assert_eq!(differing, 0, "the GPU and the CPU agree at every light");
    let opts = RenderOptions {
        true_color: true,
        ..RenderOptions::default()
    };
    let smooth = drawn_with(&gpu, &s, size, 1, opts, Some(&alpha));
    let at = |px: &[u8], x: usize, y: usize| -> [u8; 3] {
        let i = (y * size.0 as usize + x) * 4;
        [px[i], px[i + 1], px[i + 2]]
    };
    for (what, px) in [("5-6-5", &classic), ("24-bit", &smooth)] {
        for y in 0..size.1 as usize {
            assert_eq!(
                at(px, 0, y),
                [0; 3],
                "{what}, row {y}: full shroud is black"
            );
        }
        // Brightness 1000, highlight 51 of 255 against none, at full light
        // and at half (the rows differ in `mul` too, which only adds).
        let gain = |x: usize| {
            let (lit, plain) = (at(px, x, specs.len() + 3), at(px, x, specs.len()));
            i32::from(lit[0]) - i32::from(plain[0])
        };
        assert!(gain(127) >= 48, "{what}: {} at normal light", gain(127));
        assert!(gain(64) < gain(127) * 2 / 3, "{what}: {} at half", gain(64));
    }
}

/// Our own filter (Sharp): at every whole-number ratio the pixels beside an
/// edge between two texels take some of the neighbour, texel interiors stay
/// exact from 3x on, and a transparent neighbour lends nothing.
#[test]
fn sharp_blends_texel_edges_at_whole_ratios_without_halos() {
    use glasnost_fmt::image::Rgb8;
    use glasnost_render::map_gpu::RenderOptions;
    let Some(gpu) = device() else {
        return;
    };
    let mut row = [Rgb8::default(); 256];
    row[1] = Rgb8::new(200, 40, 0);
    row[2] = Rgb8::new(40, 200, 0);
    // Blue would be the halo: the transparent entry's own colour.
    row[0] = Rgb8::new(0, 0, 255);
    let mut s = Scene::default();
    s.add_row_rgb(row);
    let image = s.add_image(IndexedImage::new(4, 1, vec![0, 1, 2, 0]).unwrap());
    let mut item = flat_item(image, 2, 1);
    item.paint = Paint::Row(0);
    s.items.push(item);
    let sharp = RenderOptions {
        true_color: true,
        sharp_filter: true,
        ..RenderOptions::default()
    };
    let crisp = RenderOptions {
        sharp_filter: false,
        ..sharp
    };
    let size = (8, 3);
    for scale in 1..=4u32 {
        let line = |opts| -> Vec<[u8; 3]> {
            let px = drawn_with(&gpu, &s, size, scale, opts, None);
            let y = scale + scale / 2;
            (2 * scale..6 * scale)
                .map(|x| ((y * size.0 * scale + x) * 4) as usize)
                .map(|i| [px[i], px[i + 1], px[i + 2]])
                .collect()
        };
        let (soft, hard) = (line(sharp), line(crisp));
        if scale == 1 {
            assert_eq!(soft, hard, "nothing to filter at 1x");
            continue;
        }
        let n = scale as usize;
        // The transparent columns stay empty, and the sprite's outer edge
        // is its own colour, exact.
        assert_eq!(soft[..=n], hard[..=n], "{scale}x: left edge");
        assert_eq!(soft[3 * n - 1..], hard[3 * n - 1..], "{scale}x: right edge");
        let (a, b) = (soft[2 * n - 1], soft[2 * n]);
        assert!((150..170).contains(&a[0]), "{scale}x: blended {a:?}");
        assert!((70..90).contains(&a[1]), "{scale}x: blended {a:?}");
        assert!((70..90).contains(&b[0]), "{scale}x: blended {b:?}");
        assert!(soft.iter().all(|c| c[2] == 0), "{scale}x: no halo {soft:?}");
        if scale >= 3 {
            assert_eq!(soft[n + 1], [200, 40, 0], "{scale}x: exact interior");
        }
    }
}

/// Our own effect (HiDPI spots): only the outer corners of a beam are
/// dimmed. A solid block is even inside and along its edges at every scale,
/// and with the option off nothing changes.
#[test]
fn hidpi_spots_round_only_the_outer_corners() {
    use glasnost_render::map_gpu::RenderOptions;
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind};
    let Some(gpu) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row([0; 256]);
    // A 4 x 3 block at (2, 2) and, in a group of its own, a diagonal of two.
    let spot = |(x, y)| Spot {
        x,
        y,
        bias: -10,
        kind: SpotKind::Additive {
            rgb: [200, 200, 200],
        },
    };
    let block = (0..12).map(|i| (2 + i % 4, 2 + i / 4));
    for spots in [
        block.map(spot).collect::<Vec<_>>(),
        [(10, 2), (11, 3)].map(spot).to_vec(),
    ] {
        s.spots.push(SpotGroup {
            at: 0,
            group: Group::Effects,
            provisional: false,
            spots: std::sync::Arc::new(spots),
        });
    }
    let size = (16, 8);
    let on = RenderOptions {
        true_color: true,
        hidpi_spots: true,
        ..RenderOptions::default()
    };
    let off = RenderOptions {
        hidpi_spots: false,
        ..on
    };
    for scale in 1..=4u32 {
        let (soft, plain) = (
            drawn_with(&gpu, &s, size, scale, on, None),
            drawn_with(&gpu, &s, size, scale, off, None),
        );
        let red = |px: &[u8], x: u32, y: u32| px[((y * size.0 * scale + x) * 4) as usize];
        let full = red(&plain, 3 * scale, 3 * scale);
        assert!(full > 150);
        let (x0, y0, x1, y1) = (2 * scale, 2 * scale, 6 * scale, 5 * scale);
        let mut dimmed = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                assert_eq!(red(&plain, x, y), full, "{scale}x: the option off");
                let corner =
                    (x < x0 + scale || x >= x1 - scale) && (y < y0 + scale || y >= y1 - scale);
                let now = red(&soft, x, y);
                if !corner {
                    assert_eq!(now, full, "{scale}x: even at ({x}, {y})");
                }
                dimmed += u32::from(now < full);
            }
        }
        assert_eq!(dimmed > 0, scale > 1, "{scale}x: {dimmed} dimmed");
        if scale > 1 {
            for (x, y) in [(x0, y0), (x1 - 1, y0), (x0, y1 - 1), (x1 - 1, y1 - 1)] {
                assert!(red(&soft, x, y) < full, "{scale}x: corner ({x}, {y})");
            }
            // Where the diagonal's two pixels meet it keeps its light.
            assert_eq!(red(&soft, 11 * scale - 1, 3 * scale - 1), full);
            assert_eq!(red(&soft, 11 * scale, 3 * scale), full);
            assert!(red(&soft, 10 * scale, 2 * scale) < full);
        }
    }
}

/// A frame that gets no surface texture drops the encoder it recorded into
/// (design: render (#130)). The images its sync gave the atlas must still be
/// there for the next frame, which has nothing left to upload; so must those
/// of two syncs before one frame.
#[test]
fn synced_images_survive_a_dropped_frame() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    for row in 1..4u16 {
        s.add_row(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(97 * row) | 1
        }));
    }
    let first = s.add_image(image(16, 16, 3));
    s.items.push(flat_item(first, 0, 0));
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
    let record = |r: &mut MapRenderer, s: &Scene| {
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
        encoder
    };
    let check = |r: &mut MapRenderer, s: &Scene, what: &str| {
        let encoder = record(r, s);
        queue.submit([encoder.finish()]);
        let cpu = s.compose_lit(&view, &filter, &q, None).to_rgba();
        assert!(cpu.chunks(4).any(|p| p[..3] != [0; 3]), "{what}: drawn");
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(differing, 0, "{what}");
    };
    check(&mut r, &s, "the first frame");

    // Several images at once, so that they go up as a batch.
    for k in 0..4 {
        let added = s.add_image(image(13 + k, 9, 21 + k as u8 * 17));
        s.items.push(flat_item(added, 16, k as i32 * 12));
    }
    r.sync(&device, &queue, &s).expect("the scene syncs");
    drop(record(&mut r, &s));
    r.sync(&device, &queue, &s).expect("the scene syncs");
    check(&mut r, &s, "the frame after a dropped one");

    for batch in 0..2 {
        for k in 0..3 {
            let added = s.add_image(image(11 + k, 10, 60 + batch * 40 + k as u8 * 9));
            s.items
                .push(flat_item(added, 34 + batch as i32 * 14, k as i32 * 12));
        }
        r.sync(&device, &queue, &s).expect("the scene syncs");
    }
    check(&mut r, &s, "two syncs before a frame");
}

/// CPU vs GPU 0-diff RGB565 and <= 1 LSB true-color parity for all 7 TintModes
/// (StatusTint 1..=6 + TerrainGrade 7 with biome_fog/emissive/rho), styled shroud
/// protection gate, Paint::Additive (indexed + partial RGBA + no depth write),
/// and SpotKind::AlphaBlend (including overlapping spots).
#[test]
fn gpu_parity_status_tint_additive_alpha_blend_and_terrain_grade() {
    use glasnost_fmt::image::Rgb8;
    use glasnost_render::compose::{
        PixelLayout, Shade, StatusTint, TintMode, pack565, protection_mask,
    };
    use glasnost_render::map_gpu::RenderOptions;
    use glasnost_render::spots::{Spot, SpotGroup, SpotKind};

    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.biome_fog = [32, 96, 180, 190];

    let base_rgb = Rgb8::new(140, 180, 90);
    let bg_rgb = Rgb8::new(40, 70, 110);
    let mut row_bg = [Rgb8::default(); 256];
    let mut row_fg = [Rgb8::default(); 256];
    let mut row_black = [Rgb8::default(); 256];
    row_bg.fill(bg_rgb);
    row_fg.fill(base_rgb);
    row_black.fill(Rgb8::new(0, 0, 0));
    let r_bg = s.add_row_rgb(row_bg);
    let r_fg = s.add_row_rgb(row_fg);
    let r_blk = s.add_row_rgb(row_black);

    // 64×32 background so additive / alpha-blend / shadow read real pixels.
    let bg_img = s.add_image(IndexedImage::new(64, 32, vec![1; 64 * 32]).unwrap());
    s.items.push(Item {
        image: bg_img,
        x: 0,
        y: 0,
        test: DepthTest::Writer,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 20,
            companion: None,
        },
        paint: Paint::Row(r_bg),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    // Cast a shadow strip across x=0..64, y=16..24 to test Paint::Additive over shadows too.
    let sh_img = s.add_image(IndexedImage::new(64, 8, vec![1; 64 * 8]).unwrap());
    s.items.push(Item {
        image: sh_img,
        x: 0,
        y: 16,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 10,
            companion: None,
        },
        paint: Paint::Shadow,
        group: Group::Shadows,
        provisional: false,
        object: None,
        stack: None,
    });

    // 5×5 sprite with transparent corner holes for Rim edge detection.
    let mut spr_px = vec![1u8; 25];
    spr_px[0] = 0;
    spr_px[4] = 0;
    spr_px[20] = 0;
    spr_px[24] = 0;
    let spr = s.add_image(IndexedImage::new(5, 5, spr_px).unwrap());

    // Place all 6 StatusTint modes across row y=1 (x=2, 10, 18, 26, 34, 42).
    let tint_rgb = [230, 70, 200];
    for (idx, mode) in [
        TintMode::Mix,
        TintMode::Additive,
        TintMode::Multiply,
        TintMode::Desaturate,
        TintMode::Rim,
        TintMode::Scanline,
    ]
    .into_iter()
    .enumerate()
    {
        let shade = Shade::new(r_fg, 1, 1000).with_tint(StatusTint {
            rgb: tint_rgb,
            mode,
            intensity: 19,
        });
        s.items.push(Item {
            image: spr,
            x: 2 + (idx as i32) * 8,
            y: 1,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Lit(shade),
            group: Group::Vehicles,
            provisional: false,
            object: None,
            stack: None,
        });
    }

    // Styled shroud protection gate at x=50, y=1 (styled=true) vs x=56, y=1 (styled=false).
    let dot = s.add_image(IndexedImage::new(4, 4, vec![1; 16]).unwrap());
    let mask_k = protection_mask([9, 21, 5], PixelLayout::Rgb565);
    s.items.push(Item {
        image: dot,
        x: 50,
        y: 1,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Lit(
            Shade::new(r_blk, 1, 1000)
                .with_mask(mask_k)
                .with_styled(true),
        ),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });
    s.items.push(Item {
        image: dot,
        x: 56,
        y: 1,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Lit(
            Shade::new(r_blk, 1, 1000)
                .with_mask(mask_k)
                .with_styled(false),
        ),
        group: Group::Vehicles,
        provisional: false,
        object: None,
        stack: None,
    });

    // TerrainGrade: direct RGBA at x=2..14, y=8..14 and indexed at x=18..30, y=8..14.
    let direct_tile = s
        .add_rgba(12, 6, [190, 150, 110, 255].repeat(12 * 6), None)
        .unwrap();
    let idx_tile = s.add_image(IndexedImage::new(12, 6, vec![1; 12 * 6]).unwrap());
    s.items.push(Item {
        image: direct_tile,
        x: 2,
        y: 8,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Lit(Shade::new(r_fg, 1, 1000).with_tint(StatusTint {
            rgb: [152, 128, 104],
            mode: TintMode::TerrainGrade,
            intensity: 10,
        })),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });
    s.items.push(Item {
        image: idx_tile,
        x: 18,
        y: 8,
        test: DepthTest::Ignore,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: 0,
            companion: None,
        },
        paint: Paint::Lit(Shade::new(r_fg, 1, 1000).with_tint(StatusTint {
            rgb: [128, 128, 128],
            mode: TintMode::TerrainGrade,
            intensity: 0,
        })),
        group: Group::Tiles,
        provisional: false,
        object: None,
        stack: None,
    });

    // Paint::Additive on partial-alpha RGBA (over shadowed row y=16..22) with Multiply tint.
    let add_rgba = s
        .add_rgba(8, 6, [200, 160, 120, 160].repeat(8 * 6), None)
        .unwrap();
    s.items.push(Item {
        image: add_rgba,
        x: 4,
        y: 16,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -5,
            companion: None,
        },
        paint: Paint::Additive(
            Shade::new(r_fg, 1, 1000).with_tint(StatusTint {
                rgb: [255, 180, 90],
                mode: TintMode::Multiply,
                intensity: 20,
            }),
            200,
        ),
        group: Group::Effects,
        provisional: false,
        object: None,
        stack: None,
    });
    // Zero-opacity Paint::Additive must be a strict no-op.
    s.items.push(Item {
        image: add_rgba,
        x: 20,
        y: 16,
        test: DepthTest::Reader,
        depth: ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -5,
            companion: None,
        },
        paint: Paint::Additive(Shade::new(r_fg, 1, 1000), 0),
        group: Group::Effects,
        provisional: false,
        object: None,
        stack: None,
    });

    // Overlapping SpotKind::AlphaBlend spots (tests backdrop copy & layered pass split).
    s.spots.push(SpotGroup {
        at: s.items.len(),
        group: Group::Effects,
        provisional: false,
        spots: std::sync::Arc::new(vec![
            Spot {
                x: 40,
                y: 20,
                bias: -5,
                kind: SpotKind::AlphaBlend {
                    rgb: [240, 60, 40],
                    alpha: 150,
                },
            },
            Spot {
                x: 40,
                y: 20,
                bias: -5,
                kind: SpotKind::AlphaBlend {
                    rgb: [40, 220, 240],
                    alpha: 120,
                },
            },
            Spot {
                x: 42,
                y: 20,
                bias: -5,
                kind: SpotKind::AlphaBlend {
                    rgb: [255, 255, 255],
                    alpha: 0,
                },
            },
        ]),
    });

    // Build light-alpha map with shroud (0), dim (64), normal (127), and glow (200) bands.
    let size = (64u32, 32u32);
    let mut alpha = vec![127u8; (size.0 * size.1) as usize];
    for y in 0..size.1 as usize {
        for x in 0..size.0 as usize {
            let v = if x >= 50 && y < 6 {
                0 // shroud band covering styled=true/false test
            } else if (8..14).contains(&y) {
                match x % 4 {
                    0 => 0,
                    1 => 64,
                    2 => 127,
                    _ => 200,
                }
            } else if (8..12).contains(&x) && (16..22).contains(&y) {
                0 // shroud strip under Paint::Additive
            } else if y == 20 && x == 40 {
                80 // dimmed AlphaBlend spot
            } else {
                127
            };
            alpha[y * size.0 as usize + x] = v;
        }
    }

    let view = View {
        origin: (0, 0),
        size,
        reference: DEPTH_REFERENCE,
    };
    let filter = Filter::default();
    let q = ComposeQuirks::default();
    let cpu_frame = s.compose_lit(&view, &filter, &q, Some(alpha.clone()));
    let cpu_rgba = cpu_frame.to_rgba();

    let gpu_classic = drawn_with(
        &(device.clone(), queue.clone()),
        &s,
        size,
        1,
        RenderOptions::default(),
        Some(&alpha),
    );
    // Compare packed 5-6-5 values (exact 0-diff RGB565 parity everywhere, even over shadows).
    let mut diffs = 0usize;
    for i in 0..(size.0 * size.1) as usize {
        let c565 = pack565(Rgb8::new(
            cpu_rgba[i * 4],
            cpu_rgba[i * 4 + 1],
            cpu_rgba[i * 4 + 2],
        ));
        let g565 = pack565(Rgb8::new(
            gpu_classic[i * 4],
            gpu_classic[i * 4 + 1],
            gpu_classic[i * 4 + 2],
        ));
        if c565 != g565 {
            diffs += 1;
        }
    }
    assert_eq!(
        diffs, 0,
        "GPU RGB565 must match CPU reference with 0 differing pixels"
    );

    // Also verify true_color mode runs cleanly and stays close on exact-24-bit AlphaBlend spot.
    let gpu_tc = drawn_with(
        &(device, queue),
        &s,
        size,
        1,
        RenderOptions {
            true_color: true,
            ..Default::default()
        },
        Some(&alpha),
    );
    // Direct TerrainGrade at x=4, y=8 (a=0) must stay exact black in true_color too.
    let blk_at = (8 * size.0 as usize + 4) * 4;
    assert_eq!(&gpu_tc[blk_at..blk_at + 3], &[0, 0, 0]);
    // Direct TerrainGrade at x=5, y=8 (a=64) must be non-zero graded+fogged.
    let dim_at = (8 * size.0 as usize + 5) * 4;
    assert_ne!(&gpu_tc[dim_at..dim_at + 3], &[0, 0, 0]);
}

/// Verifies F04 (reserved 0×0 RGBA slot preserves dummy RGBA atlas and cold
/// exact-fit 2-layer indexed capacity), preflight_new / preflight_scene
/// transient vs intrinsic error reporting, and F05 completion epoch + wake.
#[test]
fn preflight_dual_atlas_empty_rgba_slot_and_retire_epoch() {
    use glasnost_render::map_gpu::{COLOR_FORMAT, RenderOptions, RetiredAtlasBytes};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    let Some((device, queue)) = device() else {
        return;
    };
    let mut s = Scene::default();
    s.add_row([0xFFFF; 256]);
    // Fill exactly 2 layers of a 64×64 indexed atlas (2 × 4096 = 8192 bytes).
    s.add_image(IndexedImage::new(64, 64, vec![1; 64 * 64]).unwrap());
    s.add_image(IndexedImage::new(64, 64, vec![2; 64 * 64]).unwrap());
    // Add a 1×1 RGBA slot and clear it to 0×0 preserving RGBA tag (F04).
    let empty_rgba = s.add_rgba(1, 1, vec![0, 0, 0, 0], None).unwrap();
    assert_eq!(s.clear_image_slot_preserving_rgba_tag(empty_rgba), 5);
    assert!(s.is_rgba(empty_rgba));

    let retired = Arc::new(RetiredAtlasBytes::new());
    let wakes = Arc::new(AtomicU64::new(0));
    let wakes_cb = Arc::clone(&wakes);
    retired.set_wake_callback(Some(Arc::new(move || {
        wakes_cb.fetch_add(1, Ordering::Relaxed);
    })));

    // Exact 2-layer indexed budget (8192 bytes) fits cold with 0 spare retry,
    // and keeps RGBA dummy because the 0×0 slot allocates nothing!
    MapRenderer::preflight_new_with_budgets(&device, &s, &retired, 1, 64, 1024 * 1024, 2 * 64 * 64)
        .expect("F04: 2 full indexed layers + 0x0 RGBA slot fit exact 2-layer budget");

    let mut r = MapRenderer::with_side_and_budgets(
        &device,
        &queue,
        &s,
        COLOR_FORMAT,
        64,
        1024 * 1024,
        2 * 64 * 64,
        Arc::clone(&retired),
        1,
    )
    .expect("renderer builds at exact 2-layer budget");
    let u = r.atlas_use();
    assert_eq!(u.layers, 2);
    assert_eq!(u.rgba_layers, 0, "0x0 RGBA slot must keep dummy RGBA atlas");

    // Fast-path preflight_scene succeeds with no changes.
    r.preflight_scene(&device, &s, &retired, 1, RenderOptions::default())
        .expect("unchanged scene preflight succeeds");

    // Adding a 3rd 64×64 indexed image intrinsically overflows 2-layer budget.
    s.add_image(IndexedImage::new(64, 64, vec![3; 64 * 64]).unwrap());
    let err = r
        .preflight_scene(&device, &s, &retired, 1, RenderOptions::default())
        .expect_err("3rd 64x64 layer overflows 2-layer indexed budget");
    assert!(err.indexed_overflow);
    assert!(!err.transient_in_flight, "does not fit even cold");
    assert!(!err.needs_live_retire);

    // Retire active renderer to queue: charges indexed bytes once (idempotent on 2nd call)
    // and bumps completed_epoch + invokes wake callback when queue drains (F05).
    let epoch_before = retired.completed_epoch();
    r.retire_to_queue(&queue);
    let after_first = retired.indexed_bytes();
    r.retire_to_queue(&queue);
    assert_eq!(
        retired.indexed_bytes(),
        after_first,
        "second retire_to_queue must not double-charge"
    );
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert_eq!(retired.indexed_bytes(), 0);
    assert_eq!(retired.rgba_bytes(), 0);
    assert!(retired.completed_epoch() > epoch_before);
    assert!(wakes.load(Ordering::Relaxed) >= 1);

    // Simulate transient in-flight retired bytes on a scene that fits cold.
    let mut fit_scene = Scene::default();
    fit_scene.add_row([0xFFFF; 256]);
    fit_scene.add_image(IndexedImage::new(64, 64, vec![1; 64 * 64]).unwrap());
    retired.indexed.fetch_add(2 * 64 * 64, Ordering::Relaxed);
    let transient = MapRenderer::preflight_new_with_budgets(
        &device,
        &fit_scene,
        &retired,
        1,
        64,
        1024 * 1024,
        2 * 64 * 64,
    )
    .expect_err("in-flight retired bytes block cold build transiently");
    assert!(transient.transient_in_flight);
    assert!(transient.indexed_overflow);
    assert!(!transient.needs_live_retire);
    retired.indexed.store(0, Ordering::Relaxed);
    MapRenderer::preflight_new_with_budgets(
        &device,
        &fit_scene,
        &retired,
        1,
        64,
        1024 * 1024,
        2 * 64 * 64,
    )
    .expect("fits cold once retired bytes drain");
}
