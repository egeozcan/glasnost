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
