//! Renders the 2D batch offscreen and compares every pixel with the CPU
//! reference. Needs a GPU adapter; skipped without one unless
//! `GLASNOST_REQUIRE_GPU=1` is set.

#![cfg(not(target_arch = "wasm32"))]

use std::collections::BTreeMap;

use glasnost_render::batch2d::{self, Atlas, Batch2d, CpuImage, Quad};
use glasnost_render::gpu;
use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};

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

fn palette(seed: u8) -> [u8; 1024] {
    let mut p = [0u8; 1024];
    for i in 0..256usize {
        p[i * 4] = (i as u8).wrapping_mul(3).wrapping_add(seed);
        p[i * 4 + 1] = (i as u8) ^ seed;
        p[i * 4 + 2] = 255 - i as u8;
        p[i * 4 + 3] = 255;
    }
    p
}

#[test]
fn batch_pixels_match_the_cpu_reference() {
    let Some((device, queue)) = device() else {
        return;
    };
    let (w, h) = (64u32, 48u32);
    let mut atlas = Atlas::default();
    let sprite: Vec<u8> = (0..12 * 10)
        .map(|i| if i % 7 == 0 { 0 } else { (i % 40 + 16) as u8 })
        .collect();
    let sr = atlas.add(12, 10, &sprite).unwrap();
    let glyph: Vec<u8> = (0..5 * 7).map(|i| u8::from(i % 3 == 0)).collect();
    let gr = atlas.add(5, 7, &glyph).unwrap();
    let mut rows = [palette(0), palette(77), palette(35), palette(90)];
    for (i, p) in rows[2..]
        .iter_mut()
        .flat_map(|r| r.as_chunks_mut::<4>().0.iter_mut())
        .enumerate()
    {
        p[3] = [0, 128, 255][i % 3];
    }
    let img = CpuImage {
        w: 4,
        h: 3,
        rgba: (0..48)
            .map(|i| (i * 5) as u8 | 3)
            .collect::<Vec<u8>>()
            .chunks(4)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
    };
    let mut images = BTreeMap::new();
    images.insert(7, img.clone());

    let mut quads = vec![
        Quad::solid([0, 0, 64, 48], [30, 40, 50, 255]),
        Quad::image(7, (4, 3), [40, 30, 8, 6]),
        Quad::sprite(3, 4, sr, 0),
        Quad::sprite(20, 4, sr, 1),
        Quad::glyph(40, 5, gr, [250, 200, 10, 255]),
        Quad::solid([10, 10, 30, 20], [0, 0, 255, 128]),
    ];
    quads.extend(batch2d::clip(Quad::sprite(50, 20, sr, 1), [0, 0, 56, 26]));
    // Clip a direct-colour icon across the boundary between two rows,
    // preserving the original stride. Its texel 0 is a real colour too.
    quads.extend(batch2d::clip(
        Quad::rgba_sprite(7, 11, (20, 20), 2),
        [9, 15, 16, 15],
    ));
    let mut scaled = Quad::rgba_sprite(30, 0, (12, 12), 3);
    scaled.dst[2..].copy_from_slice(&[21, 21]);
    quads.push(scaled);
    quads.extend(batch2d::line((0, 47), (63, 30), [255, 255, 255, 255]));

    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    batch.upload_atlas(&queue, &mut atlas);
    batch.set_palettes(&device, &queue, &rows);
    batch.set_image(&device, &queue, 7, 4, 3, &img.rgba);
    batch.prepare(&device, &queue, (w, h), &quads);
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let want = batch2d::reference(&quads, &atlas, &rows, &images, w as i32, h as i32);
    for (i, (g, e)) in got.chunks(4).zip(want.chunks(4)).enumerate() {
        for k in 0..3 {
            let d = (i32::from(g[k]) - i32::from(e[k])).abs();
            assert!(
                d <= 1,
                "pixel ({}, {}) got {g:?} want {e:?}",
                i as u32 % w,
                i as u32 / w
            );
        }
    }
}

/// design: render (#124): whatever the batch keeps between prepares, each
/// draw shows the quads and the target size of the latest prepare: other
/// quads of the same count, a shorter list that starts like the held one,
/// the same quads for a target of another size, more quads than the
/// instance buffer held, and the first quads again.
#[test]
fn render_perf_124_each_prepare_draws_its_own_quads() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut atlas = Atlas::default();
    let glyph: Vec<u8> = (0..5 * 7).map(|i| u8::from(i % 3 == 0)).collect();
    let gr = atlas.add(5, 7, &glyph).unwrap();
    let rows = [palette(0)];
    let images = BTreeMap::new();
    let a = vec![
        Quad::solid([0, 0, 64, 48], [30, 40, 50, 255]),
        Quad::solid([10, 10, 30, 20], [0, 0, 255, 128]),
        Quad::glyph(40, 5, gr, [250, 200, 10, 255]),
    ];
    let mut b = a.clone();
    b[1] = Quad::solid([12, 8, 20, 30], [255, 0, 0, 200]);
    let shorter = a[..2].to_vec();
    let many: Vec<Quad> = (0..1500)
        .map(|i| Quad::solid([i % 64, (i / 64) % 48, 1, 1], [(i % 251) as u8, 9, 9, 255]))
        .collect();
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    batch.upload_atlas(&queue, &mut atlas);
    batch.set_palettes(&device, &queue, &rows);
    let steps: [(&str, &[Quad], (u32, u32)); 7] = [
        ("first", &a, (64, 48)),
        ("other quads", &b, (64, 48)),
        ("the first again", &a, (64, 48)),
        ("a shorter list", &shorter, (64, 48)),
        ("another size", &shorter, (40, 30)),
        ("more than held", &many, (40, 30)),
        ("the first at last", &a, (64, 48)),
    ];
    for (what, quads, (w, h)) in steps {
        batch.prepare(&device, &queue, (w, h), quads);
        let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
        let want = batch2d::reference(quads, &atlas, &rows, &images, w as i32, h as i32);
        for (i, (g, e)) in got.chunks(4).zip(want.chunks(4)).enumerate() {
            for k in 0..3 {
                let d = (i32::from(g[k]) - i32::from(e[k])).abs();
                assert!(
                    d <= 1,
                    "{what}: pixel ({}, {}) got {g:?} want {e:?}",
                    i as u32 % w,
                    i as u32 / w
                );
            }
        }
    }
}

/// design: render (#124): a prepare of the quads the batch holds uploads
/// nothing and draws them in as many draw calls as before; other quads
/// upload once.
#[test]
fn render_perf_124_the_same_quads_upload_nothing() {
    let Some((device, queue)) = device() else {
        return;
    };
    let quads = vec![
        Quad::solid([0, 0, 8, 8], [1, 2, 3, 255]),
        Quad::image(7, (4, 3), [0, 0, 4, 3]),
        Quad::solid([2, 2, 2, 2], [4, 5, 6, 255]),
    ];
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    batch.prepare(&device, &queue, (8, 8), &quads);
    let first = batch.take_stats();
    assert_eq!((first.uploads, first.quads, first.draws), (1, 3, 3));
    batch.prepare(&device, &queue, (8, 8), &quads);
    let again = batch.take_stats();
    assert_eq!((again.uploads, again.upload_bytes), (0, 0));
    assert_eq!((again.quads, again.draws), (3, 3));
    let mut other = quads.clone();
    other[2] = Quad::solid([3, 3, 2, 2], [4, 5, 6, 255]);
    batch.prepare(&device, &queue, (8, 8), &other);
    assert_eq!(batch.take_stats().uploads, 1);
}

/// An image drawn from a texture the caller owns (the client's map target)
/// matches the same image uploaded through `set_image`.
#[test]
fn image_views_draw_like_uploaded_images() {
    let Some((device, queue)) = device() else {
        return;
    };
    let (w, h) = (16u32, 12u32);
    let rgba: Vec<u8> = (0..(w * h) as usize)
        .flat_map(|i| [(i * 7) as u8, (i * 3) as u8, 255 - i as u8, 255])
        .collect();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("owned"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    let quads = [Quad::image(
        1,
        (w as i32, h as i32),
        [0, 0, w as i32, h as i32],
    )];
    let mut atlas = Atlas::default();
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    batch.upload_atlas(&queue, &mut atlas);
    batch.set_palettes(&device, &queue, &[palette(0)]);
    batch.set_image_view(
        &device,
        1,
        &texture.create_view(&Default::default()),
        (w, h),
    );
    batch.prepare(&device, &queue, (w, h), &quads);
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    for (i, (g, e)) in got.chunks(4).zip(rgba.chunks(4)).enumerate() {
        for k in 0..3 {
            assert!(
                (i32::from(g[k]) - i32::from(e[k])).abs() <= 1,
                "pixel {i} got {g:?} want {e:?}"
            );
        }
    }
}

/// design: watch mode. At 50% every pixel centre falls on a texel
/// boundary. An inexact quotient could pick its neighbour instead.
#[test]
fn a_zoomed_battlefield_samples_the_same_texels_as_the_cpu() {
    let Some((device, queue)) = device() else {
        return;
    };
    let (w, h) = (1068, 810);
    let rgba: Vec<u8> = (0..2 * h)
        .flat_map(|y| {
            (0..2 * w)
                .flat_map(move |x| [((x % 2) * 255) as u8, ((y % 2) * 255) as u8, x as u8, 255])
        })
        .collect();
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    batch.upload_atlas(&queue, &mut Atlas::default());
    batch.set_palettes(&device, &queue, &[palette(0)]);
    batch.set_image(&device, &queue, 1, 2 * w, 2 * h, &rgba);
    let quads = [Quad::image(
        1,
        (2 * w as i32, 2 * h as i32),
        [0, 0, w as i32, h as i32],
    )];
    batch.prepare(&device, &queue, (w, h), &quads);
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let wrong = got
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, px)| px[0] != 255 || px[1] != 255 || px[2] != ((i % w as usize) * 2 + 1) as u8)
        .count();
    assert_eq!(wrong, 0);
}

#[test]
fn hd_map_blit_and_clipped_hd_icon_pages_match_cpu_reference() {
    use glasnost_render::batch2d::{RgbaAtlas, clip_hd, reference_scaled};

    let Some((device, queue)) = device() else {
        return;
    };
    let (logical_w, logical_h) = (24u32, 16u32);
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let mut atlas = Atlas::default();
    batch.upload_atlas(&queue, &mut atlas);
    let rows = [palette(0)];
    batch.set_palettes(&device, &queue, &rows);

    // 2x HD map image at 50% zoom (logical raster 32×20 => physical 64×40 drawn into 16×10).
    let (src_w, src_h) = (64u32, 40u32);
    let map_rgba: Vec<u8> = (0..src_h)
        .flat_map(|y| {
            (0..src_w).flat_map(move |x| {
                [
                    ((x * 7) % 256) as u8,
                    ((y * 11) % 256) as u8,
                    ((x + y) * 3 % 256) as u8,
                    255,
                ]
            })
        })
        .collect();
    batch.set_image(&device, &queue, 1, src_w, src_h, &map_rgba);
    let mut images = BTreeMap::new();
    images.insert(
        1,
        CpuImage {
            w: src_w as i32,
            h: src_h as i32,
            rgba: map_rgba,
        },
    );

    // HD icon on page 0 (4×2 physical drawn into 3×2 logical, clipped 1 logical px on left).
    let mut page = RgbaAtlas::new(64);
    let icon_rgba: Vec<u8> = (0..8u8)
        .flat_map(|i| [20 + i * 30, 240 - i * 25, 40 + i * 20, 255])
        .collect();
    let region = page.add(4, 2, &icon_rgba).unwrap();
    batch.upload_icon_page(&device, &queue, 0, &mut page);
    let mut pages = BTreeMap::new();
    pages.insert(0, page.as_cpu_image());

    let map_quad = Quad::hd_image(1, (src_w as i32, src_h as i32), [2, 3, 16, 10]);
    let icon_quad = clip_hd(
        Quad::hd_rgba_sprite(10, 4, (3, 2), region, 0),
        [11, 4, 2, 2],
    )
    .unwrap();
    let quads = [map_quad, icon_quad];

    for (factor, map_scale) in [(2u32, 2u32), (3, 2), (4, 2)] {
        let (pw, ph) = (logical_w * factor, logical_h * factor);
        batch.prepare_scaled(
            &device,
            &queue,
            (logical_w, logical_h),
            factor,
            map_scale,
            &quads,
        );
        let got = render_rgba(&device, &queue, pw, ph, |pass| batch.draw(pass));
        let want = reference_scaled(
            &quads,
            &atlas,
            &rows,
            &images,
            &pages,
            logical_w as i32,
            logical_h as i32,
            factor,
            map_scale,
        );
        assert_eq!(got, want, "factor={factor} map_scale={map_scale}");
    }
}

#[test]
fn batch2d_prepare_uploads_only_changed_suffix_and_resets_on_realloc() {
    let Some((device, queue)) = device() else {
        return;
    };
    let (w, h) = (32u32, 32u32);
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let atlas = Atlas::default();
    let rows = [palette(0)];
    let images = BTreeMap::new();

    let mut quads = vec![
        Quad::solid([0, 0, 10, 10], [200, 10, 10, 255]),
        Quad::solid([10, 0, 10, 10], [10, 200, 10, 255]),
        Quad::solid([0, 10, 10, 10], [10, 10, 200, 255]),
        Quad::solid([10, 10, 10, 10], [200, 200, 10, 255]),
    ];
    let quad_bytes = std::mem::size_of::<Quad>() as u64;
    batch.prepare(&device, &queue, (w, h), &quads);
    let st = batch.take_stats();
    assert_eq!(st.uploads, 1);
    assert_eq!(st.upload_bytes, 4 * quad_bytes);

    // Mutate only the last quad: upload only 1 quad at offset 3 * sizeof(Quad).
    quads[3] = Quad::solid([12, 12, 8, 8], [240, 80, 160, 255]);
    batch.prepare(&device, &queue, (w, h), &quads);
    let st = batch.take_stats();
    assert_eq!(st.uploads, 1);
    assert_eq!(st.upload_bytes, quad_bytes);
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let want = batch2d::reference(&quads, &atlas, &rows, &images, w as i32, h as i32);
    assert_eq!(got, want);

    // Truncating to a matching prefix requires 0 GPU writes.
    quads.truncate(2);
    batch.prepare(&device, &queue, (w, h), &quads);
    let st = batch.take_stats();
    assert_eq!((st.uploads, st.upload_bytes), (0, 0));
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let want = batch2d::reference(&quads, &atlas, &rows, &images, w as i32, h as i32);
    assert_eq!(got, want);

    // Growing past the initial 1024-quad capacity forces a full upload (`same = 0`).
    let mut big: Vec<Quad> = (0..1100i32)
        .map(|i| {
            let x = i % 32;
            let y = (i / 32) % 32;
            Quad::solid([x, y, 1, 1], [(i % 251) as u8, 40, 180, 255])
        })
        .collect();
    big[0] = quads[0];
    big[1] = quads[1];
    batch.prepare(&device, &queue, (w, h), &big);
    let st = batch.take_stats();
    assert_eq!(st.uploads, 1);
    assert_eq!(st.upload_bytes, 1100 * quad_bytes);
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let want = batch2d::reference(&big, &atlas, &rows, &images, w as i32, h as i32);
    assert_eq!(got, want);
}

#[test]
fn batch2d_prepare_filters_non_drawable_quads_with_suffix_upload() {
    let Some((device, queue)) = device() else {
        return;
    };
    let (w, h) = (32u32, 32u32);
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let atlas = Atlas::default();
    let rows = [palette(0)];
    let images = BTreeMap::new();
    let quad_bytes = std::mem::size_of::<Quad>() as u64;

    let q0 = Quad::solid([0, 0, 12, 12], [220, 40, 40, 255]);
    let q1 = Quad::solid([12, 4, 10, 10], [40, 220, 40, 255]);
    let q2 = Quad::solid([6, 14, 14, 12], [40, 80, 220, 255]);
    let zero_w = Quad::solid([2, 2, 0, 8], [255, 255, 255, 255]);
    let neg_h = Quad::solid([2, 2, 8, -4], [255, 255, 255, 255]);
    let zero_src = Quad::sprite(4, 4, [0, 0, 0, 6], 0);

    // All-drawable initial prepare (direct slice path, no scratch copy).
    batch.prepare(&device, &queue, (w, h), &[q0, q1, q2]);
    let st = batch.take_stats();
    assert_eq!(
        (st.quads, st.uploads, st.upload_bytes),
        (3, 1, 3 * quad_bytes)
    );

    // Same drawable quads interleaved with non-drawable quads -> 0 uploads.
    let mixed_same = [zero_w, q0, neg_h, q1, zero_src, q2];
    batch.prepare(&device, &queue, (w, h), &mixed_same);
    let st = batch.take_stats();
    assert_eq!((st.quads, st.uploads, st.upload_bytes), (3, 0, 0));

    // Mutate only the trailing drawable quad while non-drawable quads are present
    // -> filters non-drawable quads and uploads only the 1 changed suffix quad.
    let q2_next = Quad::solid([8, 16, 12, 10], [240, 200, 30, 255]);
    let mixed_changed = [zero_w, q0, neg_h, q1, zero_src, q2_next];
    batch.prepare(&device, &queue, (w, h), &mixed_changed);
    let st = batch.take_stats();
    assert_eq!((st.quads, st.uploads, st.upload_bytes), (3, 1, quad_bytes));
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    let want = batch2d::reference(&mixed_changed, &atlas, &rows, &images, w as i32, h as i32);
    assert_eq!(got, want);

    // Back to all-drawable matching the held filtered quads -> 0 uploads.
    batch.prepare(&device, &queue, (w, h), &[q0, q1, q2_next]);
    let st = batch.take_stats();
    assert_eq!((st.quads, st.uploads, st.upload_bytes), (3, 0, 0));
    let got = render_rgba(&device, &queue, w, h, |pass| batch.draw(pass));
    assert_eq!(got, want);
}

/// design: render (#124). The first changed quad can split an existing
/// run or join two runs that now use the same texture.
#[test]
fn a_changed_suffix_splits_joins_and_shortens_image_runs() {
    let Some((device, queue)) = device() else {
        return;
    };
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let mut images = BTreeMap::new();
    for (id, rgba) in [(7, vec![28, 90, 62, 255]), (8, vec![211, 20, 200, 255])] {
        batch.set_image(&device, &queue, id, 1, 1, &rgba);
        images.insert(id, CpuImage { w: 1, h: 1, rgba });
    }
    let atlas = Atlas::default();
    for (ids, runs) in [
        (&[7, 7, 7, 7][..], 1),
        (&[7, 7, 8, 7], 3),
        (&[7, 7, 8, 8], 2),
        (&[7, 7, 7, 7], 1),
        (&[7], 1),
        (&[], 0),
    ] {
        let quads: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, &id)| Quad::image(id, (1, 1), [i as i32, 0, 1, 1]))
            .collect();
        batch.prepare(&device, &queue, (4, 1), &quads);
        assert_eq!(batch.take_stats().draws, runs);
        let got = render_rgba(&device, &queue, 4, 1, |pass| batch.draw(pass));
        let want = batch2d::reference(&quads, &atlas, &[], &images, 4, 1);
        assert_eq!(got, want, "textures {ids:?}");
    }
}

/// Adjacent `RunBinding::Image(0)` and `RunBinding::IconPage(0)` share numeric
/// ID `0` but bind distinct group-1 textures and must never coalesce into one
/// draw run.
#[test]
fn adjacent_image_zero_and_icon_page_zero_do_not_coalesce() {
    use glasnost_render::batch2d::{RgbaAtlas, reference_scaled};

    let Some((device, queue)) = device() else {
        return;
    };
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let mut atlas = Atlas::default();
    batch.upload_atlas(&queue, &mut atlas);
    let rows = [palette(0)];
    batch.set_palettes(&device, &queue, &rows);

    let img_rgba = [240, 20, 20, 255].repeat(4);
    batch.set_image(&device, &queue, 0, 2, 2, &img_rgba);
    let mut images = BTreeMap::new();
    images.insert(
        0,
        CpuImage {
            w: 2,
            h: 2,
            rgba: img_rgba,
        },
    );

    let mut page = RgbaAtlas::new(16);
    let icon_rgba = [20, 240, 40, 255].repeat(4);
    let region = page.add(2, 2, &icon_rgba).unwrap();
    batch.upload_icon_page(&device, &queue, 0, &mut page);
    let mut pages = BTreeMap::new();
    pages.insert(0, page.as_cpu_image());

    let quads = [
        Quad::image(0, (2, 2), [0, 0, 4, 4]),
        Quad::hd_rgba_sprite(4, 0, (4, 4), region, 0),
        Quad::hd_image(0, (2, 2), [8, 0, 4, 4]),
        Quad::hd_rgba_sprite(12, 0, (4, 4), region, 0),
    ];
    batch.prepare_scaled(&device, &queue, (16, 4), 2, 1, &quads);
    assert_eq!(
        batch.take_stats().draws,
        4,
        "Image(0) and IconPage(0) must never coalesce"
    );
    let got = render_rgba(&device, &queue, 32, 8, |pass| batch.draw(pass));
    let want = reference_scaled(&quads, &atlas, &rows, &images, &pages, 16, 4, 2, 1);
    assert_eq!(got, want);

    // Replacing quad 2 with IconPage(0) merges quads 1..4 into one run while
    // keeping Image(0) separate (2 runs total).
    let mut merged = quads;
    merged[2] = Quad::hd_rgba_sprite(8, 0, (4, 4), region, 0);
    batch.prepare_scaled(&device, &queue, (16, 4), 2, 1, &merged);
    assert_eq!(batch.take_stats().draws, 2);
    let got = render_rgba(&device, &queue, 32, 8, |pass| batch.draw(pass));
    let want = reference_scaled(&merged, &atlas, &rows, &images, &pages, 16, 4, 2, 1);
    assert_eq!(got, want);
}

/// Changing only `map_scale` while `(size, display_factor)` and the quad list
/// stay constant must still update `ScreenUniform` on the GPU and change the
/// sampled pixels to match `reference_scaled`.
#[test]
fn map_scale_change_updates_uniform_with_constant_size_and_display_factor() {
    use glasnost_render::batch2d::reference_scaled;

    let Some((device, queue)) = device() else {
        return;
    };
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let mut atlas = Atlas::default();
    batch.upload_atlas(&queue, &mut atlas);
    let rows = [palette(0)];
    batch.set_palettes(&device, &queue, &rows);

    let (src_w, src_h) = (8u32, 4u32);
    let map_rgba: Vec<u8> = (0..src_h)
        .flat_map(|y| {
            (0..src_w).flat_map(move |x| {
                [
                    (x * 31 + 10) as u8,
                    (y * 60 + 20) as u8,
                    ((x ^ y) * 29 + 30) as u8,
                    255,
                ]
            })
        })
        .collect();
    batch.set_image(&device, &queue, 1, src_w, src_h, &map_rgba);
    let mut images = BTreeMap::new();
    images.insert(
        1,
        CpuImage {
            w: src_w as i32,
            h: src_h as i32,
            rgba: map_rgba,
        },
    );
    let pages = BTreeMap::new();
    let quads = [Quad::hd_image(
        1,
        (src_w as i32, src_h as i32),
        [0, 0, 4, 2],
    )];

    // Constant logical size (4, 2) and display_factor = 2 (physical 8 × 4).
    batch.prepare_scaled(&device, &queue, (4, 2), 2, 2, &quads);
    let got_s2 = render_rgba(&device, &queue, 8, 4, |pass| batch.draw(pass));
    let want_s2 = reference_scaled(&quads, &atlas, &rows, &images, &pages, 4, 2, 2, 2);
    assert_eq!(got_s2, want_s2);

    // Change ONLY `map_scale`: 2 -> 1.
    batch.prepare_scaled(&device, &queue, (4, 2), 2, 1, &quads);
    let got_s1 = render_rgba(&device, &queue, 8, 4, |pass| batch.draw(pass));
    let want_s1 = reference_scaled(&quads, &atlas, &rows, &images, &pages, 4, 2, 2, 1);
    assert_ne!(want_s1, want_s2, "test must distinguish map_scale 1 vs 2");
    assert_eq!(got_s1, want_s1, "map_scale 2 -> 1 must update GPU uniform");

    // Change ONLY `map_scale` back: 1 -> 2.
    batch.prepare_scaled(&device, &queue, (4, 2), 2, 2, &quads);
    let got_s2_again = render_rgba(&device, &queue, 8, 4, |pass| batch.draw(pass));
    assert_eq!(got_s2_again, want_s2);
}

/// design: render (#124). Compare suffix-only and unchanged frames. Record
/// CPU preparation time separately from the GPU's consumption of the writes.
#[test]
#[ignore = "timing probe, run in release with --ignored --nocapture"]
fn probe_batch_updates() {
    use std::hint::black_box;
    use std::time::Instant;

    let (device, queue) = device().expect("a GPU for the timing probe");
    println!("adapter {:?}", device.adapter_info().name);
    let mut batch = Batch2d::new(&device, OFFSCREEN_FORMAT);
    let mut quads: Vec<_> = (0..4096)
        .map(|n| Quad::solid([n % 64, n / 64, 1, 1], [70, 130, 200, 255]))
        .collect();
    for mode in ["same", "last", "filtered"] {
        if mode == "filtered" {
            for q in quads.iter_mut().step_by(8) {
                q.dst[2] = 0;
            }
        }
        let mut elapsed = std::time::Duration::ZERO;
        let mut bytes = 0;
        const FRAMES: u64 = 512;
        for i in 0..FRAMES + 16 {
            if mode != "same" {
                quads.last_mut().unwrap().rgba ^= 1;
            }
            let start = Instant::now();
            batch.prepare(&device, &queue, (64, 64), black_box(&quads));
            let took = start.elapsed();
            let stats = batch.take_stats();
            if i >= 16 {
                elapsed += took;
                bytes += stats.upload_bytes;
            }
            if i % 16 == 15 {
                queue.submit([]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            }
        }
        println!(
            "batch {mode}: {:.3} us, {} bytes/frame",
            elapsed.as_secs_f64() * 1e6 / FRAMES as f64,
            bytes / FRAMES
        );
    }
}
