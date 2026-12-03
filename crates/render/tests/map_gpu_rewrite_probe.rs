//! A timing probe of `MapRenderer::sync` after a few in-place rewrites
//! (design: perf (#549)), our own tooling: a scene of many small images,
//! each rewritten once before timing, then a few images and one palette
//! table rewritten each frame. It prints the mean sync time. It asserts
//! nothing; ignored, run it with
//! `cargo test --release -p glasnost-render --test map_gpu_rewrite_probe -- --ignored --nocapture`.

#![cfg(not(target_arch = "wasm32"))]

use std::time::Instant;

use glasnost_fmt::image::IndexedImage;
use glasnost_render::gpu;
use glasnost_render::map_gpu::{COLOR_FORMAT, MapRenderer};
use glasnost_render::scene::Scene;

/// Images and palette rows of the scene, about a late game's.
const IMAGES: u32 = 7000;
const ROWS: usize = 800;
/// Rows of a table rewritten in place.
const TABLE: usize = 53;
const FRAMES: u32 = 200;

fn image(seed: u32) -> IndexedImage {
    let px = (0..64u32)
        .map(|i| ((i * 7 + seed) % 255 + 1) as u8)
        .collect();
    IndexedImage::new(8, 8, px).unwrap()
}

#[test]
#[ignore = "a timing probe: run in release with --ignored --nocapture"]
fn probe_sync_after_rewrites() {
    let g = match gpu::shared_device() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipping: {e}");
            return;
        }
    };
    let (device, queue) = (g.device, g.queue);
    let mut s = Scene::default();
    for k in 0..ROWS {
        s.add_row(std::array::from_fn(|i| (i as u16).wrapping_add(k as u16)));
    }
    for k in 0..IMAGES {
        s.add_image(image(k));
    }
    let mut r = MapRenderer::new(&device, &queue, &s, COLOR_FORMAT).expect("scene uploads");
    // Every image and row rewritten once.
    for k in 0..IMAGES {
        assert!(s.replace_image(k, image(k + 1)));
    }
    for b in (0..ROWS - TABLE).step_by(TABLE) {
        let rows = s.rows[b..b + TABLE].to_vec();
        assert!(s.replace_rows(b, &rows));
    }
    r.sync(&device, &queue, &s).expect("the scene syncs");
    queue.submit([]);
    let mut took = 0.0;
    for f in 0..FRAMES {
        for k in 0..3 {
            let id = (f * 37 + k * 1013) % IMAGES;
            assert!(s.replace_image(id, image(f + k)));
        }
        let b = (f as usize * TABLE) % (ROWS - TABLE);
        let rows = s.rows[b..b + TABLE].to_vec();
        assert!(s.replace_rows(b, &rows));
        let start = Instant::now();
        r.sync(&device, &queue, &s).expect("the scene syncs");
        took += start.elapsed().as_secs_f64() * 1000.0;
        queue.submit([]);
    }
    println!(
        "sync after 3 image and 1 table rewrites, {IMAGES} images and {ROWS} rows rewritten before: {:.4} ms a frame",
        took / f64::from(FRAMES)
    );
}
