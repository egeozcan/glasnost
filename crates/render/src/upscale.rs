//! Palette-aware 2× pixel-art upscaling for 1× indexed sprites (`.SHP`) and
//! isometric terrain tiles (`.TMP`).
//!
//! Strictly presentation-only: outputs a `2×` [`IndexedImage`] whose dimensions
//! are exactly double the source image so it plugs directly into
//! `Scene::add_image_scaled(img, 2)` without changing palettes, house colours,
//! lighting tables, or simulation state.
//!
//! Uses a directional edge-aware 2× rule (xBR/EPX-style perceptual YUV
//! similarity + diagonal continuity) while isolating semantic palette classes
//! (transparency `0`, house remap `16..=31`, and tint-exempt `240..=254`) so
//! house accents and glowing lights never bleed into adjacent materials.

use glasnost_fmt::image::{IndexedImage, Palette};

use crate::palette::{REMAP_RANGE, TINT_EXEMPT};

/// Options controlling [`upscale_2x_indexed`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UpscaleOptions {
    /// Whether the image is an isometric terrain tile diamond (`60×30` → `120×60`,
    /// etc.): samples only inside the 1× diamond and fills every pixel of the
    /// scaled 2× diamond seamlessly without leaking exterior index `0`.
    pub is_diamond: bool,
    /// Protect house-colour remap indices (`16..=31`) and tint-exempt glow
    /// indices (`240..=254`) as separate semantic classes so they never bleed
    /// across material boundaries.
    pub preserve_remap: bool,
}

/// Whether `(x, y)` lies inside a `tw × th` isometric tile diamond matching
/// `glasnost_fmt::tmp::diamond_rows` and `map_gpu.wgsl::in_diamond_scaled`.
#[inline]
pub fn in_diamond(x: i32, y: i32, tw: i32, th: i32) -> bool {
    let half = th / 2;
    if y < 0 || y >= th - 1 || half <= 0 {
        return false;
    }
    let n = if y < half {
        4 * (y + 1)
    } else {
        4 * (th - 1 - y)
    };
    let f = (tw - n) / 2;
    x >= f && x < f + n
}

/// Clamps `(x, y)` into the nearest pixel inside a `tw × th` isometric tile
/// diamond, assuming `tw >= 4` and `th >= 2`.
#[inline]
fn clamp_to_diamond(x: i32, y: i32, tw: i32, th: i32) -> (i32, i32) {
    let ry = y.clamp(0, (th - 2).max(0));
    let half = th / 2;
    let n = if ry < half {
        4 * (ry + 1)
    } else {
        4 * (th - 1 - ry)
    };
    let f = (tw - n) / 2;
    let rx = x.clamp(f.max(0), (f + n - 1).min(tw - 1).max(0));
    (rx, ry)
}

/// Semantic palette class: prevents house-colour remap or fullbright glow
/// indices from crossing into ordinary shaded surfaces.
#[inline]
fn pixel_class(idx: u8, opts: UpscaleOptions) -> u8 {
    if !opts.is_diamond && idx == 0 {
        return 0;
    }
    if opts.preserve_remap {
        if REMAP_RANGE.contains(&idx) {
            return 1;
        }
        if TINT_EXEMPT.contains(&idx) {
            return 2;
        }
    }
    3
}

/// Precomputed integer YUV entries for fast perceptual color distance.
struct YuvLut {
    y: [i32; 256],
    u: [i32; 256],
    v: [i32; 256],
}

impl YuvLut {
    fn from_palette(pal: &Palette) -> Self {
        let mut lut = Self {
            y: [0; 256],
            u: [0; 256],
            v: [0; 256],
        };
        for (i, c) in pal.colors.iter().enumerate() {
            let (r, g, b) = (i32::from(c.r), i32::from(c.g), i32::from(c.b));
            // Standard BT.601 integer approximation scaled by 256.
            lut.y[i] = (77 * r + 150 * g + 29 * b) >> 8;
            lut.u[i] = ((-43 * r - 85 * g + 128 * b) >> 8) + 128;
            lut.v[i] = ((128 * r - 107 * g - 21 * b) >> 8) + 128;
        }
        lut
    }

    /// Weighted perceptual distance (xBR weights: 48·|ΔY| + 7·|ΔU| + 6·|ΔV|).
    #[inline]
    fn dist(&self, a: u8, b: u8) -> u32 {
        if a == b {
            return 0;
        }
        let (ai, bi) = (usize::from(a), usize::from(b));
        let dy = (self.y[ai] - self.y[bi]).unsigned_abs();
        let du = (self.u[ai] - self.u[bi]).unsigned_abs();
        let dv = (self.v[ai] - self.v[bi]).unsigned_abs();
        48 * dy + 7 * du + 6 * dv
    }
}

/// Threshold below which two same-class palette entries count as perceptually
/// similar edge partners (roughly 20 luma steps).
const SIMILAR_THRESHOLD: u32 = 48 * 20;

/// Upscales a 1× indexed image to 2× using directional edge-aware pixel-art
/// interpolation (xBR/EPX-style) while staying strictly within the palette and
/// preserving transparency, remap ranges, and isometric tile diamonds.
pub fn upscale_2x_indexed(
    src: &IndexedImage,
    palette: &Palette,
    opts: UpscaleOptions,
) -> Option<IndexedImage> {
    let w = src.width();
    let h = src.height();
    if w == 0 || h == 0 {
        return Some(IndexedImage::empty());
    }
    let dw = w.checked_mul(2)?;
    let dh = h.checked_mul(2)?;
    let (wi, hi) = (w as i32, h as i32);
    let (dwi, dhi) = (dw as i32, dh as i32);
    let spx = src.pixels();
    let lut = YuvLut::from_palette(palette);
    let mut out = vec![0u8; (dw as usize).checked_mul(dh as usize)?];

    let sample = |x: i32, y: i32| -> Option<u8> {
        if opts.is_diamond {
            if !in_diamond(x, y, wi, hi) {
                return None;
            }
            Some(spx[(y * wi + x) as usize])
        } else {
            let cx = x.clamp(0, wi - 1);
            let cy = y.clamp(0, hi - 1);
            Some(spx[(cy * wi + cx) as usize])
        }
    };

    let similar = |a: Option<u8>, b: Option<u8>| -> bool {
        let (Some(a), Some(b)) = (a, b) else {
            return false;
        };
        if pixel_class(a, opts) != pixel_class(b, opts) {
            return false;
        }
        lut.dist(a, b) <= SIMILAR_THRESHOLD
    };

    let dist_opt = |a: Option<u8>, b: Option<u8>| -> u32 {
        match (a, b) {
            (Some(a), Some(b)) if pixel_class(a, opts) == pixel_class(b, opts) => lut.dist(a, b),
            (None, None) => 0,
            _ => 48 * 255,
        }
    };

    // Evaluates one subpixel corner of centre `e` adjacent to orthogonal
    // neighbours `n1` and `n2` (with opposite orthogonal neighbours `opp1`,
    // `opp2`, inner diagonal `diag_near`, flanking diagonals `flank1`, `flank2`,
    // and opposite diagonal `diag_far`).
    #[allow(clippy::too_many_arguments)]
    let pick_corner = |e: u8,
                       n1: Option<u8>,
                       n2: Option<u8>,
                       opp1: Option<u8>,
                       opp2: Option<u8>,
                       diag_near: Option<u8>,
                       flank1: Option<u8>,
                       flank2: Option<u8>,
                       diag_far: Option<u8>|
     -> u8 {
        let (Some(c1), Some(c2)) = (n1, n2) else {
            return e;
        };
        // Both corner neighbours must belong to the same non-transparent class
        // and be perceptually close to each other.
        let cls = pixel_class(c1, opts);
        if cls == 0 || !similar(n1, n2) {
            return e;
        }
        // Only round corners against distinct orthogonal opposites (classic
        // EPX / Scale2x guard against blurring 1px lines or flat areas).
        if similar(n1, opp1) || similar(n2, opp2) {
            return e;
        }
        // If centre already matches the corner neighbours, no change needed.
        if similar(Some(e), n1) && similar(Some(e), n2) {
            return e;
        }
        // Protect transparent sprite cutouts from bloating unless both
        // neighbours form a strong opaque diagonal and the corner is not an
        // isolated 1px tip.
        if !opts.is_diamond && e == 0 {
            let e_opt = Some(e);
            if !similar(e_opt, opp1) || !similar(e_opt, opp2) {
                return 0;
            }
        }
        // Compare xBR-style diagonal continuity weights (lower = stronger):
        // - `w_cut`: `n1–n2` separates `diag_near` from `flank1–e–flank2` (smooth staircase)
        // - `w_keep`: `diag_near–e–diag_far` is a line or sharp 90° corner (keep `e`)
        let e_opt = Some(e);
        let w_cut = dist_opt(n1, n2) + dist_opt(e_opt, flank1) + dist_opt(e_opt, flank2);
        let w_keep = dist_opt(e_opt, diag_near)
            + dist_opt(e_opt, diag_far)
            + dist_opt(n1, flank1)
            + dist_opt(n2, flank2);
        if w_cut < w_keep {
            // Pick the neighbour closer to the corner's inner diagonal context.
            if dist_opt(n1, diag_near) <= dist_opt(n2, diag_near) {
                c1
            } else {
                c2
            }
        } else {
            e
        }
    };

    for sy in 0..hi {
        for sx in 0..wi {
            let e_opt = sample(sx, sy);
            let Some(e) = e_opt else {
                continue;
            };
            // 3×3 neighbourhood:
            //   a b c
            //   d e f
            //   g h i
            let b = sample(sx, sy - 1);
            let d = sample(sx - 1, sy);
            let f = sample(sx + 1, sy);
            let h = sample(sx, sy + 1);

            let dx = (sx * 2) as usize;
            let dy = (sy * 2) as usize;
            let stride = dw as usize;
            // `pick_corner` keeps `e` beside a neighbour equal to it, so a
            // pixel inside a line or a flat area, as most of a sprite is,
            // needs no more work.
            if b == e_opt && h == e_opt || d == e_opt && f == e_opt {
                out[dy * stride + dx..][..2].fill(e);
                out[(dy + 1) * stride + dx..][..2].fill(e);
                continue;
            }

            let a = sample(sx - 1, sy - 1);
            let c = sample(sx + 1, sy - 1);
            let g = sample(sx - 1, sy + 1);
            let i = sample(sx + 1, sy + 1);

            let tl = pick_corner(e, b, d, h, f, a, c, g, i);
            let tr = pick_corner(e, b, f, h, d, c, a, i, g);
            let bl = pick_corner(e, h, d, b, f, g, i, a, c);
            let br = pick_corner(e, h, f, b, d, i, g, c, a);

            out[dy * stride + dx] = tl;
            out[dy * stride + dx + 1] = tr;
            out[(dy + 1) * stride + dx] = bl;
            out[(dy + 1) * stride + dx + 1] = br;
        }
    }

    if opts.is_diamond {
        // Ensure every pixel inside the 2× diamond is filled (including the
        // extra outer bevel/bottom row that sits just outside the 1× diamond)
        // and every pixel outside the 2× diamond is index 0.
        let stride = dw as usize;
        for dy in 0..dhi {
            for dx in 0..dwi {
                let inside_2x = in_diamond(dx, dy, dwi, dhi);
                if !inside_2x {
                    out[dy as usize * stride + dx as usize] = 0;
                } else if !in_diamond(dx / 2, dy / 2, wi, hi) {
                    let (cx, cy) = clamp_to_diamond(dx / 2, dy / 2, wi, hi);
                    out[dy as usize * stride + dx as usize] = spx[(cy * wi + cx) as usize];
                }
            }
        }
    }

    IndexedImage::new(dw, dh, out).ok()
}

#[cfg(test)]
mod tests {
    use glasnost_fmt::image::Rgb8;

    use super::*;

    fn test_palette() -> Palette {
        let mut pal = Palette::default();
        pal.colors[1] = Rgb8::new(200, 200, 200);
        pal.colors[2] = Rgb8::new(30, 30, 30);
        pal.colors[18] = Rgb8::new(200, 200, 200); // same RGB as 1, but in REMAP_RANGE!
        pal.colors[245] = Rgb8::new(200, 200, 200); // same RGB as 1, but in TINT_EXEMPT!
        pal
    }

    #[test]
    fn smooths_diagonal_staircase_while_preserving_palette_indices() {
        let pal = test_palette();
        // Diagonal step of index 1 against index 2.
        #[rustfmt::skip]
        let src = IndexedImage::new(4, 4, vec![
            1, 1, 2, 2,
            1, 2, 2, 2,
            2, 2, 2, 2,
            2, 2, 2, 2,
        ]).unwrap();
        let up = upscale_2x_indexed(&src, &pal, UpscaleOptions::default()).unwrap();
        assert_eq!((up.width(), up.height()), (8, 8));
        // Top-left subpixel of (1, 1) (which is index 2 bordered by 1 above and 1 left)
        // rounds cleanly to 1, smoothing the diagonal edge.
        assert_eq!(up.pixels()[2 * 8 + 2], 1);
        // Bottom-right subpixel of (1, 1) stays 2.
        assert_eq!(up.pixels()[3 * 8 + 3], 2);
        // Every output pixel comes from the source palette indices {1, 2}.
        assert!(up.pixels().iter().all(|&p| p == 1 || p == 2));

        // Sharp 90° box corner stays sharp (does not round off).
        #[rustfmt::skip]
        let box_src = IndexedImage::new(3, 3, vec![
            1, 1, 1,
            1, 2, 2,
            1, 2, 2,
        ]).unwrap();
        let box_up = upscale_2x_indexed(&box_src, &pal, UpscaleOptions::default()).unwrap();
        assert_eq!(box_up.pixels()[2 * 6 + 2], 2);
    }

    #[test]
    fn remap_and_exempt_classes_never_bleed_into_ordinary_pixels() {
        let pal = test_palette();
        // Index 18 (remap) and index 1 (ordinary) have identical RGB in test_palette(),
        // yet preserve_remap must keep their classes separate.
        #[rustfmt::skip]
        let src = IndexedImage::new(3, 3, vec![
            2,  18, 2,
            1,  2,  2,
            2,  2,  2,
        ]).unwrap();
        let up = upscale_2x_indexed(
            &src,
            &pal,
            UpscaleOptions {
                is_diamond: false,
                preserve_remap: true,
            },
        )
        .unwrap();
        // Centre (1, 1) has top = 18 (remap) and left = 1 (ordinary); they
        // must NOT partner across classes, so its TL subpixel stays 2.
        assert_eq!(up.pixels()[2 * 6 + 2], 2);
    }

    #[test]
    fn diamond_upscale_fills_every_2x_diamond_pixel_without_exterior_leak() {
        let pal = test_palette();
        let (w, h) = (60u32, 30u32);
        let mut px = vec![0u8; (w * h) as usize];
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                if in_diamond(x, y, w as i32, h as i32) {
                    px[(y * w as i32 + x) as usize] = 1;
                }
            }
        }
        let src = IndexedImage::new(w, h, px).unwrap();
        let up = upscale_2x_indexed(
            &src,
            &pal,
            UpscaleOptions {
                is_diamond: true,
                preserve_remap: false,
            },
        )
        .unwrap();
        assert_eq!((up.width(), up.height()), (120, 60));
        for y in 0..60 {
            for x in 0..120 {
                let got = up.pixels()[(y * 120 + x) as usize];
                if in_diamond(x, y, 120, 60) {
                    assert_eq!(got, 1, "missing diamond pixel at ({x}, {y})");
                } else {
                    assert_eq!(got, 0, "exterior pixel leaked at ({x}, {y})");
                }
            }
        }
    }
}
