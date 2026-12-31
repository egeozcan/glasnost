//! Sprite files from pictures, and contact sheets to look at them.

use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::shp::{ShpWriter, WriteFrame};

use crate::palette;
use crate::solid::Picture;

/// A frame of the file: the picture cut to its opaque pixels, but down to
/// the row `foot` at the least. When `scale > 1`, rounds the bounding box
/// outward to exact multiples of `scale` so logical placement and dimensions
/// stay exact integers on the 1× world grid.
fn frame_aligned(p: &Picture, foot: i32, scale: i32) -> WriteFrame {
    let s = scale.max(1);
    let used = |x: i32, y: i32| p.get(x, y) != 0;
    let rows: Vec<i32> = (0..p.h).filter(|&y| (0..p.w).any(|x| used(x, y))).collect();
    let cols: Vec<i32> = (0..p.w).filter(|&x| (0..p.h).any(|y| used(x, y))).collect();
    let (Some(&y0), Some(&y1), Some(&x0), Some(&x1)) =
        (rows.first(), rows.last(), cols.first(), cols.last())
    else {
        return WriteFrame {
            x: 0,
            y: 0,
            image: IndexedImage::empty(),
            compression: 0,
        };
    };
    let y1 = y1.max(foot.min(p.h - 1));
    let ax0 = (x0 / s) * s;
    let ay0 = (y0 / s) * s;
    let ax1 = ((x1 + 1 + s - 1) / s * s).min(p.w);
    let ay1 = ((y1 + 1 + s - 1) / s * s).min(p.h);
    let (w, h) = (ax1 - ax0, ay1 - ay0);
    if w <= 0 || h <= 0 {
        return WriteFrame {
            x: 0,
            y: 0,
            image: IndexedImage::empty(),
            compression: 0,
        };
    }
    let px = (0..w * h)
        .map(|i| p.get(ax0 + i % w, ay0 + i / w))
        .collect();
    WriteFrame {
        x: ax0 as u16,
        y: ay0 as u16,
        image: IndexedImage::new(w as u32, h as u32, px).expect("the cut picture has its size"),
        compression: 3,
    }
}

/// The sprite file of `frames`, which all have one size.
pub fn shp(frames: &[Picture]) -> Vec<u8> {
    shp_from_scaled(frames, 0, 1)
}

/// The same for an HD sprite whose canvas and frame rectangles are multiples
/// of `scale`.
pub fn shp_scaled(frames: &[Picture], scale: i32) -> Vec<u8> {
    shp_from_scaled(frames, 0, scale)
}

/// The same for what stands on the row `foot` with nothing between: the game
/// takes a picture to stand on its lowest row, so a dish cut to itself would
/// stand behind the tower that bears it.
// spec: S-0102 F2 (the depth of an upright image, from its bottom row)
pub fn shp_from(frames: &[Picture], foot: i32) -> Vec<u8> {
    shp_from_scaled(frames, foot, 1)
}

/// Scaled variant of [`shp_from`]: aligns every frame box to multiples of `scale`.
pub fn shp_from_scaled(frames: &[Picture], foot: i32, scale: i32) -> Vec<u8> {
    let s = scale.max(1);
    let (w, h) = frames.first().map_or((s, s), |f| (f.w, f.h));
    ShpWriter {
        width: w as u16,
        height: h as u16,
        frames: frames.iter().map(|p| frame_aligned(p, foot, s)).collect(),
    }
    .write()
}

/// The sprite file of bodies followed by their shadows.
pub fn shp_shadowed(mut bodies: Vec<Picture>, shadows: Vec<Picture>) -> Vec<u8> {
    bodies.extend(shadows);
    shp(&bodies)
}

/// Scaled variant of [`shp_shadowed`].
pub fn shp_shadowed_scaled(mut bodies: Vec<Picture>, shadows: Vec<Picture>, scale: i32) -> Vec<u8> {
    bodies.extend(shadows);
    shp_scaled(&bodies, scale)
}

/// Pictures side by side on a grey ground, as a PNG file.
pub fn sheet(pictures: &[Picture], columns: usize) -> Vec<u8> {
    sheet_in(pictures, columns, palette::master())
}

/// The same for pictures in the colours `m`.
pub fn sheet_in(pictures: &[Picture], columns: usize, m: &[palette::Rgb; 256]) -> Vec<u8> {
    let columns = columns.max(1);
    let cw = pictures.iter().map(|p| p.w).max().unwrap_or(1) + 4;
    let ch = pictures.iter().map(|p| p.h).max().unwrap_or(1) + 4;
    let rows = pictures.len().div_ceil(columns) as i32;
    let (w, h) = (cw * columns as i32, ch * rows.max(1));
    let mut rgb = vec![0x6A; (w * h * 3) as usize];
    for (i, p) in pictures.iter().enumerate() {
        let (x0, y0) = ((i % columns) as i32 * cw + 2, (i / columns) as i32 * ch + 2);
        for y in 0..p.h {
            for x in 0..p.w {
                let c = p.get(x, y);
                if c != 0 {
                    let at = (((y0 + y) * w + x0 + x) * 3) as usize;
                    for k in 0..3 {
                        rgb[at + k] = (m[usize::from(c)][k] * 255.0) as u8;
                    }
                }
            }
        }
    }
    png(w as u32, h as u32, &rgb)
}

/// Cells of layers side by side on a grey ground, each layer seen through as
/// the game blends it.
// spec: S-0102 F8 (codes 1, 2 and 3 let 25, 50 and 75 % of the ground through)
pub fn layered(cells: &[Vec<(Picture, u8)>], columns: usize) -> Vec<u8> {
    let m = palette::master();
    let all = || cells.iter().flatten().map(|l| &l.0);
    let cw = all().map(|p| p.w).max().unwrap_or(1) + 4;
    let ch = all().map(|p| p.h).max().unwrap_or(1) + 4;
    let rows = cells.len().div_ceil(columns) as i32;
    let (w, h) = (cw * columns as i32, ch * rows.max(1));
    let mut rgb = vec![0x6A; (w * h * 3) as usize];
    for (i, cell) in cells.iter().enumerate() {
        let (x0, y0) = ((i % columns) as i32 * cw + 2, (i / columns) as i32 * ch + 2);
        for (p, code) in cell {
            let through = f32::from(*code) / 4.0;
            for (j, &c) in p.px.iter().enumerate().filter(|(_, c)| **c != 0) {
                let (x, y) = (j as i32 % p.w, j as i32 / p.w);
                let at = (((y0 + y) * w + x0 + x) * 3) as usize;
                for k in 0..3 {
                    let v = m[usize::from(c)][k] * 255.0;
                    rgb[at + k] = (v * (1.0 - through) + f32::from(rgb[at + k]) * through) as u8;
                }
            }
        }
    }
    png(w as u32, h as u32, &rgb)
}

/// An RGB picture as a PNG file (stored, not compressed).
pub fn png(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgb.len() + h as usize);
    for row in rgb.chunks_exact(w as usize * 3) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(b) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none()));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend_from_slice(b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + u32::from(v)) % 65521;
        b = (b + a) % 65521;
    }
    z.extend((b << 16 | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend(glasnost_fmt::mix::crc32(&body).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend(w.to_be_bytes());
    head.extend(h.to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}
