//! The GPU map path against the CPU reference compositor (#531) on
//! synthetic scenes. These cover linear targets, sRGB targets with
//! `VIEW_FORMATS`, tile-depth items with shadow and translucent paints
//! under every depth test, and a tile whose depth image is empty.
//! Needs a GPU adapter (software is fine). Skipped without one unless
//! `GLASNOST_REQUIRE_GPU=1`.

#![cfg(not(target_arch = "wasm32"))]

use glasnost_fmt::image::IndexedImage;
use glasnost_render::compose::{
    ComposeQuirks, DEPTH_REFERENCE, DepthTest, Paint, Profile, Shade, Translucency,
};
use glasnost_render::gpu;
use glasnost_render::map_gpu::{COLOR_FORMAT, MapRenderer, targets};
use glasnost_render::offscreen::read_texture;
use glasnost_render::scene::{Filter, Group, Item, ItemDepth, Scene, View};

fn device() -> Option<gpu::SharedDevice> {
    let required = std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1");
    match gpu::shared_device() {
        Ok(g) => Some(g),
        Err(gpu::SharedGpuError::NoAdapter(e)) if !required => {
            eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
            None
        }
        Err(gpu::SharedGpuError::NoAdapter(e)) => panic!("GLASNOST_REQUIRE_GPU=1 but {e}"),
        Err(e) => panic!("device opens: {e}"),
    }
}

const SIZE: (u32, u32) = (96, 64);

/// An invented image with a gradient of indices and transparent pixels on
/// a diagonal grid.
fn image(w: u32, h: u32, seed: u32) -> IndexedImage {
    let px = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                if (x + y + seed).is_multiple_of(11) {
                    0
                } else {
                    ((seed * 31 + x * 3 + y * 5) % 255) as u8 | 1
                }
            })
        })
        .collect();
    IndexedImage::new(w, h, px).unwrap()
}

/// An invented tile depth image.
fn depth_image(w: u32, h: u32) -> IndexedImage {
    let px = (0..h)
        .flat_map(|y| (0..w).map(move |x| ((h - y) * 2 + x % 5) as u8))
        .collect();
    IndexedImage::new(w, h, px).unwrap()
}

/// A scene with three invented palette rows.
fn with_rows() -> Scene {
    let mut s = Scene::default();
    for r in 0..3u16 {
        s.add_row(std::array::from_fn(|i| {
            (i as u16)
                .wrapping_mul(2971)
                .wrapping_add(r.wrapping_mul(7919))
        }));
    }
    s
}

fn item(image: u32, (x, y): (i32, i32), test: DepthTest, depth: ItemDepth, paint: Paint) -> Item {
    Item {
        image,
        x,
        y,
        test,
        depth,
        paint,
        group: Group::Buildings,
        provisional: false,
        object: None,
        stack: None,
    }
}

fn flat(bias: i32) -> ItemDepth {
    ItemDepth::Profile {
        profile: Profile::Flat,
        bias,
        companion: None,
    }
}

fn translucent(code: i32) -> Paint {
    Paint::Translucent(
        Shade::new(1, 1, 1000),
        Translucency::from_code(code).unwrap(),
    )
}

/// The scene drawn on the GPU into a target of `format` and read back.
fn gpu_picture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    s: &Scene,
    format: wgpu::TextureFormat,
    q: &ComposeQuirks,
) -> Vec<u8> {
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let mut r = MapRenderer::new(device, queue, s, format).expect("scene uploads");
    let (color, depth) = targets(device, SIZE, format);
    let mut encoder = device.create_command_encoder(&Default::default());
    r.render(
        device,
        queue,
        &mut encoder,
        &color,
        &depth.create_view(&Default::default()),
        s,
        &view,
        &Filter::default(),
        q,
    );
    queue.submit([encoder.finish()]);
    read_texture(device, queue, &color, SIZE.0, SIZE.1)
}

/// The CPU reference's picture of the scene.
fn cpu_picture(s: &Scene, q: &ComposeQuirks) -> Vec<u8> {
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    s.compose(&view, &Filter::default(), q).to_rgba()
}

/// The pixels whose packed 5-6-5 colours differ. A shadow's low display
/// bits differ by design (#79: the GPU halves the 8-bit channels), so the
/// two pictures are compared on the packed colours.
fn packed_differences(cpu: &[u8], gpu: &[u8]) -> Vec<(usize, [u8; 4], [u8; 4])> {
    let packed = |p: &[u8]| (p[0] >> 3, p[1] >> 2, p[2] >> 3);
    cpu.chunks(4)
        .zip(gpu.chunks(4))
        .enumerate()
        .filter(|(_, (a, b))| packed(a) != packed(b))
        .map(|(i, (a, b))| (i, [a[0], a[1], a[2], a[3]], [b[0], b[1], b[2], b[3]]))
        .collect()
}

fn assert_agree(cpu: &[u8], gpu: &[u8], what: &str) {
    let d = packed_differences(cpu, gpu);
    assert!(
        d.is_empty(),
        "{what}: {} pixels differ, the first (index, cpu, gpu) {:?}",
        d.len(),
        d.first()
    );
}

/// spec: S-0102 claim 26, S-0616 claim 28. Shadows and particles
/// use nonzero mask coverage, independent of the source colour.
#[test]
fn rgba_masks_preserve_shadow_and_particle_paints() {
    let mut s = with_rows();
    let ground = s.add_image(IndexedImage::new(8, 2, vec![49; 16]).unwrap());
    s.items.push(item(
        ground,
        (0, 0),
        DepthTest::Writer,
        flat(0),
        Paint::Row(0),
    ));
    let original = s.add_image(IndexedImage::new(4, 1, vec![0, 1, 1, 1]).unwrap());
    let mask = s
        .add_rgba(
            4,
            1,
            [0, 1, 128, 255]
                .into_iter()
                .flat_map(|a| [255, 32, 127, a])
                .collect(),
            None,
        )
        .unwrap();
    for (x, image) in [(0, original), (4, mask)] {
        s.items.push(item(
            image,
            (x, 0),
            DepthTest::Reader,
            flat(-1),
            Paint::Shadow,
        ));
        s.items.push(item(
            image,
            (x, 1),
            DepthTest::Reader,
            flat(-1),
            Paint::Pixel(glasnost_fmt::image::Rgb8::new(180, 90, 240)),
        ));
    }
    let q = ComposeQuirks::default();
    let cpu = cpu_picture(&s, &q);
    for row in &cpu.as_chunks::<{ 4 * SIZE.0 as usize }>().0[..2] {
        assert_ne!(&row[..4], &row[4..8]);
        assert_eq!(&row[..16], &row[16..32]);
    }
    if let Some(gpu::SharedDevice { device, queue, .. }) = device() {
        assert_agree(
            &cpu,
            &gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q),
            "RGBA masks",
        );
    }
}

/// A mixed sprite must be able to reference every visible legacy index.
/// Use deliberately different literal RGB so a wrong lookup is visible.
#[test]
fn rgba_preserves_all_visible_indices_through_shading() {
    let mut s = with_rows();
    let indices: Vec<_> = (1..=255).collect();
    let original = s.add_image(IndexedImage::new(17, 15, indices.clone()).unwrap());
    let mixed = s
        .add_rgba(17, 15, [255, 32, 127, 255].repeat(255), Some(&indices))
        .unwrap();
    for (x, image) in [(0, original), (17, mixed)] {
        s.items.push(item(
            image,
            (x, 0),
            DepthTest::Reader,
            flat(0),
            Paint::Lit(Shade::new(0, 3, 500)),
        ));
    }
    let q = ComposeQuirks::default();
    let cpu = cpu_picture(&s, &q);
    for row in &cpu.as_chunks::<{ 4 * SIZE.0 as usize }>().0[..15] {
        assert_eq!(&row[..17 * 4], &row[17 * 4..34 * 4]);
    }
    if let Some(gpu::SharedDevice { device, queue, .. }) = device() {
        assert_agree(
            &cpu,
            &gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q),
            "all palette entries",
        );
    }
}

/// Design: optional RGBA art keeps coverage, the depth rules (S-0102)
/// and the light-alpha plane (S-0110) in both compositors.
#[test]
fn direct_colour_respects_alpha_picking_depth_and_light() {
    let q = ComposeQuirks::default();
    let f = Filter::default();
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let mut s = Scene::default();
    let mut palette = [31; 256];
    palette[16] = 0x07e0;
    s.add_row(palette);
    let under = s.add_image(IndexedImage::new(6, 1, vec![2; 6]).unwrap());
    let mut ground = item(under, (0, 0), DepthTest::Writer, flat(0), Paint::Row(0));
    ground.object = Some(1);
    s.items.push(ground);
    let mask = s
        .add_rgba(
            5,
            1,
            [0, 128, 255, 255, 255]
                .into_iter()
                .flat_map(|a| [255, 0, 0, a])
                .collect(),
            Some(&[0, 0, 0, 16, 0]),
        )
        .unwrap();
    assert!(!s.resize_image(mask + 1, IndexedImage::empty()));
    assert!(!s.replace_image(mask, IndexedImage::new(5, 1, vec![1; 5]).unwrap()));
    let mut top = item(
        mask,
        (0, 0),
        DepthTest::Writer,
        flat(-1),
        Paint::Lit(Shade::new(0, 1, 1000)),
    );
    top.object = Some(2);
    s.items.push(top);
    let hidden = s.add_rgba(2, 1, vec![255; 8], None).unwrap();
    s.items.push(item(
        hidden,
        (4, 0),
        DepthTest::Reader,
        flat(-1),
        Paint::Row(0),
    ));
    let cpu = s.compose(&view, &f, &q);
    assert_eq!(
        &cpu.color[..6],
        &[31, (16 << 11) | 15, 0xf800, 0x07e0, 0xf800, 0xffff]
    );
    assert_eq!(cpu.depth[0], cpu.depth[1] + 1);
    assert_eq!(s.object_at(0, 0, &view, &f, &q), Some(1));
    assert_eq!(s.object_at(1, 0, &view, &f, &q), Some(2));
    assert_eq!(
        s.compose_lit(&view, &f, &q, Some(vec![0; (SIZE.0 * SIZE.1) as usize]))
            .color[2],
        0
    );
    for (i, paint) in [
        Paint::Lit(Shade::new(0, 1, 675).with_mask(31)),
        translucent(2),
        Paint::Row(0),
    ]
    .into_iter()
    .enumerate()
    {
        s.items.push(item(
            mask,
            (i as i32 - 1, 1),
            DepthTest::Reader,
            flat(0),
            paint,
        ));
    }
    if let Some(gpu::SharedDevice { device, queue, .. }) = device() {
        assert_agree(
            &cpu_picture(&s, &q),
            &gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q),
            "RGBA atlas",
        );
    }
}

/// design: render (#531): a target of COLOR_FORMAT's sRGB form, which `MapRenderer::new` takes,
/// holds the same bytes as a COLOR_FORMAT target and the CPU reference's packed colours, with
/// the masked (S-0102 claim 34, F9), translucent (claim 32, F8) and shadow (claim 26, F7) paints
/// that compute on the stored bytes.
#[test]
fn an_srgb_target_holds_the_bytes_of_the_reference() {
    let Some(gpu::SharedDevice {
        device,
        queue,
        downlevel_flags,
        ..
    }) = device()
    else {
        return;
    };
    let mut s = with_rows();
    let ground = s.add_image(
        IndexedImage::new(SIZE.0, SIZE.1, vec![77; (SIZE.0 * SIZE.1) as usize]).unwrap(),
    );
    let body = s.add_image(image(40, 30, 3));
    s.items.push(item(
        ground,
        (0, 0),
        DepthTest::Writer,
        flat(0),
        Paint::Row(0),
    ));
    s.items.push(item(
        body,
        (4, 4),
        DepthTest::Writer,
        flat(-10),
        Paint::Lit(Shade::new(2, 1, 1000).with_mask(0x0821)),
    ));
    for (k, code) in [1, 2, 3].into_iter().enumerate() {
        let k = k as i32;
        s.items.push(item(
            body,
            (20 + 14 * k, 10 + 6 * k),
            DepthTest::Reader,
            flat(-20 - k),
            translucent(code),
        ));
    }
    s.items.push(item(
        body,
        (50, 30),
        DepthTest::Writer,
        flat(-40),
        Paint::Shadow,
    ));
    let q = ComposeQuirks::default();
    let cpu = cpu_picture(&s, &q);
    let plain = gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q);
    assert_agree(&cpu, &plain, "a COLOR_FORMAT target");
    // The map pass uses a linear view of an sRGB texture (design: #531).
    // Some downlevel adapters support only the texture's own format.
    if !downlevel_flags.contains(wgpu::DownlevelFlags::VIEW_FORMATS) {
        eprintln!("linear target verified, sRGB view unsupported (missing VIEW_FORMATS)");
        return;
    }
    let srgb = gpu_picture(&device, &queue, &s, COLOR_FORMAT.add_srgb_suffix(), &q);
    assert_agree(&cpu, &srgb, "an sRGB target");
    assert!(srgb == plain, "the sRGB target holds the same bytes");
}

/// spec: S-0102 claim 9 (a tile pixel is drawn where depth ≤ stored; a tile without depth data does
/// not touch the buffer), claims 10 and 25 (the other tests), claim 26, F7 (a shadow), claim 27
/// (quirks.cell_pass_shadows_write_depth), claim 32, F8 (a translucent paint), F3 (a tile's depth):
/// tile-depth items with shadow and translucent paints under each depth test, and without depth
/// data, draw on the GPU as on the CPU reference (#531), with the switch on and off; readers drawn
/// last over all of them show the depth each stored.
#[test]
fn tile_depth_items_paint_as_the_reference_under_every_test() {
    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };
    let mut s = with_rows();
    let td = s.add_image(depth_image(40, 20));
    let tile = s.add_image(image(40, 20, 5));
    // The ground: opaque tiles over the view.
    for k in 0..15 {
        let (x, y) = ((k % 5) * 20 - 4, (k / 5) * 20 + (k % 2) * 6);
        s.items.push(item(
            tile,
            (x, y),
            DepthTest::Tile,
            ItemDepth::Tile {
                depth: Some(td),
                reference_row: y + k % 3,
            },
            Paint::Row(0),
        ));
    }
    let tests = [
        DepthTest::Tile,
        DepthTest::Writer,
        DepthTest::Reader,
        DepthTest::Ignore,
    ];
    let paints = [Paint::Shadow, translucent(2), translucent(1)];
    let mut n = 0;
    for paint in paints {
        for test in tests {
            for depth in [Some(td), None] {
                let (x, y) = ((n % 6) * 14 - 2, (n / 6) * 12 + 2);
                s.items.push(item(
                    tile,
                    (x, y),
                    test,
                    ItemDepth::Tile {
                        depth,
                        // Some a little nearer than the ground, some a little farther.
                        reference_row: y + (n % 5) - 2,
                    },
                    paint,
                ));
                n += 1;
            }
        }
    }
    // Readers over everything: where an item above stored a nearer depth, they are hidden.
    let probe = s.add_image(IndexedImage::new(SIZE.0, 4, vec![9; (SIZE.0 * 4) as usize]).unwrap());
    for y in (0..SIZE.1 as i32).step_by(8) {
        s.items.push(item(
            probe,
            (0, y),
            DepthTest::Reader,
            flat(-8),
            Paint::Row(2),
        ));
    }
    for on in [true, false] {
        let q = ComposeQuirks {
            cell_pass_shadows_write_depth: on,
        };
        let cpu = cpu_picture(&s, &q);
        let gpu = gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q);
        assert_agree(&cpu, &gpu, &format!("switch {on}"));
    }
}

/// spec: S-0102 F3 (a tile pixel's depth is e + d(t + 30), e its depth image's value; the CPU
/// reads e = 0 where the image has none): a tile whose depth image is empty (0 × 0) is drawn
/// with e = 0 on the GPU as on the CPU reference (#531), and stores that depth.
#[test]
fn a_tile_with_an_empty_depth_image_is_drawn_with_e_0() {
    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };
    let mut s = with_rows();
    let empty = s.add_image(IndexedImage::new(0, 0, Vec::new()).unwrap());
    let tile = s.add_image(image(40, 20, 7));
    for (k, (x, y)) in [(0, 0), (30, 10), (60, 30)].into_iter().enumerate() {
        s.items.push(item(
            tile,
            (x, y),
            DepthTest::Tile,
            ItemDepth::Tile {
                depth: Some(empty),
                reference_row: y,
            },
            Paint::Row(k % 2),
        ));
    }
    let probe = s.add_image(image(SIZE.0, 6, 2));
    for y in [4, 18, 40] {
        s.items.push(item(
            probe,
            (0, y),
            DepthTest::Reader,
            flat(-30),
            Paint::Row(2),
        ));
    }
    let q = ComposeQuirks::default();
    let cpu = cpu_picture(&s, &q);
    assert!(
        cpu.chunks(4).filter(|p| p[..3] != [0, 0, 0]).count() > 0,
        "the reference draws the tiles"
    );
    let gpu = gpu_picture(&device, &queue, &s, COLOR_FORMAT, &q);
    assert_agree(&cpu, &gpu, "an empty depth image");
}

#[test]
fn scaled_render_preserves_legacy_invariance_and_resolves_hd_subpixels() {
    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };
    let mut s = with_rows();
    let tile = s.add_image(image(30, 18, 3));
    let tdepth = s.add_image(depth_image(30, 18));
    s.items.push(item(
        tile,
        (0, 0),
        DepthTest::Tile,
        ItemDepth::Tile {
            depth: Some(tdepth),
            reference_row: 0,
        },
        Paint::Row(0),
    ));
    s.items.push(item(
        tile,
        (10, 4),
        DepthTest::Reader,
        flat(-10),
        translucent(2),
    ));

    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let q = ComposeQuirks::default();
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).unwrap();
    // Legacy-only scene keeps dummy RGBA atlas (`rgba_side == 0`).
    assert_eq!(r.atlas_use().rgba_side, 0);

    let render_at = |r: &mut MapRenderer, s: &Scene, scale: u32| -> Vec<u8> {
        let phys = (SIZE.0 * scale, SIZE.1 * scale);
        let (color, depth) = targets(&device, phys, COLOR_FORMAT);
        let cv = color.create_view(&Default::default());
        let dv = depth.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        r.render_lit_scaled_into(
            &device,
            &queue,
            &mut enc,
            (&color, &cv),
            &dv,
            s,
            &view,
            &Filter::default(),
            &q,
            None,
            scale,
        );
        queue.submit([enc.finish()]);
        read_texture(&device, &queue, &color, phys.0, phys.1)
    };

    let base_1x = render_at(&mut r, &s, 1);
    for scale in [2u32, 3] {
        let scaled = render_at(&mut r, &s, scale);
        let pw = (SIZE.0 * scale) as usize;
        for y in 0..SIZE.1 as usize {
            for x in 0..SIZE.0 as usize {
                let b = (y * SIZE.0 as usize + x) * 4;
                for dy in 0..scale as usize {
                    for dx in 0..scale as usize {
                        let p = ((y * scale as usize + dy) * pw + (x * scale as usize + dx)) * 4;
                        assert_eq!(
                            &scaled[p..p + 4],
                            &base_1x[b..b + 4],
                            "legacy invariance at scale {scale} ({x},{y}) sub ({dx},{dy})"
                        );
                    }
                }
            }
        }
    }

    // Add a 2× HD sprite (4 × 4 physical => 2 × 2 logical) with distinct quadrant colours
    // to verify dummy promotion + distinct subpixels at S = 2 + exact CPU parity at S = 1.
    let mut hd_rgba = vec![0u8; 4 * 4 * 4];
    let colours = [
        [248, 0, 0, 255],
        [0, 252, 0, 255],
        [0, 0, 248, 255],
        [248, 252, 0, 255],
    ];
    for py in 0..4 {
        for px in 0..4 {
            let c = colours[(py % 2) * 2 + (px % 2)];
            let at = (py * 4 + px) * 4;
            hd_rgba[at..at + 4].copy_from_slice(&c);
        }
    }
    let hd_id = s.add_rgba_scaled(4, 4, 2, hd_rgba, None).unwrap();
    s.items.push(item(
        hd_id,
        (40, 20),
        DepthTest::Ignore,
        flat(0),
        Paint::Row(0),
    ));
    r.sync_for_scale(&device, &queue, &s, 2).unwrap();
    assert!(r.atlas_use().rgba_side > 0, "dummy RGBA atlas promoted");

    let at_2x = render_at(&mut r, &s, 2);
    let pw = (SIZE.0 * 2) as usize;
    let px_at = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * pw + x) * 4;
        [at_2x[i], at_2x[i + 1], at_2x[i + 2], at_2x[i + 3]]
    };
    // Logical (40, 20) covers physical (80..82, 40..42) with four distinct colours.
    assert_eq!(px_at(80, 40)[0], 255);
    assert_eq!(px_at(81, 40)[1], 255);
    assert_eq!(px_at(80, 41)[2], 255);
    assert_eq!(px_at(81, 41)[0], 255);
    assert_eq!(px_at(81, 41)[1], 255);

    // At S = 1, GPU matches CPU center-texel sampling pixel for pixel.
    let cpu = cpu_picture(&s, &q);
    let gpu_1x = render_at(&mut r, &s, 1);
    assert_agree(&cpu, &gpu_1x, "2x HD sprite at S = 1");
}

#[test]
fn wide_rgba_sprite_over_1024_px_and_inplace_repack_under_tight_budget() {
    use std::sync::Arc;

    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };
    let mut s = with_rows();
    // 1200 × 2 RGBA sprite (> 1024 px, impossible in the old 4x-width R8Uint atlas!).
    let wide_w = 1200u32;
    let wide_h = 2u32;
    let mut wide = vec![0u8; (wide_w * wide_h * 4) as usize];
    for p in wide.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[0, 252, 0, 255]);
    }
    let wid = s.add_rgba_scaled(wide_w, wide_h, 2, wide, None).unwrap();
    s.items
        .push(item(wid, (0, 0), DepthTest::Ignore, flat(0), Paint::Row(0)));
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).unwrap();
    assert!(r.atlas_use().rgba_side >= 2048);
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let (color, depth) = targets(&device, SIZE, COLOR_FORMAT);
    let cv = color.create_view(&Default::default());
    let dv = depth.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    r.render_lit_into(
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
    );
    queue.submit([enc.finish()]);
    let px = read_texture(&device, &queue, &color, SIZE.0, SIZE.1);
    assert_eq!(&px[..3], &[0, 255, 0], "wide >1024px RGBA sprite draws");

    // Test tight RGBA budget: 64×64×2 = 32 KiB atlas, budget = 40 KiB (cannot grow to 4 layers = 64 KiB!).
    // Adding several 2× (32×32) HD sprites forces in-place repack by stepping them down to 1× (16×16).
    let mut s2 = with_rows();
    let retired = Arc::new(glasnost_render::map_gpu::RetiredAtlasBytes::new());
    let mut r2 = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s2,
        COLOR_FORMAT,
        64,
        40 * 1024,
        Arc::clone(&retired),
        2,
    )
    .unwrap();
    for k in 0..10u32 {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for p in rgba.as_chunks_mut::<4>().0 {
            p.copy_from_slice(&[(k * 20) as u8, 252, 0, 255]);
        }
        s2.add_rgba_scaled(32, 32, 2, rgba, None).unwrap();
    }
    // Syncing 10 × 32×32 sprites into 64×64×2 (max 8 × 32×32 slots) with 40 KiB budget
    // cannot grow to 4 layers, so it must repack in place at 1× (16×16) on the same 2 layers!
    r2.sync_for_scale(&device, &queue, &s2, 2).unwrap();
    assert_eq!(
        r2.atlas_use().rgba_layers,
        2,
        "repacked in place without growing"
    );
    // Now add way too many 1× sprites (64×64 each) to prove exhaustion returns UploadError cleanly.
    for _ in 0..4 {
        s2.add_rgba(64, 64, vec![255; 64 * 64 * 4], None).unwrap();
    }
    assert!(
        r2.sync_for_scale(&device, &queue, &s2, 2).is_err(),
        "unplaceable 1x set must return UploadError instead of silent drop"
    );
}

/// A 3× RGBA sprite forced into `reduced == true` at `S = 2` (`3x -> 2x`)
/// samples its corners `(0,0),(2,0),(0,2),(2,2)` at `S = 2`, then when `S`
/// drops to `1` it must step down directly from canonical `3x -> 1x` (picking
/// center texel `(1,1)`), NOT chained `3 -> 2 -> 1`, matching CPU exactly.
#[test]
fn reduced_3x_sprite_retargets_directly_from_canonical_on_scale_drop() {
    use glasnost_render::map_gpu::RetiredAtlasBytes;
    use std::sync::Arc;

    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };

    // Build a 3× sprite of logical size 16×16 (48×48 physical) where every
    // 3×3 block has center (1, 1) = GREEN and all 8 surrounding texels = RED.
    // `3 -> 2` center_texel picks {0, 2} (RED only!); direct `3 -> 1` picks
    // {1} (GREEN only!). Chained `3 -> 2 -> 1` would wrongly yield RED.
    let make_3x_center_green = || -> Vec<u8> {
        let mut rgba = vec![0u8; 48 * 48 * 4];
        for py in 0..48usize {
            for px in 0..48usize {
                let c = if px % 3 == 1 && py % 3 == 1 {
                    [0, 252, 0, 255]
                } else {
                    [248, 0, 0, 255]
                };
                let at = (py * 48 + px) * 4;
                rgba[at..at + 4].copy_from_slice(&c);
            }
        }
        rgba
    };

    let render_at = |r: &mut MapRenderer, s: &Scene, scale: u32| -> Vec<u8> {
        let view = View {
            origin: (0, 0),
            size: SIZE,
            reference: DEPTH_REFERENCE,
        };
        let phys = (SIZE.0 * scale, SIZE.1 * scale);
        let (color, depth) = targets(&device, phys, COLOR_FORMAT);
        let cv = color.create_view(&Default::default());
        let dv = depth.create_view(&Default::default());
        let mut enc = device.create_command_encoder(&Default::default());
        r.render_lit_scaled_into(
            &device,
            &queue,
            &mut enc,
            (&color, &cv),
            &dv,
            s,
            &view,
            &Filter::default(),
            &ComposeQuirks::default(),
            None,
            scale,
        );
        queue.submit([enc.finish()]);
        read_texture(&device, &queue, &color, phys.0, phys.1)
    };

    // Case 1: tight budget (`side = 64`, `budget = 40 KiB`) with three 48×48
    // 3× sprites: 3× canonical needs 3 layers (48 KiB > 40 KiB), so all three
    // are forced into `reduced == true` at `2×` (32×32, 2 layers = 32 KiB).
    let mut s = with_rows();
    for k in 0..3 {
        let id = s
            .add_rgba_scaled(48, 48, 3, make_3x_center_green(), None)
            .unwrap();
        s.items.push(item(
            id,
            (4 + k * 20, 8),
            DepthTest::Ignore,
            flat(0),
            Paint::Row(0),
        ));
    }
    let mut r = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s,
        COLOR_FORMAT,
        64,
        40 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        2,
    )
    .expect("3x sprites fit reduced at 2x");
    assert_eq!(r.atlas_use().rgba_layers, 2);

    // At S = 2, the 3× -> 2× residents have only RED corner texels.
    let at_2x = render_at(&mut r, &s, 2);
    let pw = (SIZE.0 * 2) as usize;
    let p_2x = ((8 * 2) * pw + (4 * 2)) * 4;
    assert_eq!(
        (
            &at_2x[p_2x] >> 3,
            &at_2x[p_2x + 1] >> 2,
            &at_2x[p_2x + 2] >> 3
        ),
        (31, 0, 0),
        "at S = 2 reduced 3x->2x must sample RED corners"
    );

    // Switch to S = 1: reduced residents must step down directly from canonical
    // 3× -> 1× (GREEN center), matching CPU pixel-for-pixel.
    r.sync_for_scale(&device, &queue, &s, 1).unwrap();
    assert_eq!(r.atlas_use().rgba_layers, 2);
    let at_1x = render_at(&mut r, &s, 1);
    let p_1x = (8 * SIZE.0 as usize + 4) * 4;
    assert_eq!(
        (
            &at_1x[p_1x] >> 3,
            &at_1x[p_1x + 1] >> 2,
            &at_1x[p_1x + 2] >> 3
        ),
        (0, 63, 0),
        "at S = 1 direct 3x->1x must sample GREEN center, not chained 3->2->1 RED"
    );
    let cpu = cpu_picture(&s, &ComposeQuirks::default());
    assert_agree(&cpu, &at_1x, "budget-reduced 3x sprite after S = 2 -> 1");

    // Case 2: small `side = 32` forces a single 48×48 (3×) sprite into `2×`
    // (`32×32`) at `S = 2`, then `1×` (`16×16`) at `S = 1`.
    let mut s_small = with_rows();
    let id_small = s_small
        .add_rgba_scaled(48, 48, 3, make_3x_center_green(), None)
        .unwrap();
    s_small.items.push(item(
        id_small,
        (10, 10),
        DepthTest::Ignore,
        flat(0),
        Paint::Row(0),
    ));
    let mut r_small = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s_small,
        COLOR_FORMAT,
        32,
        1024 * 1024,
        Arc::new(RetiredAtlasBytes::new()),
        2,
    )
    .expect("small side forces 3x->2x");
    let small_2x = render_at(&mut r_small, &s_small, 2);
    let ps2 = ((10 * 2) * pw + (10 * 2)) * 4;
    assert_eq!(
        (
            &small_2x[ps2] >> 3,
            &small_2x[ps2 + 1] >> 2,
            &small_2x[ps2 + 2] >> 3
        ),
        (31, 0, 0),
        "small-side S = 2 must be RED"
    );
    r_small
        .sync_for_scale(&device, &queue, &s_small, 1)
        .unwrap();
    let small_1x = render_at(&mut r_small, &s_small, 1);
    let cpu_small = cpu_picture(&s_small, &ComposeQuirks::default());
    assert_agree(
        &cpu_small,
        &small_1x,
        "small-side 3x sprite after S = 2 -> 1",
    );
}

/// Dropping an unsubmitted `CommandEncoder`, performing an in-place RGBA
/// repack, rendering with exact CPU parity, and calling `retire_to_queue`
/// drains `retired_bytes` back to `0` once the queue finishes submitted work.
#[test]
fn dropped_encoder_inplace_repack_parity_and_retire_drains_bytes() {
    use glasnost_render::map_gpu::RetiredAtlasBytes;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    let Some(gpu::SharedDevice { device, queue, .. }) = device() else {
        return;
    };
    let retired = Arc::new(RetiredAtlasBytes::new());
    let mut s = with_rows();
    for k in 0..4u32 {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for p in rgba.as_chunks_mut::<4>().0 {
            p.copy_from_slice(&[(30 + k * 40) as u8, 200, 90, 255]);
        }
        let id = s.add_rgba_scaled(32, 32, 2, rgba, None).unwrap();
        s.items.push(item(
            id,
            ((k * 18) as i32, 4),
            DepthTest::Ignore,
            flat(0),
            Paint::Row(0),
        ));
    }

    let mut r = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &s,
        COLOR_FORMAT,
        64,
        40 * 1024,
        Arc::clone(&retired),
        2,
    )
    .expect("initial 2x RGBA sprites fit in 64x64x2");
    assert_eq!(r.atlas_use().rgba_layers, 2);

    // Record into a CommandEncoder and drop it WITHOUT submitting.
    let view = View {
        origin: (0, 0),
        size: SIZE,
        reference: DEPTH_REFERENCE,
    };
    let q = ComposeQuirks::default();
    {
        let phys = (SIZE.0 * 2, SIZE.1 * 2);
        let (color, depth) = targets(&device, phys, COLOR_FORMAT);
        let cv = color.create_view(&Default::default());
        let dv = depth.create_view(&Default::default());
        let mut dropped_enc = device.create_command_encoder(&Default::default());
        r.render_lit_scaled_into(
            &device,
            &queue,
            &mut dropped_enc,
            (&color, &cv),
            &dv,
            &s,
            &view,
            &Filter::default(),
            &q,
            None,
            2,
        );
        drop(dropped_enc);
    }

    // Add 6 more 2× (32×32) sprites -> total 10 overflows 64×64×2 (8 slots)
    // under 40 KiB budget, forcing in-place repack at 1× (16×16).
    for k in 4..10u32 {
        let mut rgba = vec![0u8; 32 * 32 * 4];
        for p in rgba.as_chunks_mut::<4>().0 {
            p.copy_from_slice(&[20, (40 + k * 20) as u8, 220, 255]);
        }
        let id = s.add_rgba_scaled(32, 32, 2, rgba, None).unwrap();
        s.items.push(item(
            id,
            (((k - 4) * 16) as i32, 24),
            DepthTest::Ignore,
            flat(0),
            Paint::Row(0),
        ));
    }
    r.sync_for_scale(&device, &queue, &s, 2)
        .expect("in-place repack fits");
    assert_eq!(r.atlas_use().rgba_layers, 2);

    // Render at S = 1 and verify exact CPU pixel parity.
    r.sync_for_scale(&device, &queue, &s, 1).unwrap();
    let (color, depth) = targets(&device, SIZE, COLOR_FORMAT);
    let cv = color.create_view(&Default::default());
    let dv = depth.create_view(&Default::default());
    let mut enc = device.create_command_encoder(&Default::default());
    r.render_lit_scaled_into(
        &device,
        &queue,
        &mut enc,
        (&color, &cv),
        &dv,
        &s,
        &view,
        &Filter::default(),
        &q,
        None,
        1,
    );
    queue.submit([enc.finish()]);
    let gpu = read_texture(&device, &queue, &color, SIZE.0, SIZE.1);
    let cpu = cpu_picture(&s, &q);
    assert_agree(&cpu, &gpu, "dropped encoder + in-place repack");

    // Retire active RGBA + indexed atlas bytes to queue and verify drain to 0
    // after queue submission + device poll.
    let expected_retired_rgba = 64u64 * 64 * 2 * 4;
    let expected_retired_indexed = u64::from(r.atlas_use().side)
        * u64::from(r.atlas_use().side)
        * u64::from(r.atlas_use().layers);
    assert_eq!(r.atlas_use().rgba_side, 64);
    assert_eq!(r.atlas_use().rgba_layers, 2);
    let epoch_before = retired.completed_epoch();
    r.retire_to_queue(&queue);
    assert_eq!(r.atlas_use().rgba_side, 0, "retire marks rgba_dummy");
    assert_eq!(r.atlas_use().rgba_layers, 0, "retire clears rgba_layers");
    assert_eq!(r.atlas_use().layers, 0, "retire clears indexed layers");
    let before_poll_rgba = retired.rgba_bytes();
    assert!(
        before_poll_rgba == expected_retired_rgba || before_poll_rgba == 0,
        "retired RGBA bytes must equal {expected_retired_rgba} (or 0 if already polled), got {before_poll_rgba}"
    );
    let before_poll_indexed = retired.indexed_bytes();
    assert!(
        before_poll_indexed == expected_retired_indexed || before_poll_indexed == 0,
        "retired indexed bytes must equal {expected_retired_indexed} (or 0 if already polled), got {before_poll_indexed}"
    );
    queue.submit([]);
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    assert_eq!(
        retired.rgba_bytes(),
        0,
        "retired RGBA bytes must drain back to 0 after queue completion"
    );
    assert_eq!(
        retired.indexed_bytes(),
        0,
        "retired indexed bytes must drain back to 0 after queue completion"
    );
    assert!(
        retired.completed_epoch() > epoch_before,
        "completed_epoch must advance after queue completion"
    );

    // A fresh renderer constructed with non-zero in-flight retired bytes must
    // include them in `initial_bytes` / `peak_bytes`.
    let inflight = Arc::new(RetiredAtlasBytes::new());
    inflight
        .rgba
        .store(expected_retired_rgba, Ordering::Relaxed);
    let fresh = MapRenderer::with_side_and_budget(
        &device,
        &queue,
        &with_rows(),
        COLOR_FORMAT,
        64,
        1024 * 1024,
        inflight,
        1,
    )
    .unwrap();
    assert!(
        fresh.atlas_use().peak_bytes >= fresh.atlas_use().allocated_bytes + expected_retired_rgba,
        "initial peak_bytes must include in-flight retired bytes"
    );
}
