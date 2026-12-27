//! SHP sprites, TS/RA2 variant ("SHP-TS"): a canvas size and a list of
//! frames, each a rectangle placed on the canvas.
//!
//! File header: `u16 0, u16 canvas width, u16 canvas height, u16 frames`.
//! Each frame header (24 bytes): `u16 x, u16 y, u16 width, u16 height,
//! u8 compression, 3 raw bytes, u32 colour, u32 reserved, u32 data offset`
//! (offset 0: the frame has no pixels). Only the low byte of the
//! compression word is the mode, as OpenRA reads it; real files carry
//! other values in the next three bytes, and other modes on empty frames.
//! Compression:
//!
//! - 0 and 1: `width × height` raw indices;
//! - 2: per row, a `u16` row length (counting itself) then raw indices;
//! - 3: per row, a `u16` row length (counting itself) then zero-run
//!   encoded indices: a non-zero byte is one pixel, `0, n` is `n`
//!   transparent pixels. A row's last run may reach past the row end; the
//!   excess is dropped (real files end rows one pixel past).
//!
//! Layout from XCC's `cc_structures.h` and `shp_decode.cpp` (decode3) and
//! OpenRA's `ShpTSLoader.cs` (GPL-3.0-or-later; XCC Copyright (C) 2000 Olaf
//! van der Spek, OpenRA Copyright (c) The OpenRA Developers and
//! Contributors). The two disagree on compression 2: XCC decodes it like 3,
//! OpenRA reads one length prefix for the whole frame; we read a prefix per
//! row, as for 3, and the local lane checks that against real files.

use std::collections::{BTreeMap, HashMap, hash_map::Entry};

use crate::bytes::{PutLe, Reader, len_u16, len_u32};
use crate::error::{Error, Result};
use crate::fixture::FixtureWriter;
use crate::image::IndexedImage;
use crate::limits::MAX_IMAGE_PIXELS;

/// Length of the file header.
pub const HEADER_LEN: usize = 8;
/// Length of one frame header.
pub const FRAME_HEADER_LEN: usize = 24;

/// One frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShpFrame {
    /// Left edge on the canvas.
    pub x: u16,
    /// Top edge on the canvas.
    pub y: u16,
    /// Width of the frame's rectangle.
    pub width: u16,
    /// Height of the frame's rectangle.
    pub height: u16,
    /// Compression mode (0–3 for frames with pixels; see the module docs).
    pub compression: u8,
    /// The three raw bytes after the compression mode.
    pub compression_extra: [u8; 3],
    /// Colour field, kept raw.
    pub color: u32,
    /// Reserved field, kept raw.
    pub reserved: u32,
    /// Offset of the pixel data in the file; 0 for an empty frame.
    pub offset: u32,
}

impl ShpFrame {
    /// Whether the frame has no pixels.
    pub fn is_empty(&self) -> bool {
        self.offset == 0 || self.width == 0 || self.height == 0
    }
}

/// A parsed SHP-TS file; frames are decoded on demand.
#[derive(Clone, Debug)]
pub struct Shp<'a> {
    /// Canvas width.
    pub width: u16,
    /// Canvas height.
    pub height: u16,
    /// Frame headers.
    pub frames: Vec<ShpFrame>,
    data: &'a [u8],
}

impl<'a> Shp<'a> {
    /// Parses the headers. Pixel data is checked when a frame is decoded.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let mut r = Reader::new(data);
        if r.u16()? != 0 {
            return Err(Error::Invalid("SHP-TS header does not start with zero"));
        }
        let width = r.u16()?;
        let height = r.u16()?;
        let count = usize::from(r.u16()?);
        if r.remaining() < count * FRAME_HEADER_LEN {
            return Err(Error::Truncated {
                needed: (HEADER_LEN + count * FRAME_HEADER_LEN) as u64,
            });
        }
        let mut frames = Vec::with_capacity(count);
        for _ in 0..count {
            let f = ShpFrame {
                x: r.u16()?,
                y: r.u16()?,
                width: r.u16()?,
                height: r.u16()?,
                compression: r.u8()?,
                compression_extra: r.array()?,
                color: r.u32()?,
                reserved: r.u32()?,
                offset: r.u32()?,
            };
            if !f.is_empty() && f.compression > 3 {
                return Err(Error::Unsupported("SHP-TS compression above 3"));
            }
            frames.push(f);
        }
        Ok(Self {
            width,
            height,
            frames,
            data,
        })
    }

    /// Decodes frame `i` into an image of the frame's own rectangle
    /// (`width × height`); empty frames give a 0 × 0 image.
    pub fn decode_frame(&self, i: usize) -> Result<IndexedImage> {
        self.decode_frame_stats(i).map(|(img, _)| img)
    }

    /// Like [`Self::decode_frame`], also reporting how lenient the decoder
    /// had to be.
    pub fn decode_frame_stats(&self, i: usize) -> Result<(IndexedImage, FrameStats)> {
        let f = self
            .frames
            .get(i)
            .ok_or(Error::Invalid("SHP frame index out of range"))?;
        let mut stats = FrameStats::default();
        let img = decode_frame(self.data, f, &mut stats)?;
        Ok((img, stats))
    }

    /// Decodes frame `i` placed on the canvas (pixels outside it clipped).
    pub fn decode_on_canvas(&self, i: usize) -> Result<IndexedImage> {
        let (cw, ch) = (usize::from(self.width), usize::from(self.height));
        // In u64: 65535² overflows a 32-bit usize (wasm32).
        if u64::from(self.width) * u64::from(self.height) > MAX_IMAGE_PIXELS as u64 {
            return Err(Error::TooLarge("SHP canvas"));
        }
        let mut canvas = vec![0u8; cw * ch];
        let f = self
            .frames
            .get(i)
            .ok_or(Error::Invalid("SHP frame index out of range"))?;
        let img = decode_frame(self.data, f, &mut FrameStats::default())?;
        let (fx, fy) = (usize::from(f.x), usize::from(f.y));
        let fw = img.width() as usize;
        for (row, src) in img.pixels().chunks_exact(fw.max(1)).enumerate() {
            let y = fy + row;
            if y >= ch || fx >= cw {
                continue;
            }
            let n = fw.min(cw - fx);
            canvas[y * cw + fx..y * cw + fx + n].copy_from_slice(&src[..n]);
        }
        IndexedImage::new(u32::from(self.width), u32::from(self.height), canvas)
            .map_err(|_| Error::Invalid("SHP canvas size"))
    }
}

/// Leniency counters from decoding one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// Rows that ended before the frame width (padded with index 0).
    pub short_rows: u32,
    /// Zero runs cut at the row end.
    pub clamped_runs: u32,
    /// Of those, runs that were not the row's last command or reached more
    /// than one pixel past the end.
    pub clamped_runs_unusual: u32,
}

fn decode_frame(data: &[u8], f: &ShpFrame, stats: &mut FrameStats) -> Result<IndexedImage> {
    if f.is_empty() {
        return Ok(IndexedImage::empty());
    }
    let (w, h) = (usize::from(f.width), usize::from(f.height));
    // In u64: 65535² overflows a 32-bit usize (wasm32).
    if u64::from(f.width) * u64::from(f.height) > MAX_IMAGE_PIXELS as u64 {
        return Err(Error::TooLarge("SHP frame"));
    }
    let start = usize::try_from(f.offset).map_err(|_| Error::Invalid("SHP offset"))?;
    let mut r = Reader::at(data, start);
    let mut pixels = Vec::with_capacity(w * h);
    match f.compression {
        0 | 1 => pixels.extend_from_slice(r.bytes(w * h)?),
        2 | 3 => {
            for _ in 0..h {
                let len = usize::from(r.u16()?)
                    .checked_sub(2)
                    .ok_or(Error::Invalid("SHP row length below 2"))?;
                let row = r.bytes(len)?;
                let before = pixels.len();
                if f.compression == 2 {
                    if row.len() > w {
                        return Err(Error::Invalid("SHP row longer than the frame"));
                    }
                    pixels.extend_from_slice(row);
                } else {
                    let (cut, unusual) = decode_zero_runs(row, w, &mut pixels)?;
                    stats.clamped_runs += cut;
                    stats.clamped_runs_unusual += unusual;
                }
                // Short rows end in transparent pixels.
                if pixels.len() < before + w {
                    stats.short_rows += 1;
                }
                pixels.resize(before + w, 0);
            }
        }
        _ => return Err(Error::Unsupported("SHP-TS compression above 3")),
    }
    IndexedImage::new(u32::from(f.width), u32::from(f.height), pixels)
        .map_err(|_| Error::Invalid("SHP frame size"))
}

/// Appends one zero-run encoded row of at most `width` pixels. Zero runs
/// that pass the row end are cut at the row end (as XCC's decoder does);
/// opaque pixels past it are an error. Returns the number of cut runs and
/// how many of them were unusual (not last, or more than one past the end).
fn decode_zero_runs(row: &[u8], width: usize, out: &mut Vec<u8>) -> Result<(u32, u32)> {
    let (mut clamped, mut unusual) = (0, 0);
    let mut x = 0usize;
    let mut i = 0usize;
    while let Some(&v) = row.get(i) {
        i += 1;
        if v != 0 {
            if x >= width {
                return Err(Error::Invalid("SHP row longer than the frame"));
            }
            out.push(v);
            x += 1;
        } else {
            let n = usize::from(*row.get(i).ok_or(Error::Invalid("SHP zero run cut off"))?);
            i += 1;
            if n > width - x {
                clamped += 1;
                if n > width - x + 1 || i < row.len() {
                    unusual += 1;
                }
            }
            let n = n.min(width - x);
            out.extend(std::iter::repeat_n(0, n));
            x += n;
        }
    }
    Ok((clamped, unusual))
}

/// Encodes one row with zero runs (runs of at most 255).
fn encode_zero_runs(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < row.len() {
        if row[i] == 0 {
            let run = row[i..].iter().take(255).take_while(|&&b| b == 0).count();
            out.extend_from_slice(&[0, run as u8]);
            i += run;
        } else {
            out.push(row[i]);
            i += 1;
        }
    }
}

/// One frame for [`ShpWriter`].
#[derive(Clone, Debug)]
pub struct WriteFrame {
    /// Placement on the canvas.
    pub x: u16,
    /// Placement on the canvas.
    pub y: u16,
    /// Pixels; a 0 × 0 image writes an empty frame.
    pub image: IndexedImage,
    /// Compression (1, 2 or 3).
    pub compression: u8,
}

/// Writes synthetic SHP-TS files.
#[derive(Clone, Debug)]
pub struct ShpWriter {
    /// Canvas width.
    pub width: u16,
    /// Canvas height.
    pub height: u16,
    /// Frames in order.
    pub frames: Vec<WriteFrame>,
}

// A short section of the middle row often distinguishes sprites even when
// the borders are transparent. Borrow it and the full payload from the writer.
type FrameSample<'a> = (u16, u16, u8, &'a [u8]);

fn frame_sample(pixels: &[u8], w: u16, h: u16, compression: u8) -> FrameSample<'_> {
    let width = usize::from(w);
    let len = width.min(64);
    let start = usize::from(h / 2) * width + (width - len) / 2;
    (w, h, compression, &pixels[start..start + len])
}

// Keep the first payload inline. If distinct frames share a sample, a tree
// limits full-pixel comparisons to logarithmically many per lookup.
enum Bucket<'a> {
    One(&'a [u8], u32),
    Many {
        pivot: usize,
        frames: BTreeMap<(&'a [u8], &'a [u8]), u32>,
    },
}

// Start comparisons near a known difference. A small moving detail near the
// bottom of a sprite can otherwise force every tree comparison to scan a long
// transparent prefix. Both halves remain part of the key, in full.
fn payload_key(pixels: &[u8], pivot: usize) -> (&[u8], &[u8]) {
    let (head, tail) = pixels.split_at(pivot);
    (tail, head)
}

fn frame_offset<'a>(
    seen: &mut HashMap<FrameSample<'a>, Bucket<'a>>,
    sample: FrameSample<'a>,
    pixels: &'a [u8],
    start: u32,
) -> u32 {
    let bucket = match seen.entry(sample) {
        Entry::Vacant(slot) => {
            slot.insert(Bucket::One(pixels, start));
            return start;
        }
        Entry::Occupied(slot) => slot.into_mut(),
    };
    match bucket {
        Bucket::One(first, offset) => {
            // Compare in blocks so nearby variations start in the same block.
            const BLOCK: usize = 1024;
            let Some(i) = first
                .chunks(BLOCK)
                .zip(pixels.chunks(BLOCK))
                .position(|(a, b)| a != b)
            else {
                return *offset;
            };
            let pivot = i * BLOCK;
            *bucket = Bucket::Many {
                pivot,
                frames: BTreeMap::from([
                    (payload_key(first, pivot), *offset),
                    (payload_key(pixels, pivot), start),
                ]),
            };
            start
        }
        Bucket::Many { pivot, frames } => {
            *frames.entry(payload_key(pixels, *pivot)).or_insert(start)
        }
    }
}

fn encode_frame(f: &WriteFrame, out: &mut Vec<u8>, enc: &mut Vec<u8>) {
    let (w, h) = (f.image.width() as usize, f.image.height() as usize);
    match f.compression {
        2 => {
            let row_len = len_u16(w + 2);
            out.reserve(h * (w + 2));
            for row in f.image.pixels().chunks_exact(w) {
                out.put_u16(row_len);
                out.extend_from_slice(row);
            }
        }
        3 => {
            for row in f.image.pixels().chunks_exact(w) {
                enc.clear();
                encode_zero_runs(row, enc);
                out.put_u16(len_u16(enc.len() + 2));
                out.extend_from_slice(enc);
            }
        }
        _ => out.extend_from_slice(f.image.pixels()),
    }
}

impl ShpWriter {
    /// Serialises the file, deduplicating identical frame payloads (same
    /// dimensions, compression mode, and pixels) by sharing their data offset
    /// across matching frame headers.
    ///
    /// # Panics
    /// Writer inputs are our own; panics if any format or buffer limit is
    /// exceeded:
    /// - `self.frames.len()` exceeds `u16::MAX` (65,535 frames);
    /// - any frame's width or height exceeds `u16::MAX` (65,535 pixels);
    /// - any compression-2 row (`width + 2` bytes) or compression-3 encoded
    ///   row (`encoded_len + 2` bytes) exceeds `u16::MAX` (65,535 bytes;
    ///   compression 2 requires `width <= 65_533`, while compression 3 encodes
    ///   each isolated transparent `0` pixel as two bytes `[0, 1]` and can
    ///   exceed `u16::MAX` from `43_689` alternating pixels);
    /// - the total serialised file size exceeds `u32::MAX` (4 GiB − 1 bytes)
    ///   or `isize::MAX` (the contiguous `Vec<u8>` limit on 32-bit targets
    ///   such as `wasm32`).
    pub fn write(&self) -> Vec<u8> {
        self.write_inner().0
    }

    fn write_inner(&self) -> (Vec<u8>, usize, usize) {
        let frame_count = len_u16(self.frames.len());
        let data_start = HEADER_LEN + self.frames.len() * FRAME_HEADER_LEN;
        let mut out = vec![0u8; data_start];
        let mut file_hdr = [0u8; HEADER_LEN];
        file_hdr[2..4].copy_from_slice(&self.width.to_le_bytes());
        file_hdr[4..6].copy_from_slice(&self.height.to_le_bytes());
        file_hdr[6..8].copy_from_slice(&frame_count.to_le_bytes());
        out[..HEADER_LEN].copy_from_slice(&file_hdr);

        let mut enc = Vec::new();
        let mut encoded_frames = 0usize;
        // Look up payloads in frame order, never iterating the map. Only a
        // new payload can point at the current end of the output.
        let mut seen = HashMap::new();
        for (i, f) in self.frames.iter().enumerate() {
            let (w, h) = (f.image.width() as usize, f.image.height() as usize);
            let empty = w == 0 || h == 0;
            let (w_u16, h_u16) = (len_u16(w), len_u16(h));
            let offset = if empty {
                0
            } else {
                let start = len_u32(out.len());
                let offset = if self.frames.len() > 1 {
                    let pixels = f.image.pixels();
                    let sample = frame_sample(pixels, w_u16, h_u16, f.compression);
                    frame_offset(&mut seen, sample, pixels, start)
                } else {
                    start
                };
                if offset == start {
                    encode_frame(f, &mut out, &mut enc);
                    encoded_frames += 1;
                }
                offset
            };
            let mut hdr = [0u8; FRAME_HEADER_LEN];
            hdr[0..2].copy_from_slice(&f.x.to_le_bytes());
            hdr[2..4].copy_from_slice(&f.y.to_le_bytes());
            hdr[4..6].copy_from_slice(&w_u16.to_le_bytes());
            hdr[6..8].copy_from_slice(&h_u16.to_le_bytes());
            hdr[8] = f.compression;
            hdr[20..24].copy_from_slice(&offset.to_le_bytes());
            let hdr_start = HEADER_LEN + i * FRAME_HEADER_LEN;
            out[hdr_start..hdr_start + FRAME_HEADER_LEN].copy_from_slice(&hdr);
        }
        let _ = len_u32(out.len());
        let pre_shrink_capacity = out.capacity();
        out.shrink_to_fit();
        (out, encoded_frames, pre_shrink_capacity)
    }
}

/// Whether a file of `len` bytes starting with `prefix` looks like an
/// SHP-TS file (a permissive check for classification; [`Shp::parse`] is
/// the strict one).
pub fn looks_like_shp(prefix: &[u8], len: u64) -> bool {
    let mut r = Reader::new(prefix);
    match (r.u16(), r.u16(), r.u16(), r.u16()) {
        (Ok(0), Ok(w), Ok(h), Ok(n)) => {
            w > 0
                && h > 0
                && n > 0
                && len >= (HEADER_LEN + usize::from(n) * FRAME_HEADER_LEN) as u64
        }
        _ => false,
    }
}

/// A synthetic sprite: a few frames of invented shapes, one per
/// compression mode, plus an empty frame.
struct SyntheticShp {
    seed: u64,
}

impl SyntheticShp {
    fn writer(&self) -> ShpWriter {
        let mut rng = crate::synth::SynthRng::new(self.seed);
        let mut frames = Vec::new();
        for (i, compression) in [1u8, 2, 3, 3].into_iter().enumerate() {
            let w = 8 + (rng.next_u64() % 24) as u32;
            let h = 6 + (rng.next_u64() % 20) as u32;
            // A disc with a ring, transparent outside: exercises zero runs.
            let mut pixels = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = (2 * x as i64 - w as i64 + 1, 2 * y as i64 - h as i64 + 1);
                    let d = (dx * dx + dy * dy) as u64;
                    let r2 = u64::from(w.min(h)).pow(2);
                    pixels.push(if d > r2 {
                        0
                    } else {
                        ((d * 15 / r2.max(1)) as u8) + 16 * (i as u8 + 1)
                    });
                }
            }
            frames.push(WriteFrame {
                x: (rng.next_u64() % 8) as u16,
                y: (rng.next_u64() % 8) as u16,
                image: IndexedImage::new(w, h, pixels).unwrap_or_else(|_| IndexedImage::empty()),
                compression,
            });
        }
        frames.push(WriteFrame {
            x: 0,
            y: 0,
            image: IndexedImage::empty(),
            compression: 0,
        });
        ShpWriter {
            width: 40,
            height: 34,
            frames,
        }
    }
}

impl FixtureWriter for SyntheticShp {
    fn format(&self) -> &'static str {
        "shp"
    }
    fn name(&self) -> String {
        format!("discs-seed{}", self.seed)
    }
    fn extension(&self) -> &'static str {
        "shp"
    }
    fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.writer().write());
    }
}

/// Fixture writers for this module.
pub fn fixture_writers() -> Vec<Box<dyn FixtureWriter>> {
    vec![
        Box::new(SyntheticShp { seed: 1 }),
        Box::new(SyntheticShp { seed: 2 }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::fnv1a64;

    #[test]
    fn writer_output_parses_back() {
        let w = SyntheticShp { seed: 5 }.writer();
        let bytes = w.write();
        assert!(looks_like_shp(&bytes[..16], bytes.len() as u64));
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.frames.len(), w.frames.len());
        for (i, f) in w.frames.iter().enumerate() {
            assert_eq!(shp.decode_frame(i).unwrap(), f.image, "frame {i}");
            assert_eq!(shp.frames[i].compression, f.compression);
        }
        assert!(shp.frames.last().unwrap().is_empty());
        let canvas = shp.decode_on_canvas(0).unwrap();
        let f = &shp.frames[0];
        let src = shp.decode_frame(0).unwrap();
        assert_eq!(canvas.get(u32::from(f.x), u32::from(f.y)), src.get(0, 0));
    }

    #[test]
    fn zero_runs_decode_by_hand() {
        // Row of width 6: pixel 5, a run of two zeros, pixel 7, then a run
        // of 9 zeros that is cut at the row end (two remain).
        let mut out = Vec::new();
        assert_eq!(
            decode_zero_runs(&[5, 0, 2, 7, 0, 9], 6, &mut out),
            Ok((1, 1))
        );
        assert_eq!(out, [5, 0, 0, 7, 0, 0]);
        // Final run one past the end: the usual case in real files.
        let mut out = Vec::new();
        assert_eq!(decode_zero_runs(&[5, 0, 6], 6, &mut out), Ok((1, 0)));
        assert_eq!(out, [5, 0, 0, 0, 0, 0]);
        assert!(decode_zero_runs(&[1, 2, 3], 2, &mut Vec::new()).is_err());
        assert!(decode_zero_runs(&[1, 0], 4, &mut Vec::new()).is_err());
    }

    #[test]
    fn truncation_never_panics() {
        let bytes = SyntheticShp { seed: 9 }.writer().write();
        for cut in 0..bytes.len() {
            if let Ok(shp) = Shp::parse(&bytes[..cut]) {
                for i in 0..shp.frames.len() {
                    let _ = shp.decode_frame(i);
                    let _ = shp.decode_on_canvas(i);
                }
            }
        }
    }

    #[test]
    fn rejects_bad_headers() {
        assert!(Shp::parse(&[1, 0, 0, 0, 0, 0, 0, 0]).is_err());
        let mut bytes = SyntheticShp { seed: 3 }.writer().write();
        bytes[HEADER_LEN + 8] = 9; // first frame's compression
        assert!(Shp::parse(&bytes).is_err());
    }

    #[test]
    fn writer_deduplicates_identical_frame_payloads() {
        let img_a = IndexedImage::new(
            6,
            4,
            vec![
                0, 1, 2, 0, 0, 3, //
                4, 0, 0, 0, 5, 0, //
                0, 0, 6, 7, 0, 0, //
                8, 9, 0, 0, 0, 1,
            ],
        )
        .unwrap();
        let img_b = IndexedImage::new(
            6,
            4,
            vec![
                0, 0, 9, 8, 0, 0, //
                7, 6, 0, 0, 5, 4, //
                0, 3, 2, 1, 0, 0, //
                0, 0, 0, 0, 2, 2,
            ],
        )
        .unwrap();
        let writer = ShpWriter {
            width: 16,
            height: 16,
            frames: vec![
                WriteFrame {
                    x: 1,
                    y: 2,
                    image: img_a.clone(),
                    compression: 3,
                },
                WriteFrame {
                    x: 3,
                    y: 4,
                    image: img_b.clone(),
                    compression: 3,
                },
                // Duplicate payload of frame 0 at a different canvas offset.
                WriteFrame {
                    x: 5,
                    y: 6,
                    image: img_a.clone(),
                    compression: 3,
                },
                // Empty frame stays at offset 0.
                WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::empty(),
                    compression: 0,
                },
                // Same pixels under a different compression mode must not alias frame 0.
                WriteFrame {
                    x: 1,
                    y: 2,
                    image: img_a.clone(),
                    compression: 1,
                },
                // Duplicate of compression-1 frame shares its offset.
                WriteFrame {
                    x: 2,
                    y: 3,
                    image: img_a.clone(),
                    compression: 1,
                },
            ],
        };
        let bytes = writer.write();
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.frames[0].offset, shp.frames[2].offset);
        assert_ne!(shp.frames[0].offset, shp.frames[1].offset);
        assert_eq!(shp.frames[3].offset, 0);
        assert_ne!(shp.frames[0].offset, shp.frames[4].offset);
        assert_eq!(shp.frames[4].offset, shp.frames[5].offset);
        for (i, f) in writer.frames.iter().enumerate() {
            assert_eq!(shp.decode_frame(i).unwrap(), f.image, "frame {i}");
        }
        // Distinct placements decode onto their own canvas coordinates.
        let c0 = shp.decode_on_canvas(0).unwrap();
        let c2 = shp.decode_on_canvas(2).unwrap();
        assert_eq!(c0.get(2, 2), Some(1));
        assert_eq!(c2.get(6, 6), Some(1));
        assert_eq!(c2.get(2, 2), Some(0));
    }

    #[test]
    fn writer_resolves_identical_samples_and_reuses_all_offsets() {
        // A single pixel moves by eight bytes near the end. After the first
        // 64 frames repeat those suffixes with a change near the beginning.
        // Repeat frame zero both before and after the first collision.
        let frame = |value: u8| {
            let mut pixels = vec![0; 127 * 127];
            let last = pixels.len() - 1;
            pixels[0] = 4;
            pixels[1] = value / 64;
            pixels[last] = 4;
            pixels[last - 8 * (usize::from(value % 64) + 1)] = 7;
            WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(127, 127, pixels).unwrap(),
                compression: 3,
            }
        };
        let frames: Vec<_> = std::iter::once(0)
            .chain(0..=127)
            .chain((0..=127).rev())
            .map(frame)
            .collect();
        let sample = frame_sample(frames[0].image.pixels(), 127, 127, 3);
        assert!(
            frames
                .iter()
                .all(|f| frame_sample(f.image.pixels(), 127, 127, 3) == sample)
        );
        let writer = ShpWriter {
            width: 127,
            height: 127,
            frames,
        };
        let (bytes, encoded, _) = writer.write_inner();
        assert_eq!(encoded, 128);
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.frames[0].offset, shp.frames[1].offset);
        for (a, b) in shp.frames[1..129]
            .iter()
            .zip(shp.frames[129..].iter().rev())
        {
            assert_eq!(a.offset, b.offset);
        }
        for (i, frame) in writer.frames.iter().enumerate() {
            assert_eq!(shp.decode_frame(i).unwrap(), frame.image, "frame {i}");
        }
    }

    #[test]
    fn writer_deduplicates_across_all_compressions_and_empty_frames() {
        let pixels_a = vec![
            0, 1, 2, 0, //
            3, 0, 0, 4,
        ];
        let pixels_b = vec![
            5, 0, 0, 6, //
            0, 7, 8, 0,
        ];
        let img_4x2_a = IndexedImage::new(4, 2, pixels_a.clone()).unwrap();
        let img_4x2_b = IndexedImage::new(4, 2, pixels_b).unwrap();
        // Same raw byte stream as img_4x2_a, different shape (2x4).
        let img_2x4_a = IndexedImage::new(2, 4, pixels_a).unwrap();

        // Zero-frame writer.
        let empty_bytes = ShpWriter {
            width: 8,
            height: 8,
            frames: Vec::new(),
        }
        .write();
        assert_eq!(empty_bytes.len(), HEADER_LEN);
        assert_eq!(Shp::parse(&empty_bytes).unwrap().frames.len(), 0);

        // Single-frame writer (non-dedup path).
        let single_writer = ShpWriter {
            width: 8,
            height: 8,
            frames: vec![WriteFrame {
                x: 2,
                y: 1,
                image: img_4x2_a.clone(),
                compression: 2,
            }],
        };
        let single_bytes = single_writer.write();
        let single_shp = Shp::parse(&single_bytes).unwrap();
        assert_eq!(single_shp.frames.len(), 1);
        assert_eq!(
            single_shp.frames[0].offset as usize,
            HEADER_LEN + FRAME_HEADER_LEN
        );
        assert_eq!(single_shp.decode_frame(0).unwrap(), img_4x2_a);

        // Multi-frame writer covering compressions 0, 1, 2, 3, distinct + duplicate
        // payloads, same-byte different-dimension frames, empty frames, and a
        // trailing duplicate to verify nothing is appended at the tail of `out`.
        let frame = |x, y, image, compression| WriteFrame {
            x,
            y,
            image,
            compression,
        };
        let frames = vec![
            frame(0, 0, img_4x2_a.clone(), 0),     // 0: c0 A (8 bytes)
            frame(1, 0, img_4x2_b.clone(), 0),     // 1: c0 B (8 bytes)
            frame(2, 0, img_4x2_a.clone(), 0),     // 2: dup of 0
            frame(0, 1, img_2x4_a.clone(), 0),     // 3: c0 2x4 A (8 bytes)
            frame(0, 2, img_4x2_a.clone(), 1),     // 4: c1 A (8 bytes)
            frame(1, 2, img_4x2_a.clone(), 1),     // 5: dup of 4
            frame(0, 3, img_4x2_a.clone(), 2),     // 6: c2 A (12 bytes)
            frame(1, 3, img_4x2_b.clone(), 2),     // 7: c2 B (12 bytes)
            frame(2, 3, img_4x2_a.clone(), 2),     // 8: dup of 6
            frame(0, 4, img_4x2_a.clone(), 3),     // 9: c3 A (14 bytes)
            frame(1, 4, img_4x2_b.clone(), 3),     // 10: c3 B (14 bytes)
            frame(2, 4, img_4x2_a.clone(), 3),     // 11: dup of 9
            frame(0, 0, IndexedImage::empty(), 0), // 12: empty
            frame(0, 0, IndexedImage::new(4, 0, Vec::new()).unwrap(), 3), // 13: zero height
            frame(0, 0, IndexedImage::new(0, 4, Vec::new()).unwrap(), 2), // 14: zero width
            frame(3, 4, img_4x2_b.clone(), 3),     // 15: trailing dup of 10
        ];
        let writer = ShpWriter {
            width: 16,
            height: 16,
            frames,
        };
        let bytes = writer.write();
        assert_eq!(
            bytes.len(),
            HEADER_LEN + writer.frames.len() * FRAME_HEADER_LEN + 84
        );
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.frames.len(), writer.frames.len());

        // Duplicates share offsets within each compression mode.
        assert_eq!(shp.frames[0].offset, shp.frames[2].offset);
        assert_eq!(shp.frames[4].offset, shp.frames[5].offset);
        assert_eq!(shp.frames[6].offset, shp.frames[8].offset);
        assert_eq!(shp.frames[9].offset, shp.frames[11].offset);
        assert_eq!(shp.frames[10].offset, shp.frames[15].offset);

        // Distinct payloads, shapes, and compression modes keep distinct offsets.
        let unique_offsets = [
            shp.frames[0].offset,
            shp.frames[1].offset,
            shp.frames[3].offset,
            shp.frames[4].offset,
            shp.frames[6].offset,
            shp.frames[7].offset,
            shp.frames[9].offset,
            shp.frames[10].offset,
        ];
        for (i, &a) in unique_offsets.iter().enumerate() {
            assert_ne!(a, 0, "unique offset {i} must be non-zero");
            for &b in &unique_offsets[i + 1..] {
                assert_ne!(a, b);
            }
        }

        // Empty frames keep offset 0.
        assert_eq!(shp.frames[12].offset, 0);
        assert_eq!(shp.frames[13].offset, 0);
        assert_eq!(shp.frames[14].offset, 0);

        // Every frame round-trips cleanly.
        for (i, f) in writer.frames.iter().enumerate() {
            let expected = if f.image.width() == 0 || f.image.height() == 0 {
                IndexedImage::empty()
            } else {
                f.image.clone()
            };
            assert_eq!(shp.decode_frame(i).unwrap(), expected, "frame {i}");
            assert_eq!(shp.frames[i].compression, f.compression, "frame {i}");
        }
    }

    #[test]
    fn writer_compacts_capacity_and_avoids_growth_for_duplicates() {
        // Compare one opaque 1024x1024 compression-3 frame against eight
        // identical copies placed at distinct coordinates. Inspecting the
        // pre-shrink capacity and encoded-frame count via `write_inner()`
        // proves duplicate frames are never encoded and never temporarily grow
        // `out` even before `shrink_to_fit()`.
        const DUPLICATES: usize = 8;
        let single_payload_len = 1024 * (1024 + 2);
        let pixels: Vec<u8> = (0..(1024 * 1024)).map(|i| ((i % 255) + 1) as u8).collect();
        let img = IndexedImage::new(1024, 1024, pixels).unwrap();

        let (single_bytes, single_encoded, single_pre_shrink_capacity) = ShpWriter {
            width: 1024,
            height: 1024,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img.clone(),
                compression: 3,
            }],
        }
        .write_inner();
        assert_eq!(single_encoded, 1);
        assert_eq!(
            single_bytes.len(),
            HEADER_LEN + FRAME_HEADER_LEN + single_payload_len
        );
        assert!(single_pre_shrink_capacity <= single_bytes.len().next_power_of_two());
        assert!(single_pre_shrink_capacity < 2 * single_bytes.len());
        assert!(single_bytes.capacity() <= single_pre_shrink_capacity);
        let single_shp = Shp::parse(&single_bytes).unwrap();
        assert_eq!(single_shp.decode_frame(0).unwrap(), img);

        let dup_frames: Vec<WriteFrame> = (0..DUPLICATES)
            .map(|i| WriteFrame {
                x: (i * 4) as u16,
                y: (i * 8) as u16,
                image: img.clone(),
                compression: 3,
            })
            .collect();
        let (dup_bytes, dup_encoded, pre_shrink_capacity) = ShpWriter {
            width: 1024,
            height: 1024,
            frames: dup_frames,
        }
        .write_inner();
        assert_eq!(dup_encoded, 1);
        assert_eq!(
            dup_bytes.len(),
            single_bytes.len() + (DUPLICATES - 1) * FRAME_HEADER_LEN
        );
        assert!(dup_bytes.len() < 1_100_000);
        // Check capacity BEFORE `shrink_to_fit()`: even under a strict
        // power-of-two growth factor, capacity stays at most
        // `len.next_power_of_two()` (2,097,152) and strictly below
        // `2 * single_payload_len` (2,101,248), proving `out` never
        // temporarily grew to hold duplicate payloads.
        assert!(pre_shrink_capacity <= dup_bytes.len().next_power_of_two());
        assert!(pre_shrink_capacity < 2 * single_payload_len);
        assert!(dup_bytes.capacity() <= pre_shrink_capacity);
        let shp = Shp::parse(&dup_bytes).unwrap();
        assert_eq!(shp.frames.len(), DUPLICATES);
        let expected_offset = (HEADER_LEN + DUPLICATES * FRAME_HEADER_LEN) as u32;
        for i in 0..DUPLICATES {
            assert_eq!(shp.frames[i].offset, expected_offset, "frame {i} offset");
            assert_eq!(shp.decode_frame(i).unwrap(), img, "frame {i}");
        }

        // Mixed 3 distinct + 2 duplicate frames: only the 3 unique frames are encoded.
        let img_a = IndexedImage::new(8, 4, vec![1u8; 32]).unwrap();
        let img_b = IndexedImage::new(8, 4, vec![2u8; 32]).unwrap();
        let img_c = IndexedImage::new(8, 4, vec![3u8; 32]).unwrap();
        let mixed_writer = ShpWriter {
            width: 16,
            height: 16,
            frames: vec![
                WriteFrame {
                    x: 0,
                    y: 0,
                    image: img_a.clone(),
                    compression: 3,
                },
                WriteFrame {
                    x: 1,
                    y: 0,
                    image: img_b.clone(),
                    compression: 3,
                },
                WriteFrame {
                    x: 2,
                    y: 0,
                    image: img_a.clone(),
                    compression: 3,
                },
                WriteFrame {
                    x: 3,
                    y: 0,
                    image: img_c.clone(),
                    compression: 3,
                },
                WriteFrame {
                    x: 4,
                    y: 0,
                    image: img_b.clone(),
                    compression: 3,
                },
            ],
        };
        let (mixed_bytes, mixed_encoded, _) = mixed_writer.write_inner();
        assert_eq!(mixed_encoded, 3);
        let mixed_shp = Shp::parse(&mixed_bytes).unwrap();
        assert_eq!(mixed_shp.frames[0].offset, mixed_shp.frames[2].offset);
        assert_eq!(mixed_shp.frames[1].offset, mixed_shp.frames[4].offset);
        assert_ne!(mixed_shp.frames[0].offset, mixed_shp.frames[1].offset);
        assert_ne!(mixed_shp.frames[0].offset, mixed_shp.frames[3].offset);
        assert_ne!(mixed_shp.frames[1].offset, mixed_shp.frames[3].offset);
        for (i, f) in mixed_writer.frames.iter().enumerate() {
            assert_eq!(
                mixed_shp.decode_frame(i).unwrap(),
                f.image,
                "mixed frame {i}"
            );
        }
    }

    #[test]
    fn writer_compression2_row_length_boundary_round_trips() {
        // Compression 2 prefixes each row with `u16(width + 2)`, so 65,533 is
        // the exact maximum width (`65_533 + 2 == u16::MAX`).
        let width = usize::from(u16::MAX) - 2;
        let pixels: Vec<u8> = (0..width).map(|i| (i % 256) as u8).collect();
        let img = IndexedImage::new(width as u32, 1, pixels).unwrap();
        let bytes = ShpWriter {
            width: u16::MAX,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img.clone(),
                compression: 2,
            }],
        }
        .write();
        assert_eq!(
            bytes.len(),
            HEADER_LEN + FRAME_HEADER_LEN + usize::from(u16::MAX)
        );
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.decode_frame(0).unwrap(), img);
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_compression2_row_length_overflow_panics() {
        // 65,534 + 2 == 65,536 exceeds `u16::MAX`.
        let width = usize::from(u16::MAX) - 1;
        let img = IndexedImage::new(width as u32, 1, vec![1u8; width]).unwrap();
        let _ = ShpWriter {
            width: u16::MAX,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img,
                compression: 2,
            }],
        }
        .write();
    }

    #[test]
    fn writer_compression3_row_length_boundary_round_trips() {
        // Alternating `[1, 0, 1, 0, ..., 1]` of width 43,689 contains 21,845
        // opaque bytes (1 byte each) and 21,844 isolated transparent pixels
        // (`[0, 1]`, 2 bytes each): encoded_len = 65,533, row_len = 65,535
        // (`u16::MAX`).
        let width = 43_689usize;
        let pixels: Vec<u8> = (0..width).map(|i| u8::from(i.is_multiple_of(2))).collect();
        let img = IndexedImage::new(width as u32, 1, pixels).unwrap();
        let bytes = ShpWriter {
            width: width as u16,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img.clone(),
                compression: 3,
            }],
        }
        .write();
        assert_eq!(
            bytes.len(),
            HEADER_LEN + FRAME_HEADER_LEN + usize::from(u16::MAX)
        );
        let shp = Shp::parse(&bytes).unwrap();
        assert_eq!(shp.decode_frame(0).unwrap(), img);
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_compression3_row_length_overflow_at_43689_panics() {
        // Alternating `[0, 1, 0, 1, ..., 0]` of width 43,689 contains 21,845
        // isolated zeros (43,690 bytes) and 21,844 ones (21,844 bytes):
        // encoded_len = 65,534, row_len = 65,536 (`u16::MAX + 1`).
        let width = 43_689usize;
        let pixels: Vec<u8> = (0..width).map(|i| u8::from(!i.is_multiple_of(2))).collect();
        let img = IndexedImage::new(width as u32, 1, pixels).unwrap();
        let _ = ShpWriter {
            width: width as u16,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img,
                compression: 3,
            }],
        }
        .write();
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_compression3_row_length_overflow_at_43690_panics() {
        // Alternating `[0, 1, 0, 1, ...]` of width 43,690 encodes to 65,535
        // bytes, so `encoded_len + 2 == 65,537` exceeds `u16::MAX`.
        let width = 43_690usize;
        let pixels: Vec<u8> = (0..width).map(|i| u8::from(!i.is_multiple_of(2))).collect();
        let img = IndexedImage::new(width as u32, 1, pixels).unwrap();
        let _ = ShpWriter {
            width: width as u16,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img,
                compression: 3,
            }],
        }
        .write();
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_frame_count_overflow_panics() {
        let frames = vec![
            WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::empty(),
                compression: 0,
            };
            usize::from(u16::MAX) + 1
        ];
        let _ = ShpWriter {
            width: 1,
            height: 1,
            frames,
        }
        .write();
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_frame_width_overflow_panics() {
        let width = u32::from(u16::MAX) + 1;
        let img = IndexedImage::new(width, 1, vec![1u8; width as usize]).unwrap();
        let _ = ShpWriter {
            width: 1,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img,
                compression: 1,
            }],
        }
        .write();
    }

    #[test]
    #[should_panic(expected = "16-bit size fields")]
    fn writer_frame_height_overflow_panics() {
        let height = u32::from(u16::MAX) + 1;
        let img = IndexedImage::new(1, height, vec![1u8; height as usize]).unwrap();
        let _ = ShpWriter {
            width: 1,
            height: 1,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: img,
                compression: 1,
            }],
        }
        .write();
    }

    #[test]
    fn synthetic_fixtures_match_committed_fingerprints() {
        let expected = [
            ("discs-seed1", 0xa099_7f14_360b_883b_u64, 1235usize),
            ("discs-seed2", 0xcc30_0240_1a8e_217d_u64, 1301usize),
        ];
        let writers = fixture_writers();
        assert_eq!(writers.len(), expected.len());
        for (w, (name, hash, len)) in writers.iter().zip(expected) {
            assert_eq!(w.name(), name);
            let mut bytes = Vec::new();
            w.write(&mut bytes);
            assert_eq!(bytes.len(), len, "{name} length");
            assert_eq!(fnv1a64(&bytes), hash, "{name} fnv1a64");
        }
    }
}
