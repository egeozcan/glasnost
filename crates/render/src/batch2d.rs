//! The 2D interface batch: palette-indexed sprites with house-colour
//! palette rows, glyphs, solid and translucent rectangles and RGBA images,
//! drawn as instanced quads in screen pixels (PLAN.md 4.4, WebGL2 core
//! rules: vertices from the vertex index, base vertex 0, no first-instance
//! offsets: each run binds its own slice of the instance buffer).
//!
//! Clipping happens on the CPU ([`clip`]), so every drawn pixel is exact.
//! [`reference`] is the CPU model of the shader that the offscreen tests
//! compare against.

use std::collections::BTreeMap;

use bytemuck::{Pod, Zeroable};

/// WGSL source of the batch pipeline.
pub const SHADER_SOURCE: &str = include_str!("batch2d.wgsl");

/// Mode: a solid colour.
pub const MODE_SOLID: u32 = 0;
/// Mode: an atlas index through a palette row; index 0 is transparent.
pub const MODE_SPRITE: u32 = 1;
/// Mode: an atlas mask; index 0 is transparent, any other the colour.
pub const MODE_GLYPH: u32 = 2;
/// Mode: an RGBA image.
pub const MODE_IMAGE: u32 = 3;
/// A small direct-colour sprite packed row-major into the RGBA palette
/// texture (legacy) or a bound group-1 HD icon page (`HD_FLAG` set).
pub const MODE_RGBA_SPRITE: u32 = 4;

/// Bit mask extracting the mode (`0..=4`) from [`Quad::mode_row`].
pub const MODE_MASK: u32 = 0x7F;

/// Flag in [`Quad::mode_row`] enabling physical-pixel sampling for HD map
/// images (`MODE_IMAGE | HD_FLAG`) and HD UI icon pages (`MODE_RGBA_SPRITE | HD_FLAG`).
pub const HD_FLAG: u32 = 0x80;

/// Maximum number of `2048 × 2048` `Rgba8Unorm` pages allocated for HD UI icons.
/// Each page holds 63 max-size (`272 × 208`) icons → 189 slots for 128 icons.
pub const MAX_ICON_PAGES: usize = 3;

/// The atlas's side in texels (the WebGL2 floor of the texture size).
pub const ATLAS_SIZE: u32 = 2048;

/// Uniform block for `batch2d.wgsl` (16 bytes, `VERTEX_FRAGMENT` visible).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct ScreenUniform {
    size: [f32; 2],
    display_factor: u32,
    map_scale: u32,
}

/// One quad: GPU instance data (64 bytes, first 56 bytes are vertex attributes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
pub struct Quad {
    /// Destination x, y, width, height in logical view pixels (clipped).
    pub dst: [i32; 4],
    /// Source x, y, width, height in the atlas, page, or image.
    pub src: [i32; 4],
    /// Colour, `r | g << 8 | b << 16 | a << 24` (or legacy RGBA sprite stride).
    pub rgba: u32,
    /// Mode in bits 0..6, `HD_FLAG` in bit 7, palette row in bits 8..31.
    pub mode_row: u32,
    /// Unclipped transformed logical destination rect `[x, y, w, h]` used by
    /// HD quads so clipping never alters sampling phase.
    pub full_dst: [i32; 4],
    /// The image ID (mode 3) or icon page ID (mode 4 + `HD_FLAG`); CPU-only.
    pub image: u32,
    /// Padding; CPU-only.
    pub pad: u32,
}

const _: () = {
    assert!(std::mem::size_of::<ScreenUniform>() == 16);
    assert!(std::mem::size_of::<Quad>() == 64);
    assert!(std::mem::offset_of!(Quad, full_dst) == 40);
};

/// Packs an RGBA colour.
pub const fn pack(c: [u8; 4]) -> u32 {
    c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16 | (c[3] as u32) << 24
}

impl Quad {
    /// A solid rectangle.
    pub fn solid(dst: [i32; 4], rgba: [u8; 4]) -> Self {
        Self {
            dst,
            src: [0, 0, 1, 1],
            rgba: pack(rgba),
            mode_row: MODE_SOLID,
            full_dst: dst,
            ..Self::default()
        }
    }

    /// A sprite region of the atlas, 1:1, drawn with palette `row`.
    pub fn sprite(x: i32, y: i32, region: [i32; 4], row: u32) -> Self {
        let dst = [x, y, region[2], region[3]];
        Self {
            dst,
            src: region,
            mode_row: MODE_SPRITE | row << 8,
            full_dst: dst,
            ..Self::default()
        }
    }

    /// A sprite stored as consecutive RGBA texels starting at palette
    /// row `base`. Keep the original stride across clipping and scaling.
    pub fn rgba_sprite(x: i32, y: i32, size: (i32, i32), base: u32) -> Self {
        let dst = [x, y, size.0, size.1];
        Self {
            dst,
            src: [0, 0, size.0, size.1],
            rgba: size.0 as u32,
            mode_row: MODE_RGBA_SPRITE | base << 8,
            full_dst: dst,
            ..Self::default()
        }
    }

    /// An HD RGBA sprite stored on icon page `page` at physical rectangle `src`,
    /// placed into logical destination `(x, y, logical.0, logical.1)`.
    pub fn hd_rgba_sprite(x: i32, y: i32, logical: (i32, i32), src: [i32; 4], page: u32) -> Self {
        let dst = [x, y, logical.0, logical.1];
        Self {
            dst,
            src,
            mode_row: MODE_RGBA_SPRITE | HD_FLAG,
            full_dst: dst,
            image: page,
            ..Self::default()
        }
    }

    /// A glyph region of the atlas, 1:1, in `rgba`.
    pub fn glyph(x: i32, y: i32, region: [i32; 4], rgba: [u8; 4]) -> Self {
        let dst = [x, y, region[2], region[3]];
        Self {
            dst,
            src: region,
            rgba: pack(rgba),
            mode_row: MODE_GLYPH,
            full_dst: dst,
            ..Self::default()
        }
    }

    /// A whole image of `size` stretched to `dst`.
    pub fn image(image: u32, size: (i32, i32), dst: [i32; 4]) -> Self {
        Self {
            dst,
            src: [0, 0, size.0, size.1],
            mode_row: MODE_IMAGE,
            full_dst: dst,
            image,
            ..Self::default()
        }
    }

    /// An HD battlefield image of physical `size` drawn into logical `dst` using
    /// exact Grid-first physical sampling.
    pub fn hd_image(image: u32, size: (i32, i32), dst: [i32; 4]) -> Self {
        Self {
            dst,
            src: [0, 0, size.0, size.1],
            mode_row: MODE_IMAGE | HD_FLAG,
            full_dst: dst,
            image,
            ..Self::default()
        }
    }

    /// Mode value (`0..=4`), excluding `HD_FLAG` and palette row bits.
    pub fn mode(&self) -> u32 {
        self.mode_row & MODE_MASK
    }

    /// Whether this quad uses HD physical-pixel sampling.
    pub fn is_hd(&self) -> bool {
        (self.mode_row & HD_FLAG) != 0
    }

    /// Whether the quad draws anything: a positive destination and source
    /// size (design: render (#151): a quad with an empty or negative size
    /// draws nothing, never mirrored).
    pub fn drawable(&self) -> bool {
        self.dst[2] > 0
            && self.dst[3] > 0
            && self.src[2] > 0
            && self.src[3] > 0
            && (!self.is_hd() || (self.full_dst[2] > 0 && self.full_dst[3] > 0))
    }
}

/// `quads` without the ones that draw nothing ([`Quad::drawable`]),
/// borrowed when every one draws.
pub fn drawable(quads: &[Quad]) -> std::borrow::Cow<'_, [Quad]> {
    if quads.iter().all(Quad::drawable) {
        std::borrow::Cow::Borrowed(quads)
    } else {
        std::borrow::Cow::Owned(quads.iter().copied().filter(Quad::drawable).collect())
    }
}

/// Destination-only clipping for HD quads: intersects `q.dst` with `clip`
/// while preserving `q.full_dst` and `q.src` so physical sampling phase never
/// shifts.
pub fn clip_hd(q: Quad, clip: [i32; 4]) -> Option<Quad> {
    let [x, y, w, h] = q.dst;
    let x0 = x.max(clip[0]);
    let y0 = y.max(clip[1]);
    let x1 = (x + w).min(clip[0] + clip[2]);
    let y1 = (y + h).min(clip[1] + clip[3]);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut out = q;
    out.dst = [x0, y0, x1 - x0, y1 - y0];
    Some(out)
}

/// Clips a 1:1 quad (solid, sprite or glyph) to `clip` by moving its
/// source and destination together; `None` when nothing is left. Image
/// quads are returned unchanged when they meet the clip. HD quads use
/// destination-only clipping ([`clip_hd`]).
pub fn clip(q: Quad, clip: [i32; 4]) -> Option<Quad> {
    if q.is_hd() {
        return clip_hd(q, clip);
    }
    let [x, y, w, h] = q.dst;
    let x0 = x.max(clip[0]);
    let y0 = y.max(clip[1]);
    let x1 = (x + w).min(clip[0] + clip[2]);
    let y1 = (y + h).min(clip[1] + clip[3]);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    if q.mode() == MODE_IMAGE || q.mode() == MODE_SOLID {
        let mut out = q;
        if q.mode() == MODE_SOLID {
            out.dst = [x0, y0, x1 - x0, y1 - y0];
        }
        return Some(out);
    }
    let mut out = q;
    out.dst = [x0, y0, x1 - x0, y1 - y0];
    out.src = [q.src[0] + x0 - x, q.src[1] + y0 - y, x1 - x0, y1 - y0];
    Some(out)
}

/// The quads of a line between two pixels (both included): one 1-pixel
/// rectangle per run of a Bresenham walk.
pub fn line(from: (i32, i32), to: (i32, i32), rgba: [u8; 4]) -> Vec<Quad> {
    let mut out = Vec::new();
    line_into(&mut out, from, to, rgba);
    out
}

/// [`line`], appended to `out`.
///
/// design: render (#125): consecutive pixels of the walk on one row (or
/// one column) are one quad, a 1-pixel-high (or wide) rectangle, instead
/// of one quad each. The quads stay disjoint and cover the same pixels in
/// the same ink, so the picture is the same; a quad of an earlier line in
/// `out` is never extended.
pub fn line_into(out: &mut Vec<Quad>, from: (i32, i32), to: (i32, i32), rgba: [u8; 4]) {
    let (mut x, mut y) = from;
    let dx = (to.0 - x).abs();
    let dy = -(to.1 - y).abs();
    let sx = if x < to.0 { 1 } else { -1 };
    let sy = if y < to.1 { 1 } else { -1 };
    let mut err = dx + dy;
    let start = out.len();
    loop {
        let run = out[start..].last_mut();
        match run {
            Some(q) if q.dst[3] == 1 && q.dst[1] == y && x == q.dst[0] + q.dst[2] => {
                q.dst[2] += 1;
                q.full_dst = q.dst;
            }
            Some(q) if q.dst[3] == 1 && q.dst[1] == y && x == q.dst[0] - 1 => {
                q.dst[0] -= 1;
                q.dst[2] += 1;
                q.full_dst = q.dst;
            }
            Some(q) if q.dst[2] == 1 && q.dst[0] == x && y == q.dst[1] + q.dst[3] => {
                q.dst[3] += 1;
                q.full_dst = q.dst;
            }
            Some(q) if q.dst[2] == 1 && q.dst[0] == x && y == q.dst[1] - 1 => {
                q.dst[1] -= 1;
                q.dst[3] += 1;
                q.full_dst = q.dst;
            }
            _ => out.push(Quad::solid([x, y, 1, 1], rgba)),
        }
        if (x, y) == to {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// The CPU side of the index atlas: a shelf packer over an R8 image.
#[derive(Clone, Debug)]
pub struct Atlas {
    size: u32,
    pixels: Vec<u8>,
    x: u32,
    y: u32,
    shelf: u32,
    /// The rows changed since the last upload, `[from, to)`; only they
    /// go up again (design: render (#123)).
    dirty: Option<(u32, u32)>,
}

impl Default for Atlas {
    fn default() -> Self {
        Self::new(ATLAS_SIZE)
    }
}

impl Atlas {
    /// An empty atlas of `size` × `size`.
    pub fn new(size: u32) -> Self {
        Self {
            size,
            pixels: vec![0; (size * size) as usize],
            x: 0,
            y: 0,
            shelf: 0,
            dirty: Some((0, size)),
        }
    }

    /// The side in texels.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Whether the atlas changed since its last upload.
    pub fn dirty(&self) -> bool {
        self.dirty.is_some()
    }

    /// The atlas was uploaded as it is now.
    pub fn uploaded(&mut self) {
        self.dirty = None;
    }

    /// Has the next [`Batch2d::upload_atlas`] upload the whole atlas
    /// again: a new device holds none of it (design: render (#100)).
    pub fn touch(&mut self) {
        self.dirty = Some((0, self.size));
    }

    /// Marks rows `[from, to)` for the next upload (design: render (#123)).
    fn changed(&mut self, from: u32, to: u32) {
        self.dirty = Some(match self.dirty {
            Some((a, b)) => (a.min(from), b.max(to)),
            None => (from, to),
        });
    }

    /// The index at a texel.
    pub fn get(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x as u32 >= self.size || y as u32 >= self.size {
            return 0;
        }
        self.pixels[(y as u32 * self.size + x as u32) as usize]
    }

    /// Adds a `w` × `h` image of indices; its region, or `None` when the
    /// atlas is full. A failed add changes nothing (design: render (#103)).
    pub fn add(&mut self, w: u32, h: u32, pixels: &[u8]) -> Option<[i32; 4]> {
        if w == 0 || h == 0 || w > self.size || pixels.len() < (w * h) as usize {
            return None;
        }
        if self.x + w > self.size {
            // A new shelf, taken only when the image fits on it.
            let y = self.y + self.shelf + 1;
            if y + h > self.size {
                return None;
            }
            self.x = 0;
            self.y = y;
            self.shelf = 0;
        }
        if self.y + h > self.size {
            return None;
        }
        for row in 0..h {
            let at = ((self.y + row) * self.size + self.x) as usize;
            let from = (row * w) as usize;
            self.pixels[at..at + w as usize].copy_from_slice(&pixels[from..from + w as usize]);
        }
        let r = [self.x as i32, self.y as i32, w as i32, h as i32];
        self.x += w + 1;
        self.shelf = self.shelf.max(h);
        self.changed(self.y, self.y + h);
        Some(r)
    }
}

/// CPU side of one `Rgba8Unorm` icon page (4 bytes per texel, shelf-packed
/// with 4-byte dirty-row tracking).
#[derive(Clone, Debug)]
pub struct RgbaAtlas {
    size: u32,
    pixels: Vec<u8>,
    x: u32,
    y: u32,
    shelf: u32,
    dirty: Option<(u32, u32)>,
}

impl RgbaAtlas {
    /// An empty RGBA page of `size` × `size`.
    pub fn new(size: u32) -> Self {
        Self {
            size,
            pixels: vec![0; (size as usize) * (size as usize) * 4],
            x: 0,
            y: 0,
            shelf: 0,
            dirty: Some((0, size)),
        }
    }

    /// Page side in texels.
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Whether rows have changed since the last GPU upload.
    pub fn dirty(&self) -> bool {
        self.dirty.is_some()
    }

    /// Marks the page uploaded.
    pub fn uploaded(&mut self) {
        self.dirty = None;
    }

    /// Marks all rows dirty for a fresh GPU device.
    pub fn touch(&mut self) {
        self.dirty = Some((0, self.size));
    }

    fn changed(&mut self, from: u32, to: u32) {
        self.dirty = Some(match self.dirty {
            Some((a, b)) => (a.min(from), b.max(to)),
            None => (from, to),
        });
    }

    /// Adds a tightly packed `w` × `h` RGBA8 image; returns its region `[x, y, w, h]`.
    pub fn add(&mut self, w: u32, h: u32, rgba: &[u8]) -> Option<[i32; 4]> {
        if w == 0 || h == 0 || w > self.size || rgba.len() < (w as usize) * (h as usize) * 4 {
            return None;
        }
        if self.x + w > self.size {
            let y = self.y + self.shelf + 1;
            if y + h > self.size {
                return None;
            }
            self.x = 0;
            self.y = y;
            self.shelf = 0;
        }
        if self.y + h > self.size {
            return None;
        }
        let stride = self.size as usize * 4;
        let row_bytes = w as usize * 4;
        for row in 0..h {
            let at = (self.y + row) as usize * stride + self.x as usize * 4;
            let from = row as usize * row_bytes;
            self.pixels[at..at + row_bytes].copy_from_slice(&rgba[from..from + row_bytes]);
        }
        let r = [self.x as i32, self.y as i32, w as i32, h as i32];
        self.x += w + 1;
        self.shelf = self.shelf.max(h);
        self.changed(self.y, self.y + h);
        Some(r)
    }

    /// Borrowed view as a [`CpuImage`] for [`reference_scaled`].
    pub fn as_cpu_image(&self) -> CpuImage {
        CpuImage {
            w: self.size as i32,
            h: self.size as i32,
            rgba: self.pixels.clone(),
        }
    }
}

/// An RGBA image for [`reference`].
#[derive(Clone, Debug)]
pub struct CpuImage {
    /// Width.
    pub w: i32,
    /// Height.
    pub h: i32,
    /// Tightly packed RGBA, top row first.
    pub rgba: Vec<u8>,
}

fn texel(q: &Quad, lx: i32, ly: i32) -> (i32, i32) {
    let [sx, sy, sw, sh] = q.src;
    let dw = q.dst[2].max(1);
    let dh = q.dst[3].max(1);
    let tx = ((2 * lx + 1) * sw / (2 * dw)).clamp(0, sw - 1);
    let ty = ((2 * ly + 1) * sh / (2 * dh)).clamp(0, sh - 1);
    (sx + tx, sy + ty)
}

fn blend(dst: &mut [u8], c: [u8; 4]) {
    let a = u32::from(c[3]);
    for k in 0..3 {
        let s = u32::from(c[k]);
        let d = u32::from(dst[k]);
        dst[k] = ((s * a + d * (255 - a) + 127) / 255) as u8;
    }
    let da = u32::from(dst[3]);
    dst[3] = ((a * 255 + da * (255 - a) + 127) / 255) as u8;
}

/// The CPU model of the shader: draws `quads` in order over `width` ×
/// `height` opaque black, with source-alpha blending.
pub fn reference(
    quads: &[Quad],
    atlas: &Atlas,
    palettes: &[[u8; 1024]],
    images: &BTreeMap<u32, CpuImage>,
    width: i32,
    height: i32,
) -> Vec<u8> {
    reference_scaled(
        quads,
        atlas,
        palettes,
        images,
        &BTreeMap::new(),
        width,
        height,
        1,
        1,
    )
}

/// Physical-resolution CPU model of `batch2d.wgsl` matching GPU output for
/// both legacy quads (nearest-neighbour enlarged by `display_factor`) and HD
/// quads (`MODE_IMAGE | HD_FLAG` with `map_scale`, `MODE_RGBA_SPRITE | HD_FLAG`
/// sampling `icon_pages`).
#[allow(clippy::too_many_arguments)]
pub fn reference_scaled(
    quads: &[Quad],
    atlas: &Atlas,
    palettes: &[[u8; 1024]],
    images: &BTreeMap<u32, CpuImage>,
    icon_pages: &BTreeMap<u32, CpuImage>,
    width: i32,
    height: i32,
    display_factor: u32,
    map_scale: u32,
) -> Vec<u8> {
    let f = display_factor.max(1) as i32;
    let s = map_scale.max(1) as i32;
    let pw = width * f;
    let ph = height * f;
    let mut out: Vec<u8> = std::iter::repeat_n([0u8, 0, 0, 255], (pw * ph) as usize)
        .flatten()
        .collect();
    for q in quads.iter().filter(|q| q.drawable()) {
        let [x, y, w, h] = q.dst;
        let px0 = (x * f).max(0);
        let px1 = ((x + w) * f).min(pw);
        let py0 = (y * f).max(0);
        let py1 = ((y + h) * f).min(ph);
        let mode = q.mode();
        let hd = q.is_hd();
        for py in py0..py1 {
            for px in px0..px1 {
                let c = if hd && mode == MODE_IMAGE {
                    let rx = (px - f * q.full_dst[0]).max(0);
                    let ry = (py - f * q.full_dst[1]).max(0);
                    let (dx, dy) = (rx / f, ry / f);
                    let (subx, suby) = (rx - dx * f, ry - dy * f);
                    let vx = (q.src[2] / s).max(1);
                    let vy = (q.src[3] / s).max(1);
                    let wx = ((2 * dx + 1) * vx) / (2 * q.full_dst[2].max(1));
                    let wy = ((2 * dy + 1) * vy) / (2 * q.full_dst[3].max(1));
                    let sx = ((2 * subx + 1) * s) / (2 * f);
                    let sy = ((2 * suby + 1) * s) / (2 * f);
                    let tx = q.src[0] + (wx * s + sx).clamp(0, q.src[2] - 1);
                    let ty = q.src[1] + (wy * s + sy).clamp(0, q.src[3] - 1);
                    images.get(&q.image).map(|im| {
                        let at = ((ty * im.w + tx) * 4) as usize;
                        [
                            im.rgba[at],
                            im.rgba[at + 1],
                            im.rgba[at + 2],
                            im.rgba[at + 3],
                        ]
                    })
                } else if hd && mode == MODE_RGBA_SPRITE {
                    let rx = (px - f * q.full_dst[0]).max(0);
                    let ry = (py - f * q.full_dst[1]).max(0);
                    let tx = q.src[0]
                        + (((2 * rx + 1) * q.src[2]) / (2 * q.full_dst[2].max(1) * f))
                            .clamp(0, q.src[2] - 1);
                    let ty = q.src[1]
                        + (((2 * ry + 1) * q.src[3]) / (2 * q.full_dst[3].max(1) * f))
                            .clamp(0, q.src[3] - 1);
                    icon_pages.get(&q.image).map(|im| {
                        let at = ((ty * im.w + tx) * 4) as usize;
                        [
                            im.rgba[at],
                            im.rgba[at + 1],
                            im.rgba[at + 2],
                            im.rgba[at + 3],
                        ]
                    })
                } else {
                    let lx = px / f - x;
                    let ly = py / f - y;
                    let (tx, ty) = texel(q, lx, ly);
                    match mode {
                        MODE_SOLID => Some(q.rgba.to_le_bytes()),
                        MODE_RGBA_SPRITE => {
                            let at = (ty as u32 * q.rgba + tx as u32) as usize;
                            palettes
                                .get((q.mode_row >> 8) as usize + at / 256)
                                .map(|row| row.as_chunks::<4>().0[at % 256])
                        }
                        MODE_IMAGE => images.get(&q.image).map(|im| {
                            let at = ((ty * im.w + tx) * 4) as usize;
                            [
                                im.rgba[at],
                                im.rgba[at + 1],
                                im.rgba[at + 2],
                                im.rgba[at + 3],
                            ]
                        }),
                        m => {
                            let i = atlas.get(tx, ty);
                            if i == 0 {
                                None
                            } else if m == MODE_GLYPH {
                                Some(q.rgba.to_le_bytes())
                            } else {
                                let row = (q.mode_row >> 8) as usize;
                                palettes.get(row).map(|p| {
                                    let at = usize::from(i) * 4;
                                    [p[at], p[at + 1], p[at + 2], p[at + 3]]
                                })
                            }
                        }
                    }
                };
                if let Some(c) = c {
                    let at = ((py * pw + px) * 4) as usize;
                    blend(&mut out[at..at + 4], c);
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunBinding {
    None,
    Image(u32),
    IconPage(u32),
}

struct GpuImage {
    /// The batch's own texture; `None` for a view the caller owns.
    texture: Option<wgpu::Texture>,
    size: (u32, u32),
    group: wgpu::BindGroup,
}

/// GPU resources of the batch.
pub struct Batch2d {
    pipeline: wgpu::RenderPipeline,
    layout0: wgpu::BindGroupLayout,
    layout1: wgpu::BindGroupLayout,
    screen: wgpu::Buffer,
    atlas: wgpu::Texture,
    palettes: wgpu::Texture,
    group0: wgpu::BindGroup,
    dummy: wgpu::BindGroup,
    images: BTreeMap<u32, GpuImage>,
    icon_pages: BTreeMap<u32, GpuImage>,
    instances: wgpu::Buffer,
    capacity: u64,
    runs: Vec<(RunBinding, u32, u32)>,
    /// The quads in `instances` and the target size in `screen`, as last
    /// written: a prepare of the same skips the writes (#124).
    held: Vec<Quad>,
    /// Reusable buffer for filtering drawable quads without per-frame allocation.
    scratch: Vec<Quad>,
    held_screen: Option<(u32, u32, u32, u32)>,
    stats: BatchStats,
}

/// What the batch uploaded and drew: the counters of the performance
/// benchmark (M8 step C4). [`Batch2d::take_stats`] returns them and starts
/// counting again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatchStats {
    /// Quads prepared.
    pub quads: usize,
    /// Draw calls of the prepared quads.
    pub draws: usize,
    /// Texture and buffer writes.
    pub uploads: usize,
    /// Bytes those writes moved.
    pub upload_bytes: u64,
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn write(queue: &wgpu::Queue, t: &wgpu::Texture, w: u32, h: u32, bpp: u32, data: &[u8]) {
    write_at(queue, t, 0, w, h, bpp, data);
}

/// Writes `h` rows of a one-byte texture of width `w` from row `y`.
fn write_rows(queue: &wgpu::Queue, t: &wgpu::Texture, w: u32, y: u32, h: u32, data: &[u8]) {
    write_at(queue, t, y, w, h, 1, data);
}

fn write_at(queue: &wgpu::Queue, t: &wgpu::Texture, y: u32, w: u32, h: u32, bpp: u32, data: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: t,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * bpp),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

fn view(t: &wgpu::Texture) -> wgpu::TextureView {
    t.create_view(&wgpu::TextureViewDescriptor::default())
}

/// Writes `h` rows of a four-byte RGBA8 texture of width `w` from row `y`.
fn write_rows_rgba(queue: &wgpu::Queue, t: &wgpu::Texture, w: u32, y: u32, h: u32, data: &[u8]) {
    write_at(queue, t, y, w, h, 4, data);
}

const INSTANCE_ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Sint32x4,
    1 => Sint32x4,
    2 => Uint32,
    3 => Uint32,
    4 => Sint32x4,
];

impl Batch2d {
    /// Builds the pipeline for a non-sRGB `format` (colours and palettes
    /// are stored bytes, written unchanged).
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let size = ATLAS_SIZE.min(device.limits().max_texture_dimension_2d);
        let tex_entry = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let float = wgpu::TextureSampleType::Float { filterable: false };
        let layout0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("batch2d"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(16),
                    },
                    count: None,
                },
                tex_entry(1, wgpu::TextureSampleType::Uint),
                tex_entry(2, float),
            ],
        });
        let layout1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("batch2d image"),
            entries: &[tex_entry(0, float)],
        });
        let screen = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("batch2d screen"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas = texture(
            device,
            "batch2d atlas",
            size,
            size,
            wgpu::TextureFormat::R8Uint,
        );
        let palettes = texture(
            device,
            "batch2d palettes",
            256,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let group0 = Self::group0(device, &layout0, &screen, &atlas, &palettes);
        let dummy_t = texture(
            device,
            "batch2d dummy",
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let dummy = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("batch2d dummy"),
            layout: &layout1,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view(&dummy_t)),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("batch2d"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SOURCE.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("batch2d"),
            bind_group_layouts: &[Some(&layout0), Some(&layout1)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("batch2d"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &INSTANCE_ATTRIBUTES,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let capacity = 1024;
        let instances = Self::instance_buffer(device, capacity);
        // The dummy texture stays alive through its bind group.
        Self {
            pipeline,
            layout0,
            layout1,
            screen,
            atlas,
            palettes,
            group0,
            dummy,
            images: BTreeMap::new(),
            icon_pages: BTreeMap::new(),
            instances,
            capacity,
            runs: Vec::new(),
            held: Vec::new(),
            scratch: Vec::new(),
            held_screen: None,
            stats: BatchStats::default(),
        }
    }

    fn instance_buffer(device: &wgpu::Device, n: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("batch2d instances"),
            size: n * std::mem::size_of::<Quad>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn group0(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        screen: &wgpu::Buffer,
        atlas: &wgpu::Texture,
        palettes: &wgpu::Texture,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("batch2d"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: screen.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view(atlas)),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view(palettes)),
                },
            ],
        })
    }

    /// The counters since the last call, and a fresh start.
    pub fn take_stats(&mut self) -> BatchStats {
        std::mem::take(&mut self.stats)
    }

    /// The side of the GPU atlas: [`ATLAS_SIZE`], or less on a device whose
    /// texture limit is smaller. A larger [`Atlas`] is not uploaded.
    pub fn atlas_side(&self) -> u32 {
        self.atlas.width()
    }

    /// Uploads the atlas when it changed since the last upload.
    pub fn upload_atlas(&mut self, queue: &wgpu::Queue, atlas: &mut Atlas) {
        if let Some((from, to)) = atlas.dirty {
            if atlas.size <= self.atlas_side() {
                // design: render (#123): the changed rows alone
                let rows = &atlas.pixels[(from * atlas.size) as usize..(to * atlas.size) as usize];
                self.stats.uploads += 1;
                self.stats.upload_bytes += rows.len() as u64;
                write_rows(queue, &self.atlas, atlas.size, from, to - from, rows);
            } else {
                // design: render (#103): said, not skipped silently
                log::warn!(
                    "a sprite atlas of {0} × {0} is not uploaded to the GPU atlas of {1} × {1}",
                    atlas.size,
                    self.atlas_side()
                );
            }
            atlas.uploaded();
        }
    }

    /// Replaces the palette rows (256 RGBA entries each).
    pub fn set_palettes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rows: &[[u8; 1024]],
    ) {
        let n = rows.len().max(1) as u32;
        if self.palettes.height() != n {
            self.palettes = texture(
                device,
                "batch2d palettes",
                256,
                n,
                wgpu::TextureFormat::Rgba8Unorm,
            );
            self.group0 = Self::group0(
                device,
                &self.layout0,
                &self.screen,
                &self.atlas,
                &self.palettes,
            );
        }
        if !rows.is_empty() {
            let bytes: Vec<u8> = rows.iter().flatten().copied().collect();
            self.stats.uploads += 1;
            self.stats.upload_bytes += bytes.len() as u64;
            write(queue, &self.palettes, 256, n, 4, &bytes);
        }
    }

    /// Creates or updates an RGBA image (tightly packed, top row first).
    pub fn set_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) {
        if w == 0 || h == 0 {
            return;
        }
        let fresh = self
            .images
            .get(&id)
            .is_none_or(|i| i.size != (w, h) || i.texture.is_none());
        if fresh {
            let t = texture(
                device,
                "batch2d image",
                w,
                h,
                wgpu::TextureFormat::Rgba8Unorm,
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("batch2d image"),
                layout: &self.layout1,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(&t)),
                }],
            });
            self.images.insert(
                id,
                GpuImage {
                    texture: Some(t),
                    size: (w, h),
                    group,
                },
            );
        }
        if let Some(t) = self.images.get(&id).and_then(|i| i.texture.as_ref()) {
            self.stats.uploads += 1;
            self.stats.upload_bytes += rgba.len() as u64;
            write(queue, t, w, h, 4, rgba);
        }
    }

    /// Makes image `id` draw from `view`, a filterable RGBA texture of
    /// `size` the caller owns and renders into (a render target), in place
    /// of any image of that id.
    pub fn set_image_view(
        &mut self,
        device: &wgpu::Device,
        id: u32,
        view: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("batch2d image view"),
            layout: &self.layout1,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            }],
        });
        self.images.insert(
            id,
            GpuImage {
                texture: None,
                size,
                group,
            },
        );
    }

    /// Removes image `id` and frees its texture (or lets go of the caller's
    /// view); quads of a missing image are not drawn.
    pub fn remove_image(&mut self, id: u32) {
        self.images.remove(&id);
    }

    /// Uploads dirty rows of HD UI RGBA icon page `page`, creating or resizing
    /// the GPU texture if needed.
    pub fn upload_icon_page(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        page: u32,
        atlas: &mut RgbaAtlas,
    ) {
        let size = atlas.size();
        if size == 0 || size > device.limits().max_texture_dimension_2d {
            atlas.uploaded();
            return;
        }
        let fresh = self
            .icon_pages
            .get(&page)
            .is_none_or(|p| p.size != (size, size));
        if fresh {
            let t = texture(
                device,
                "batch2d icon page",
                size,
                size,
                wgpu::TextureFormat::Rgba8Unorm,
            );
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("batch2d icon page"),
                layout: &self.layout1,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(&t)),
                }],
            });
            self.icon_pages.insert(
                page,
                GpuImage {
                    texture: Some(t),
                    size: (size, size),
                    group,
                },
            );
            atlas.touch();
        }
        if let Some((from, to)) = atlas.dirty
            && let Some(t) = self.icon_pages.get(&page).and_then(|p| p.texture.as_ref())
        {
            let stride = size as usize * 4;
            let rows = &atlas.pixels[from as usize * stride..to as usize * stride];
            self.stats.uploads += 1;
            self.stats.upload_bytes += rows.len() as u64;
            write_rows_rgba(queue, t, size, from, to - from, rows);
            atlas.uploaded();
        }
    }

    /// Removes all uploaded HD icon pages.
    pub fn clear_icon_pages(&mut self) {
        self.icon_pages.clear();
    }

    /// Writes the quads of the next [`draw`](Self::draw) for a target of
    /// `size` logical pixels at 1× display factor and 1× map scale.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        quads: &[Quad],
    ) {
        self.prepare_scaled(device, queue, size, 1, 1, quads);
    }

    /// Writes the quads of the next [`draw`](Self::draw) for a logical view of
    /// `size` pixels rendered onto a viewport scaled by `display_factor` with
    /// HD map density `map_scale`.
    pub fn prepare_scaled(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        display_factor: u32,
        map_scale: u32,
        quads: &[Quad],
    ) {
        let factor = display_factor.max(1);
        let mscale = map_scale.max(1);
        let key = (size.0, size.1, factor, mscale);
        if self.held_screen != Some(key) {
            let uniform = ScreenUniform {
                size: [size.0 as f32, size.1 as f32],
                display_factor: factor,
                map_scale: mscale,
            };
            queue.write_buffer(&self.screen, 0, bytemuck::bytes_of(&uniform));
            self.held_screen = Some(key);
        }
        // As `reference`: a quad without size draws nothing (the shader
        // would mirror a negative size and clamp a zero source wrongly).
        let all_drawable = quads.iter().all(Quad::drawable);
        let mut scratch = std::mem::take(&mut self.scratch);
        let active: &[Quad] = if all_drawable {
            quads
        } else {
            scratch.clear();
            scratch.extend(quads.iter().copied().filter(Quad::drawable));
            &scratch
        };
        self.stats.quads += active.len();
        let same = active
            .iter()
            .zip(&self.held)
            .take_while(|(a, b)| a == b)
            .count();
        if same != active.len() || same != self.held.len() {
            let n = active.len() as u64;
            let upload_from = if n > self.capacity {
                self.capacity = n.next_power_of_two();
                self.instances = Self::instance_buffer(device, self.capacity);
                0
            } else {
                same
            };
            if upload_from < active.len() {
                let offset = (upload_from * std::mem::size_of::<Quad>()) as u64;
                let tail = &active[upload_from..];
                queue.write_buffer(&self.instances, offset, bytemuck::cast_slice(tail));
                self.stats.uploads += 1;
                self.stats.upload_bytes += std::mem::size_of_val(tail) as u64;
            }
            if all_drawable {
                self.held.truncate(same);
                self.held.extend_from_slice(&active[same..]);
            } else {
                std::mem::swap(&mut self.held, &mut scratch);
            }
            // Reuse the draw runs of the common prefix too. The first
            // changed quad may split a run or extend the preceding one.
            let kept = self
                .runs
                .partition_point(|&(_, first, _)| (first as usize) < same);
            self.runs.truncate(kept);
            if let Some((_, first, len)) = self.runs.last_mut() {
                *len = same as u32 - *first;
            }
            for (i, q) in self.held.iter().enumerate().skip(same) {
                let binding = if q.mode() == MODE_IMAGE {
                    RunBinding::Image(q.image)
                } else if q.mode() == MODE_RGBA_SPRITE && q.is_hd() {
                    RunBinding::IconPage(q.image)
                } else {
                    RunBinding::None
                };
                match self.runs.last_mut() {
                    Some((last, _, len)) if *last == binding => *len += 1,
                    _ => self.runs.push((binding, i as u32, 1)),
                }
            }
        }
        self.scratch = scratch;
        self.stats.draws += self.runs.len();
    }

    /// Records the prepared quads into `pass`.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.runs.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group0, &[]);
        let stride = std::mem::size_of::<Quad>() as u64;
        for &(binding, first, len) in &self.runs {
            let group = match binding {
                RunBinding::None => &self.dummy,
                RunBinding::Image(i) => match self.images.get(&i) {
                    Some(img) => &img.group,
                    None => continue,
                },
                RunBinding::IconPage(p) => match self.icon_pages.get(&p) {
                    Some(page) => &page.group,
                    None => continue,
                },
            };
            pass.set_bind_group(1, group, &[]);
            let from = u64::from(first) * stride;
            let to = from + u64::from(len) * stride;
            pass.set_vertex_buffer(0, self.instances.slice(from..to));
            pass.draw(0..6, 0..len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quad_is_64_bytes_and_packs_colours() {
        assert_eq!(std::mem::size_of::<Quad>(), 64);
        assert_eq!(std::mem::offset_of!(Quad, full_dst), 40);
        assert_eq!(std::mem::offset_of!(Quad, image), 56);
        assert_eq!(std::mem::size_of::<ScreenUniform>(), 16);
        assert_eq!(std::mem::offset_of!(ScreenUniform, display_factor), 8);
        assert_eq!(std::mem::offset_of!(ScreenUniform, map_scale), 12);
        assert_eq!(pack([1, 2, 3, 4]).to_le_bytes(), [1, 2, 3, 4]);
    }

    #[test]
    fn clipping_moves_source_with_destination() {
        let q = Quad::sprite(10, 10, [100, 200, 8, 8], 0);
        let c = clip(q, [12, 0, 100, 15]).unwrap();
        assert_eq!(c.dst, [12, 10, 6, 5]);
        assert_eq!(c.src, [102, 200, 6, 5]);
        assert!(clip(q, [0, 0, 10, 10]).is_none());
        let s = clip(Quad::solid([0, 0, 10, 10], [1, 1, 1, 1]), [5, 5, 10, 10]).unwrap();
        assert_eq!(s.dst, [5, 5, 5, 5]);
    }

    #[test]
    fn lines_cover_both_ends() {
        let l = line((0, 0), (4, 2), [9, 9, 9, 255]);
        assert_eq!(l.first().unwrap().dst, [0, 0, 1, 1]);
        assert_eq!(l.last().unwrap().dst, [3, 2, 2, 1]);
        assert_eq!(l.len(), 3);
        assert_eq!(line((3, 3), (3, 3), [0; 4]).len(), 1);
    }

    /// design: render (#125): a straight line is one quad, a run of the
    /// walk on one row or column is one quad either way it is walked, and
    /// a line appended to others never extends their quads.
    #[test]
    fn render_perf_125_runs_are_one_quad() {
        let ink = [9, 9, 9, 255];
        assert_eq!(dsts(&line((0, 0), (99, 0), ink)), [[0, 0, 100, 1]]);
        assert_eq!(dsts(&line((99, 0), (0, 0), ink)), [[0, 0, 100, 1]]);
        assert_eq!(dsts(&line((5, 9), (5, 0), ink)), [[5, 0, 1, 10]]);
        assert_eq!(dsts(&line((5, 0), (5, 9), ink)), [[5, 0, 1, 10]]);
        assert_eq!(
            dsts(&line((4, 2), (0, 0), ink)),
            [[4, 2, 1, 1], [2, 1, 2, 1], [0, 0, 2, 1]]
        );
        let mut out = line((0, 0), (3, 0), ink);
        line_into(&mut out, (4, 0), (6, 0), ink);
        assert_eq!(dsts(&out), [[0, 0, 4, 1], [4, 0, 3, 1]]);
    }

    fn dsts(q: &[Quad]) -> Vec<[i32; 4]> {
        q.iter().map(|q| q.dst).collect()
    }

    /// design: render (#125) (a line's quads): every line's quads cover
    /// exactly the pixels of its Bresenham walk, each pixel once (so a
    /// translucent line blends each pixel once), all of one colour.
    #[test]
    fn render_perf_125_line_quads_cover_the_walk_once() {
        fn walk(from: (i32, i32), to: (i32, i32)) -> Vec<(i32, i32)> {
            let (mut x, mut y) = from;
            let dx = (to.0 - x).abs();
            let dy = -(to.1 - y).abs();
            let sx = if x < to.0 { 1 } else { -1 };
            let sy = if y < to.1 { 1 } else { -1 };
            let mut err = dx + dy;
            let mut out = Vec::new();
            loop {
                out.push((x, y));
                if (x, y) == to {
                    break;
                }
                let e2 = 2 * err;
                if e2 >= dy {
                    err += dy;
                    x += sx;
                }
                if e2 <= dx {
                    err += dx;
                    y += sy;
                }
            }
            out
        }
        let ink = [10, 20, 30, 128];
        let mut ends = Vec::new();
        for (x, y) in [(0, 0), (5, 3), (-4, 7), (13, -2)] {
            for (dx, dy) in [
                (0, 0),
                (9, 0),
                (-9, 0),
                (0, 9),
                (0, -9),
                (9, 9),
                (-9, 9),
                (9, 4),
                (4, 9),
                (-9, -4),
                (-4, -9),
                (17, 3),
                (3, -17),
                (-40, 13),
                (1, 1),
                (2, 1),
            ] {
                ends.push(((x, y), (x + dx, y + dy)));
            }
        }
        for (from, to) in ends {
            let quads = line(from, to, ink);
            let mut covered = Vec::new();
            for q in &quads {
                assert_eq!(*q, Quad::solid(q.dst, ink), "{from:?} to {to:?}");
                let [x, y, w, h] = q.dst;
                assert!(w > 0 && h > 0);
                for py in y..y + h {
                    for px in x..x + w {
                        covered.push((px, py));
                    }
                }
            }
            let n = covered.len();
            covered.sort_unstable();
            covered.dedup();
            assert_eq!(covered.len(), n, "{from:?} to {to:?}: a pixel twice");
            let mut want = walk(from, to);
            want.sort_unstable();
            assert_eq!(covered, want, "{from:?} to {to:?}");
        }
    }

    #[test]
    fn atlas_packs_shelves_and_reports_full() {
        let mut a = Atlas::new(16);
        let r = a.add(10, 4, &[7; 40]).unwrap();
        assert_eq!(r, [0, 0, 10, 4]);
        let r2 = a.add(10, 4, &[8; 40]).unwrap();
        assert_eq!(r2, [0, 5, 10, 4]);
        assert_eq!(a.get(0, 5), 8);
        assert!(a.add(16, 16, &[1; 256]).is_none());
    }

    /// design: render (#103): an image that does not fit changes nothing,
    /// so the rest of the shelf still takes smaller images.
    #[test]
    fn a_failed_add_changes_nothing() {
        let mut a = Atlas::new(16);
        assert_eq!(a.add(10, 4, &[7; 40]), Some([0, 0, 10, 4]));
        // Too wide for the shelf, too tall for a new one.
        assert_eq!(a.add(10, 12, &[8; 120]), None);
        assert_eq!(a.add(4, 4, &[9; 16]), Some([11, 0, 4, 4]));
        assert_eq!(a.get(11, 0), 9);
        assert_eq!(a.get(0, 5), 0, "nothing written below the shelf");
    }

    #[test]
    fn reference_draws_modes_in_order() {
        let mut a = Atlas::new(8);
        let r = a.add(2, 1, &[0, 3]).unwrap();
        let mut pal = [0u8; 1024];
        pal[12..16].copy_from_slice(&[10, 20, 30, 255]);
        let q = [
            Quad::solid([0, 0, 2, 1], [200, 0, 0, 255]),
            Quad::sprite(0, 0, r, 0),
            Quad::solid([0, 0, 1, 1], [0, 0, 255, 128]),
        ];
        let px = reference(&q, &a, &[pal], &BTreeMap::new(), 2, 1);
        assert_eq!(&px[4..8], &[10, 20, 30, 255]);
        // Index 0 is transparent: the red stays under the translucent blue.
        assert_eq!(&px[0..4], &[100, 0, 128, 255]);
    }

    /// design: render (#151): a quad with an empty or negative source or
    /// destination size draws nothing, in the reference as in the shader's
    /// upload (no mirrored drawing)
    #[test]
    fn a_quad_without_size_draws_nothing() {
        let mut a = Atlas::new(8);
        let r = a.add(2, 2, &[3; 4]).unwrap();
        let mut pal = [0u8; 1024];
        pal[12..16].copy_from_slice(&[10, 20, 30, 255]);
        let mut image = BTreeMap::new();
        image.insert(
            4,
            CpuImage {
                w: 2,
                h: 2,
                rgba: vec![255; 16],
            },
        );
        let sprite = Quad::sprite(0, 0, r, 0);
        for q in [
            Quad {
                src: [r[0], r[1], 0, 2],
                ..sprite
            },
            Quad {
                src: [r[0], r[1], 2, 0],
                ..sprite
            },
            Quad {
                src: [r[0], r[1], 0, 0],
                ..Quad::glyph(0, 0, r, [255; 4])
            },
            Quad::image(4, (0, 2), [0, 0, 2, 2]),
            Quad::image(4, (2, 2), [2, 2, -2, -2]),
            Quad::solid([2, 0, -2, 2], [255; 4]),
        ] {
            let px = reference(&[q], &a, &[pal], &image, 2, 2);
            assert!(
                px.chunks(4).all(|p| p == [0, 0, 0, 255]),
                "{q:?} draws nothing"
            );
        }
    }
}
