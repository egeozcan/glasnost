//! VXL voxel models: one or more limbs (sections), each a sparse grid of
//! voxels with a palette index and a normal index.
//!
//! Layout (little-endian):
//!
//! - header (802 bytes): `"Voxel Animation\0"`, `u32 palette count`,
//!   `u32 limb count`, `u32 tailer count`, `u32 body size`, two raw bytes,
//!   a 768-byte RGB palette;
//! - limb headers (28 bytes each): 16-byte name, `u32 number`, two raw
//!   `u32` fields;
//! - body (`body size` bytes);
//! - limb tailers (92 bytes each): span-start table offset, span-end table
//!   offset, span-data offset (`u32`, from the body start), `f32 scale`,
//!   a 3 × 4 `f32` transform, `f32` bounds (min x y z, max x y z),
//!   `u8 size x, y, z`, `u8 normals mode`.
//!
//! Per limb the body holds two tables of `size x × size y` `i32` offsets
//! (start and inclusive end of each column's data, −1 for an empty column;
//! column index `y × size x + x`) and the column data: repeated spans of
//! `u8 skip, u8 count, count × (u8 colour, u8 normal), u8 count`, until the
//! column reaches `size z`.
//!
//! Layout from XCC's `cc_structures.h` and `vxl_file.cpp` and OpenRA's
//! `VxlReader.cs` (GPL-3.0-or-later; XCC Copyright (C) 2000 Olaf van der
//! Spek, OpenRA Copyright (c) The OpenRA Developers and Contributors).
//! Floats are kept as raw bits ([`F32Bits`]).

use crate::bytes::{F32Bits, PutLe, Reader, len_u32, slice};
use crate::error::{Error, Result};
use crate::fixture::FixtureWriter;
use crate::image::{PALETTE_LEN, Palette, Rgb8};
use crate::limits::MAX_VOXEL_CELLS;

/// File magic (16 bytes with the terminating NUL).
pub const MAGIC: &[u8; 16] = b"Voxel Animation\0";
/// Header length including the palette.
pub const HEADER_LEN: usize = 802;
/// Limb header length.
pub const LIMB_HEADER_LEN: usize = 28;
/// Limb tailer length.
pub const LIMB_TAILER_LEN: usize = 92;

/// One voxel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Voxel {
    /// Column position.
    pub x: u8,
    /// Column position.
    pub y: u8,
    /// Height within the column.
    pub z: u8,
    /// Palette index.
    pub color: u8,
    /// Normal index (meaning depends on the limb's normals mode).
    pub normal: u8,
}

/// One limb.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limb {
    /// Name, trimmed at the first NUL.
    pub name: Vec<u8>,
    /// Number field of the header.
    pub number: u32,
    /// Raw header fields after the number.
    pub header_raw: [u32; 2],
    /// Scale.
    pub scale: F32Bits,
    /// 3 × 4 transform, row-major.
    pub transform: [[F32Bits; 4]; 3],
    /// Minimum bounds (x, y, z).
    pub min: [F32Bits; 3],
    /// Maximum bounds (x, y, z).
    pub max: [F32Bits; 3],
    /// Grid size (x, y, z).
    pub size: [u8; 3],
    /// Normals mode, raw.
    pub normals_mode: u8,
    /// Voxels, by column (y, then x) and then height.
    pub voxels: Vec<Voxel>,
    /// Each column's data exactly as stored, by column (y, then x): `None`
    /// for a column the file marks empty, `Some` (possibly holding no voxel)
    /// otherwise. Renderers that must tell those two apart, or read the
    /// runs as stored, use this rather than [`Limb::voxels`].
    pub columns: Vec<Option<Vec<u8>>>,
}

/// A parsed VXL file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vxl {
    /// Palette count field.
    pub palette_count: u32,
    /// Raw bytes after the body size.
    pub header_raw: [u8; 2],
    /// Embedded palette (8-bit components as stored).
    pub palette: Palette,
    /// Limbs.
    pub limbs: Vec<Limb>,
}

impl Vxl {
    /// Parses a VXL file, decoding every limb's voxels.
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::read::<true>(data).map(|(model, _)| model)
    }

    /// Checks the entire model as in [`Self::parse`] and returns its limb
    /// count without allocating limbs, stored columns or voxels.
    pub fn validate_limb_count(data: &[u8]) -> Result<usize> {
        Self::read::<false>(data).map(|(_, count)| count)
    }

    // Both paths make the same checked reads, even on a truncated palette
    // or span. Only a full decode reserves space or materializes the output.
    fn read<const DECODE: bool>(data: &[u8]) -> Result<(Self, usize)> {
        let mut r = Reader::new(data);
        if &r.array::<16>()? != MAGIC {
            return Err(Error::Invalid("VXL magic"));
        }
        let palette_count = r.u32()?;
        let limb_count = r.u32()? as usize;
        let tailer_count = r.u32()? as usize;
        let body_size = r.u32()? as usize;
        let header_raw = r.array()?;
        let mut palette = Palette::default();
        for c in palette.colors.iter_mut().take(PALETTE_LEN) {
            let [red, g, b] = r.array()?;
            *c = Rgb8::new(red, g, b);
        }
        if tailer_count != limb_count {
            return Err(Error::Invalid("VXL limb and tailer counts differ"));
        }
        let body_start = HEADER_LEN
            .checked_add(
                limb_count
                    .checked_mul(LIMB_HEADER_LEN)
                    .ok_or(Error::Invalid("VXL"))?,
            )
            .ok_or(Error::Invalid("VXL limb count"))?;
        let tailers_start = body_start
            .checked_add(body_size)
            .ok_or(Error::Invalid("VXL body size"))?;
        let tailers = slice(
            data,
            tailers_start,
            limb_count.saturating_mul(LIMB_TAILER_LEN),
        )?;
        let body = slice(data, body_start, body_size)?;
        let mut limbs = Vec::with_capacity(if DECODE { limb_count } else { 0 });
        for i in 0..limb_count {
            let mut h = Reader::at(data, HEADER_LEN + i * LIMB_HEADER_LEN);
            let name_raw = h.array::<16>()?;
            let name_len = name_raw.iter().position(|&b| b == 0).unwrap_or(16);
            let number = h.u32()?;
            let header_raw = [h.u32()?, h.u32()?];
            let mut t = Reader::at(tailers, i * LIMB_TAILER_LEN);
            let start_ofs = t.u32()? as usize;
            let end_ofs = t.u32()? as usize;
            let data_ofs = t.u32()? as usize;
            let scale = t.f32_bits()?;
            let mut transform = [[F32Bits::default(); 4]; 3];
            for row in &mut transform {
                for v in row.iter_mut() {
                    *v = t.f32_bits()?;
                }
            }
            let min = [t.f32_bits()?, t.f32_bits()?, t.f32_bits()?];
            let max = [t.f32_bits()?, t.f32_bits()?, t.f32_bits()?];
            let size: [u8; 3] = t.array()?;
            let normals_mode = t.u8()?;
            let (voxels, columns) =
                read_columns::<DECODE>(body, start_ofs, end_ofs, data_ofs, size)?;
            if !DECODE {
                continue;
            }
            limbs.push(Limb {
                name: name_raw[..name_len].to_vec(),
                number,
                header_raw,
                scale,
                transform,
                min,
                max,
                size,
                normals_mode,
                voxels,
                columns,
            });
        }
        Ok((
            Self {
                palette_count,
                header_raw,
                palette,
                limbs,
            },
            limb_count,
        ))
    }
}

/// The column data [`VxlWriter::write`] stores for `voxels` in a grid of `size`
/// (spans as XCC writes them: one voxel per span, and a closing empty span
/// when the column stops short of the top), in column order.
///
/// # Panics
///
/// Panics if any voxel lies outside `size` (`v.x >= size[0]`, `v.y >= size[1]`,
/// or `v.z >= size[2]`) or if two voxels share the same `(x, y, z)` position.
pub fn column_bytes(voxels: &[Voxel], size: [u8; 3]) -> Vec<Option<Vec<u8>>> {
    column_bytes_with(voxels, size, false)
}

/// The column data [`VxlWriter::write_packed`] stores for a limb with a
/// non-zero normals mode in a grid of `size`, coalescing contiguous `z` runs
/// into spans of up to 255 voxels and appending a closing empty span when the
/// column stops short of the top.
///
/// This helper takes no normals mode and always packs multi-voxel runs;
/// [`VxlWriter::write_packed`] keeps single-voxel spans for limbs with
/// `normals_mode == 0`, because mode-0 rendering interprets column bytes at
/// one byte per voxel (S-0105 claim 35).
///
/// # Panics
///
/// Panics if any voxel lies outside `size` (`v.x >= size[0]`, `v.y >= size[1]`,
/// or `v.z >= size[2]`) or if two voxels share the same `(x, y, z)` position.
pub fn column_bytes_packed(voxels: &[Voxel], size: [u8; 3]) -> Vec<Option<Vec<u8>>> {
    column_bytes_with(voxels, size, true)
}

fn column_bytes_with(voxels: &[Voxel], size: [u8; 3], packed: bool) -> Vec<Option<Vec<u8>>> {
    let [sx, sy, sz] = size.map(usize::from);
    let mut columns = Vec::with_capacity(sx * sy);
    let mut sorted_buf = Vec::new();
    for_each_column(voxels, size, &mut sorted_buf, |_col, in_col| {
        if in_col.is_empty() {
            columns.push(None);
        } else {
            let mut out = Vec::new();
            encode_column(in_col, sz, packed, &mut out);
            columns.push(Some(out));
        }
    });
    columns
}

/// Validates every voxel against `size`, sorts by `(y, x, z)` into `sorted_buf`
/// when needed, checks that `z` is strictly ascending within every column, and
/// invokes `f(col, in_col)` for each column in `(y, x)` order.
fn for_each_column(
    voxels: &[Voxel],
    size: [u8; 3],
    sorted_buf: &mut Vec<Voxel>,
    mut f: impl FnMut(usize, &[Voxel]),
) {
    let [sx, sy, sz] = size;
    let mut prev: Option<(u8, u8, u8)> = None;
    let mut is_sorted = true;
    for v in voxels {
        assert!(
            v.x < sx && v.y < sy && v.z < sz,
            "VXL voxel ({}, {}, {}) out of range for size ({sx}, {sy}, {sz})",
            v.x,
            v.y,
            v.z,
        );
        let key = (v.y, v.x, v.z);
        if let Some(p) = prev
            && key < p
        {
            is_sorted = false;
        }
        prev = Some(key);
    }
    let sorted: &[Voxel] = if is_sorted {
        voxels
    } else {
        sorted_buf.clear();
        sorted_buf.extend_from_slice(voxels);
        sorted_buf.sort_unstable_by_key(|v| (v.y, v.x, v.z));
        sorted_buf
    };
    let (sx, sy) = (usize::from(sx), usize::from(sy));
    let mut idx = 0usize;
    for col in 0..sx * sy {
        let (x, y) = ((col % sx) as u8, (col / sx) as u8);
        let start = idx;
        while idx < sorted.len() && (sorted[idx].y, sorted[idx].x) == (y, x) {
            assert!(
                idx == start || sorted[idx].z > sorted[idx - 1].z,
                "VXL duplicate voxel at ({x}, {y}, {})",
                sorted[idx].z,
            );
            idx += 1;
        }
        f(col, &sorted[start..idx]);
    }
    debug_assert_eq!(idx, sorted.len());
}

/// Appends one non-empty column's span bytes (either one voxel per span or
/// coalesced contiguous `z` runs of up to 255 voxels) to `out`.
///
/// Caller must ensure `in_col` has strictly ascending `z < sz`.
fn encode_column(in_col: &[Voxel], sz: usize, packed: bool, out: &mut Vec<u8>) {
    let mut z = 0usize;
    if packed {
        let mut k = 0usize;
        while k < in_col.len() {
            let vz = usize::from(in_col[k].z);
            debug_assert!(vz >= z && vz < sz);
            let skip = (vz - z) as u8;
            let run_start = k;
            let mut cur_z = vz;
            k += 1;
            while k < in_col.len()
                && k - run_start < 255
                && cur_z + 1 < sz
                && usize::from(in_col[k].z) == cur_z + 1
            {
                cur_z += 1;
                k += 1;
            }
            let count = (k - run_start) as u8;
            out.push(skip);
            out.push(count);
            for v in &in_col[run_start..k] {
                out.push(v.color);
                out.push(v.normal);
            }
            out.push(count);
            z = cur_z + 1;
        }
    } else {
        for v in in_col {
            let vz = usize::from(v.z);
            debug_assert!(vz >= z && vz < sz);
            out.extend_from_slice(&[(vz - z) as u8, 1, v.color, v.normal, 1]);
            z = vz + 1;
        }
    }
    if z != sz {
        out.extend_from_slice(&[(sz - z) as u8, 0, 0]);
    }
}

/// Each column's stored data in column order (`None`: marked empty), as
/// [`Limb::columns`] keeps it.
type StoredColumns = Vec<Option<Vec<u8>>>;

/// A limb's voxels, and each column's stored data, from one walk over its
/// column tables (#577).
fn read_columns<const DECODE: bool>(
    body: &[u8],
    start_ofs: usize,
    end_ofs: usize,
    data_ofs: usize,
    size: [u8; 3],
) -> Result<(Vec<Voxel>, StoredColumns)> {
    let [sx, sy, sz] = size.map(usize::from);
    let columns = sx * sy;
    if columns * sz > MAX_VOXEL_CELLS {
        return Err(Error::TooLarge("VXL limb grid"));
    }
    let starts = slice(body, start_ofs, columns * 4)?;
    let ends = slice(body, end_ofs, columns * 4)?;
    let span_data = body.get(data_ofs..).ok_or(Error::Truncated {
        needed: data_ofs as u64,
    })?;
    let i32_at = |t: &[u8], i: usize| {
        let b = &t[i * 4..i * 4 + 4];
        i32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    let mut voxels = Vec::new();
    let mut stored = Vec::with_capacity(if DECODE { columns } else { 0 });
    for col in 0..columns {
        let (start, end) = (i32_at(starts, col), i32_at(ends, col));
        if start == -1 {
            if DECODE {
                stored.push(None);
            }
            continue;
        }
        let start = usize::try_from(start).map_err(|_| Error::Invalid("VXL column offset"))?;
        let end = usize::try_from(end).map_err(|_| Error::Invalid("VXL column end"))?;
        if end < start {
            return Err(Error::Invalid("VXL column ends before it starts"));
        }
        let column = slice(span_data, start, end - start + 1)?;
        if DECODE {
            stored.push(Some(column.to_vec()));
        }
        let (x, y) = ((col % sx) as u8, (col / sx) as u8);
        let mut r = Reader::new(column);
        let mut z = 0usize;
        while z < sz {
            let skip = usize::from(r.u8()?);
            let count = r.u8()?;
            z += skip;
            for _ in 0..count {
                if z >= sz {
                    return Err(Error::Invalid("VXL voxel above the limb's height"));
                }
                let [color, normal] = r.array()?;
                if DECODE {
                    voxels.push(Voxel {
                        x,
                        y,
                        z: z as u8,
                        color,
                        normal,
                    });
                }
                z += 1;
            }
            if r.u8()? != count {
                return Err(Error::Invalid("VXL span counts differ"));
            }
        }
    }
    Ok((voxels, stored))
}

/// Writes synthetic VXL files.
#[derive(Clone, Debug)]
pub struct VxlWriter<'a> {
    /// The model; each limb's voxels must lie inside its size, at most one
    /// per position.
    pub model: &'a Vxl,
}

impl VxlWriter<'_> {
    /// Serialises the model (spans as XCC writes them: one voxel per span,
    /// and a closing empty span when the column stops short of the top). A
    /// column without voxels is marked empty, unless [`Limb::columns`] holds
    /// it as present with one empty span over its whole height.
    ///
    /// # Panics
    ///
    /// Panics if:
    /// - any limb's voxel lies outside its `size` (must satisfy `x < size[0]`,
    ///   `y < size[1]`, and `z < size[2]`) or two voxels in a limb share the
    ///   same `(x, y, z)` position;
    /// - the limb count or encoded body size exceeds `u32::MAX`, or any single
    ///   limb's span data exceeds `i32::MAX` bytes (the format's column-offset
    ///   limit); or
    /// - the total serialised output length exceeds `isize::MAX` (the
    ///   contiguous `Vec<u8>` allocation limit, notably on 32-bit targets such
    ///   as `wasm32`).
    pub fn write(&self) -> Vec<u8> {
        self.write_with(false)
    }

    /// Serialises the model with contiguous `z` runs coalesced into spans of
    /// up to 255 voxels (and a closing empty span when the column stops short
    /// of the top). Limbs with `normals_mode == 0` fall back to single-voxel
    /// spans like [`VxlWriter::write`], because mode-0 rendering reads column
    /// bytes at one byte per voxel (`quirks.voxel_mode0_misread`, S-0105
    /// claim 35) and coalescing multi-voxel spans would change rendered pixels.
    /// Decodes identically to [`VxlWriter::write`]; a column without voxels is
    /// marked empty unless [`Limb::columns`] holds it as present with one empty
    /// span over its whole height.
    ///
    /// # Panics
    ///
    /// Panics if:
    /// - any limb's voxel lies outside its `size` (must satisfy `x < size[0]`,
    ///   `y < size[1]`, and `z < size[2]`) or two voxels in a limb share the
    ///   same `(x, y, z)` position;
    /// - the limb count or encoded body size exceeds `u32::MAX`, or any single
    ///   limb's span data exceeds `i32::MAX` bytes (the format's column-offset
    ///   limit); or
    /// - the total serialised output length exceeds `isize::MAX` (the
    ///   contiguous `Vec<u8>` allocation limit, notably on 32-bit targets such
    ///   as `wasm32`).
    pub fn write_packed(&self) -> Vec<u8> {
        self.write_with(true)
    }

    fn write_with(&self, packed: bool) -> Vec<u8> {
        let m = self.model;
        let mut body = Vec::new();
        let mut tailers = Vec::with_capacity(m.limbs.len() * LIMB_TAILER_LEN);
        let mut sorted_buf = Vec::new();
        for limb in &m.limbs {
            let [sx, sy, sz] = limb.size.map(usize::from);
            // spec: S-0105 claim 35 (normal mode 0 reads one byte per voxel,
            // so coalescing count > 1 spans alters rendered pixels)
            let limb_packed = packed && limb.normals_mode != 0;
            let hollow = [limb.size[2], 0, 0];
            let start_ofs = body.len();
            body.resize(start_ofs + sx * sy * 8, 0);
            let data_ofs = body.len();
            for_each_column(&limb.voxels, limb.size, &mut sorted_buf, |col, in_col| {
                let (s, e) = if !in_col.is_empty() {
                    let begin = body.len();
                    encode_column(in_col, sz, limb_packed, &mut body);
                    (
                        checked_column_offset(begin - data_ofs),
                        checked_column_offset(body.len() - data_ofs - 1),
                    )
                } else if limb.columns.get(col).and_then(Option::as_deref) == Some(&hollow[..]) {
                    let begin = body.len();
                    body.extend_from_slice(&hollow);
                    (
                        checked_column_offset(begin - data_ofs),
                        checked_column_offset(body.len() - data_ofs - 1),
                    )
                } else {
                    (-1i32, -1i32)
                };
                body[start_ofs + col * 4..start_ofs + col * 4 + 4]
                    .copy_from_slice(&s.to_le_bytes());
                let e_at = start_ofs + sx * sy * 4 + col * 4;
                body[e_at..e_at + 4].copy_from_slice(&e.to_le_bytes());
            });
            tailers.put_u32(len_u32(start_ofs));
            tailers.put_u32(len_u32(start_ofs + sx * sy * 4));
            tailers.put_u32(len_u32(data_ofs));
            tailers.put_u32(limb.scale.0);
            for v in limb
                .transform
                .iter()
                .flatten()
                .chain(&limb.min)
                .chain(&limb.max)
            {
                tailers.put_u32(v.0);
            }
            tailers.extend_from_slice(&limb.size);
            tailers.push(limb.normals_mode);
        }
        drop(sorted_buf);
        let limb_count = len_u32(m.limbs.len());
        let body_len = len_u32(body.len());
        let total_len = checked_vxl_len(m.limbs.len(), body.len(), tailers.len());
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(MAGIC);
        out.put_u32(m.palette_count);
        out.put_u32(limb_count);
        out.put_u32(limb_count);
        out.put_u32(body_len);
        out.extend_from_slice(&m.header_raw);
        for c in &m.palette.colors {
            out.extend_from_slice(&[c.r, c.g, c.b]);
        }
        for limb in &m.limbs {
            let mut name = [0u8; 16];
            let n = limb.name.len().min(15);
            name[..n].copy_from_slice(&limb.name[..n]);
            out.extend_from_slice(&name);
            out.put_u32(limb.number);
            out.put_u32(limb.header_raw[0]);
            out.put_u32(limb.header_raw[1]);
        }
        out.extend_from_slice(&body);
        out.extend_from_slice(&tailers);
        out
    }
}

/// Converts a per-limb column span-data offset to `i32`, panicking if a limb's
/// span data exceeds `i32::MAX` bytes.
#[allow(clippy::expect_used)]
fn checked_column_offset(offset: usize) -> i32 {
    i32::try_from(offset)
        .expect("VXL limb span data exceeds the format's signed 32-bit column-offset limit")
}

/// Computes the total byte length for contiguous `Vec<u8>` VXL output,
/// panicking on arithmetic overflow or if it exceeds Rust's `isize::MAX`
/// allocation bound.
#[allow(clippy::expect_used)]
fn checked_vxl_len(limb_count: usize, body_len: usize, tailers_len: usize) -> usize {
    limb_count
        .checked_mul(LIMB_HEADER_LEN)
        .and_then(|limb_headers_len| HEADER_LEN.checked_add(limb_headers_len))
        .and_then(|prefix_len| prefix_len.checked_add(body_len))
        .and_then(|before_tailers| before_tailers.checked_add(tailers_len))
        .filter(|&total| total <= isize::MAX as usize)
        .expect("VXL output length exceeds contiguous Vec<u8> limit (isize::MAX)")
}

/// A synthetic model: a hollow box limb and a small sphere limb, invented.
pub fn synthetic_model() -> Vxl {
    let mut limbs = Vec::new();
    for (i, (name, size)) in [(&b"body"[..], [10u8, 8, 6]), (&b"orb"[..], [7, 7, 7])]
        .into_iter()
        .enumerate()
    {
        let mut voxels = Vec::new();
        let [sx, sy, sz] = size;
        for y in 0..sy {
            for x in 0..sx {
                for z in 0..sz {
                    let keep = if i == 0 {
                        // Box shell, open at the top.
                        x == 0 || y == 0 || x == sx - 1 || y == sy - 1 || z == 0
                    } else {
                        let c = |v: u8, s: u8| 2 * i32::from(v) - i32::from(s) + 1;
                        c(x, sx).pow(2) + c(y, sy).pow(2) + c(z, sz).pow(2) <= 49
                    };
                    if keep {
                        voxels.push(Voxel {
                            x,
                            y,
                            z,
                            color: 16 * (i as u8 + 2) + z,
                            normal: (x + y + z) % 36,
                        });
                    }
                }
            }
        }
        let f = F32Bits::new;
        limbs.push(Limb {
            name: name.to_vec(),
            number: i as u32,
            header_raw: [1, 0],
            scale: f(1.0 / 12.0),
            transform: [
                [f(1.0), f(0.0), f(0.0), f(0.0)],
                [f(0.0), f(1.0), f(0.0), f(0.0)],
                [f(0.0), f(0.0), f(1.0), f(0.0)],
            ],
            min: [f(-5.0), f(-4.0), f(0.0)],
            max: [f(5.0), f(4.0), f(6.0)],
            size,
            normals_mode: 4,
            columns: column_bytes(&voxels, size),
            voxels,
        });
    }
    Vxl {
        palette_count: 1,
        header_raw: [0x10, 0x1F],
        palette: crate::synth::ramp_palette(4),
        limbs,
    }
}

struct SyntheticVxl;

impl FixtureWriter for SyntheticVxl {
    fn format(&self) -> &'static str {
        "vxl"
    }
    fn name(&self) -> String {
        "box-and-orb".into()
    }
    fn extension(&self) -> &'static str {
        "vxl"
    }
    fn write(&self, out: &mut Vec<u8>) {
        out.extend(
            VxlWriter {
                model: &synthetic_model(),
            }
            .write(),
        );
    }
}

/// Fixture writers for this module.
pub fn fixture_writers() -> Vec<Box<dyn FixtureWriter>> {
    vec![Box::new(SyntheticVxl)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let model = synthetic_model();
        let bytes = VxlWriter { model: &model }.write();
        let back = Vxl::parse(&bytes).unwrap();
        let mut expected = model.clone();
        for l in &mut expected.limbs {
            l.voxels.sort_by_key(|v| (v.y, v.x, v.z));
        }
        assert_eq!(back, expected);
        assert_eq!(VxlWriter { model: &back }.write(), bytes);
    }

    #[test]
    fn spans_decode_by_hand() {
        // One 1 × 1 × 5 column: skip 1, two voxels (colour 9 normal 3,
        // colour 8 normal 2), then skip 2 with no voxels: z = 1, 2 filled.
        let mut body = Vec::new();
        body.extend_from_slice(&0i32.to_le_bytes()); // start
        body.extend_from_slice(&9i32.to_le_bytes()); // inclusive end
        body.extend_from_slice(&[1, 2, 9, 3, 8, 2, 2, 2, 0, 0]);
        let (v, stored) = read_columns::<true>(&body, 0, 4, 8, [1, 1, 5]).unwrap();
        assert_eq!(stored, [Some(body[8..].to_vec())]);
        assert_eq!(
            v.iter().map(|v| (v.z, v.color)).collect::<Vec<_>>(),
            [(1, 9), (2, 8)]
        );
        // Mismatched trailing count (data byte 6 of the column).
        body[8 + 6] = 1;
        assert!(read_columns::<true>(&body, 0, 4, 8, [1, 1, 5]).is_err());
    }

    #[test]
    fn validate_limb_count_matches_parse_on_valid_and_malformed_inputs() {
        let valid = VxlWriter {
            model: &synthetic_model(),
        }
        .write();
        assert_eq!(Vxl::validate_limb_count(&valid), Ok(2));

        // Every truncation produces the exact same Result (including `needed`).
        for cut in 0..=valid.len() {
            assert_eq!(
                Vxl::validate_limb_count(&valid[..cut]),
                Vxl::parse(&valid[..cut]).map(|v| v.limbs.len()),
                "cut {cut}"
            );
        }

        // Bad magic.
        let mut bad_magic = valid.clone();
        bad_magic[0] = b'X';
        assert_eq!(
            Vxl::validate_limb_count(&bad_magic),
            Vxl::parse(&bad_magic).map(|v| v.limbs.len())
        );

        // Mismatched limb and tailer counts.
        let mut bad_counts = valid.clone();
        bad_counts[24..28].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            Vxl::validate_limb_count(&bad_counts),
            Vxl::parse(&bad_counts).map(|v| v.limbs.len())
        );

        // A maximum-sized grid needs much larger offset tables.
        let mut huge_grid = valid.clone();
        let size_at = huge_grid.len() - LIMB_TAILER_LEN + 88;
        huge_grid[size_at..size_at + 3].fill(255);
        assert!(Vxl::parse(&huge_grid).is_err());
        assert_eq!(
            Vxl::validate_limb_count(&huge_grid),
            Vxl::parse(&huge_grid).map(|v| v.limbs.len())
        );
    }

    #[test]
    fn column_validation_checks_offsets_heights_and_exact_span_errors() {
        let check = |start: i32, end: i32, data: &[u8], expected: Result<()>| {
            let mut body = start.to_le_bytes().to_vec();
            body.extend_from_slice(&end.to_le_bytes());
            body.extend_from_slice(data);
            let size = [1, 1, 5];
            assert_eq!(
                read_columns::<true>(&body, 0, 4, 8, size).map(|_| ()),
                expected
            );
            assert_eq!(
                read_columns::<false>(&body, 0, 4, 8, size).map(|_| ()),
                expected
            );
        };
        check(-2, 0, &[], Err(Error::Invalid("VXL column offset")));
        check(0, -2, &[], Err(Error::Invalid("VXL column end")));
        check(
            2,
            1,
            &[0; 8],
            Err(Error::Invalid("VXL column ends before it starts")),
        );
        check(
            0,
            6,
            &[4, 2, 1, 2, 3, 4, 2],
            Err(Error::Invalid("VXL voxel above the limb's height")),
        );
        check(0, 2, &[5, 0, 0], Ok(())); // hollow closing span
        // Truncation occurs before the first out-of-bounds voxel.
        check(0, 3, &[3, 4, 9, 1], Err(Error::Truncated { needed: 6 }));
        check(
            0,
            9,
            &[1, 2, 9, 3, 8, 2, 1, 2, 0, 0],
            Err(Error::Invalid("VXL span counts differ")),
        );
    }

    #[test]
    fn truncation_never_panics() {
        let bytes = VxlWriter {
            model: &synthetic_model(),
        }
        .write();
        for cut in 0..bytes.len() {
            assert!(Vxl::parse(&bytes[..cut]).is_err());
        }
    }

    /// A column stored as present without a voxel stays present.
    #[test]
    fn hollow_columns_survive() {
        let mut model = synthetic_model();
        let limb = &mut model.limbs[0];
        limb.voxels.retain(|v| (v.x, v.y) != (2, 1));
        let col = usize::from(limb.size[0]) + 2;
        limb.columns[col] = Some(vec![limb.size[2], 0, 0]);
        let back = Vxl::parse(&VxlWriter { model: &model }.write()).unwrap();
        assert_eq!(back.limbs, model.limbs);
        // One marked empty stays empty, and stale data is not written.
        model.limbs[0].columns[col] = None;
        let back = Vxl::parse(&VxlWriter { model: &model }.write()).unwrap();
        assert_eq!(back.limbs[0].columns[col], None);
    }

    #[test]
    fn packed_round_trip_and_hollow_columns() {
        let mut model = synthetic_model();
        let unpacked = VxlWriter { model: &model }.write();
        let packed = VxlWriter { model: &model }.write_packed();
        assert!(packed.len() < unpacked.len());
        let back = Vxl::parse(&packed).unwrap();
        let ref_back = Vxl::parse(&unpacked).unwrap();
        for (a, b) in back.limbs.iter().zip(&ref_back.limbs) {
            assert_eq!(a.voxels, b.voxels);
            assert_eq!(a.columns, column_bytes_packed(&b.voxels, b.size));
        }
        assert_eq!(VxlWriter { model: &back }.write_packed(), packed);

        // Hollow columns stay present and distinct from empty columns in packed mode too.
        let limb = &mut model.limbs[0];
        let sz = limb.size[2];
        limb.voxels.retain(|v| (v.x, v.y) != (2, 1));
        let col = usize::from(limb.size[0]) + 2;
        limb.columns[col] = Some(vec![sz, 0, 0]);
        let back = Vxl::parse(&VxlWriter { model: &model }.write_packed()).unwrap();
        assert_eq!(back.limbs[0].columns[col], Some(vec![sz, 0, 0]));
        model.limbs[0].columns[col] = None;
        let back = Vxl::parse(&VxlWriter { model: &model }.write_packed()).unwrap();
        assert_eq!(back.limbs[0].columns[col], None);
    }

    #[test]
    fn packed_coalesces_runs_and_max_span() {
        // Column 0: gaps + two runs stopping short of sz=10 -> closing empty span.
        // Column 1: full height sz=255 in one run -> max count 255, no closing span.
        let mut voxels = vec![
            Voxel {
                x: 0,
                y: 0,
                z: 4,
                color: 14,
                normal: 4,
            },
            Voxel {
                x: 0,
                y: 0,
                z: 2,
                color: 12,
                normal: 2,
            },
            Voxel {
                x: 0,
                y: 0,
                z: 3,
                color: 13,
                normal: 3,
            },
            Voxel {
                x: 0,
                y: 0,
                z: 7,
                color: 17,
                normal: 7,
            },
            Voxel {
                x: 0,
                y: 0,
                z: 8,
                color: 18,
                normal: 8,
            },
        ];
        let cols = column_bytes_packed(&voxels, [2, 1, 10]);
        assert_eq!(
            cols[0].as_deref(),
            Some(&[2, 3, 12, 2, 13, 3, 14, 4, 3, 2, 2, 17, 7, 18, 8, 2, 1, 0, 0][..])
        );
        assert_eq!(cols[1], None);

        // Full 255-voxel column exercises count == 255 without overflow or closing span.
        voxels.clear();
        for z in 0..255u8 {
            voxels.push(Voxel {
                x: 0,
                y: 0,
                z,
                color: z,
                normal: z % 36,
            });
        }
        let mut model = synthetic_model();
        model.limbs.truncate(1);
        model.limbs[0].size = [1, 1, 255];
        model.limbs[0].voxels = voxels.clone();
        model.limbs[0].columns.clear();
        let bytes = VxlWriter { model: &model }.write_packed();
        let back = Vxl::parse(&bytes).unwrap();
        assert_eq!(back.limbs[0].voxels, voxels);
        assert_eq!(
            back.limbs[0].columns[0].as_ref().unwrap().len(),
            1 + 1 + 255 * 2 + 1
        );
    }

    /// `VxlWriter::write_packed` keeps single-voxel spans for limbs with
    /// `normals_mode == 0` while still packing non-zero-mode limbs.
    // spec: S-0105 claim 35
    #[test]
    fn write_packed_keeps_single_voxel_spans_for_normals_mode_zero() {
        let mut all_mode0 = synthetic_model();
        for limb in &mut all_mode0.limbs {
            limb.normals_mode = 0;
        }
        let unpacked = VxlWriter { model: &all_mode0 }.write();
        let packed = VxlWriter { model: &all_mode0 }.write_packed();
        assert_eq!(packed, unpacked);
        let back = Vxl::parse(&packed).unwrap();
        for limb in &back.limbs {
            assert_eq!(limb.columns, column_bytes(&limb.voxels, limb.size));
        }

        // Mixed-mode model: mode-0 limb stays single-voxel, mode-4 limb packs.
        let mut mixed = synthetic_model();
        mixed.limbs[0].normals_mode = 0;
        mixed.limbs[1].normals_mode = 4;
        let unpacked_mixed = VxlWriter { model: &mixed }.write();
        let packed_mixed = VxlWriter { model: &mixed }.write_packed();
        assert!(packed_mixed.len() < unpacked_mixed.len());
        let back = Vxl::parse(&packed_mixed).unwrap();
        assert_eq!(
            back.limbs[0].columns,
            column_bytes(&back.limbs[0].voxels, back.limbs[0].size)
        );
        assert_eq!(
            back.limbs[1].columns,
            column_bytes_packed(&back.limbs[1].voxels, back.limbs[1].size)
        );
    }

    #[test]
    fn writer_and_column_bytes_validate_coordinates_and_duplicates() {
        let v = |x, y, z| Voxel {
            x,
            y,
            z,
            color: 7,
            normal: 3,
        };
        let invalid_cases: &[(&str, [u8; 3], Vec<Voxel>)] = &[
            ("x out of bounds", [2, 2, 4], vec![v(2, 0, 0)]),
            ("y out of bounds", [2, 2, 4], vec![v(0, 2, 0)]),
            ("z out of bounds", [2, 2, 4], vec![v(0, 0, 4)]),
            ("zero x grid with voxel", [0, 2, 4], vec![v(0, 0, 0)]),
            (
                "sorted duplicate z",
                [2, 2, 4],
                vec![v(1, 0, 2), v(1, 0, 2)],
            ),
            (
                "unsorted duplicate z",
                [2, 2, 4],
                vec![v(1, 1, 3), v(0, 0, 1), v(1, 1, 3)],
            ),
        ];
        for (label, size, voxels) in invalid_cases {
            let mut model = synthetic_model();
            model.limbs.truncate(1);
            model.limbs[0].size = *size;
            model.limbs[0].voxels = voxels.clone();
            model.limbs[0].columns.clear();
            assert!(
                std::panic::catch_unwind(|| column_bytes(voxels, *size)).is_err(),
                "column_bytes should panic on {label}"
            );
            assert!(
                std::panic::catch_unwind(|| column_bytes_packed(voxels, *size)).is_err(),
                "column_bytes_packed should panic on {label}"
            );
            assert!(
                std::panic::catch_unwind(|| VxlWriter { model: &model }.write()).is_err(),
                "VxlWriter::write should panic on {label}"
            );
            assert!(
                std::panic::catch_unwind(|| VxlWriter { model: &model }.write_packed()).is_err(),
                "VxlWriter::write_packed should panic on {label}"
            );
        }

        // Unsorted valid voxels encode identically to sorted voxels across all APIs.
        let sorted = vec![v(0, 0, 1), v(0, 0, 2), v(1, 0, 0), v(0, 1, 3)];
        let unsorted = vec![v(0, 1, 3), v(0, 0, 2), v(1, 0, 0), v(0, 0, 1)];
        let size = [2, 2, 4];
        assert_eq!(column_bytes(&unsorted, size), column_bytes(&sorted, size));
        assert_eq!(
            column_bytes_packed(&unsorted, size),
            column_bytes_packed(&sorted, size)
        );
        let mut m_sorted = synthetic_model();
        m_sorted.limbs.truncate(1);
        m_sorted.limbs[0].size = size;
        m_sorted.limbs[0].voxels = sorted;
        m_sorted.limbs[0].columns.clear();
        let mut m_unsorted = m_sorted.clone();
        m_unsorted.limbs[0].voxels = unsorted;
        assert_eq!(
            VxlWriter { model: &m_unsorted }.write(),
            VxlWriter { model: &m_sorted }.write()
        );
        assert_eq!(
            VxlWriter { model: &m_unsorted }.write_packed(),
            VxlWriter { model: &m_sorted }.write_packed()
        );
    }

    #[test]
    fn checked_vxl_len_and_column_offset_enforce_bounds() {
        assert_eq!(checked_vxl_len(0, 0, 0), HEADER_LEN);
        assert_eq!(
            checked_vxl_len(2, 100, 2 * LIMB_TAILER_LEN),
            HEADER_LEN + 2 * LIMB_HEADER_LEN + 100 + 2 * LIMB_TAILER_LEN
        );
        assert_eq!(
            checked_vxl_len(0, isize::MAX as usize - HEADER_LEN, 0),
            isize::MAX as usize
        );
        assert_eq!(
            checked_vxl_len(
                1,
                isize::MAX as usize - HEADER_LEN - LIMB_HEADER_LEN - LIMB_TAILER_LEN,
                LIMB_TAILER_LEN,
            ),
            isize::MAX as usize
        );

        for (limb_count, body_len, tailers_len) in [
            (0, isize::MAX as usize - HEADER_LEN + 1, 0),
            (
                1,
                isize::MAX as usize - HEADER_LEN - LIMB_HEADER_LEN - LIMB_TAILER_LEN + 1,
                LIMB_TAILER_LEN,
            ),
            (0, isize::MAX as usize, 0),
            (0, 0, isize::MAX as usize),
            ((usize::MAX / LIMB_HEADER_LEN) + 1, 0, 0),
            (usize::MAX / LIMB_HEADER_LEN, 0, 0),
            (0, usize::MAX, 0),
            (0, 0, usize::MAX),
        ] {
            let res =
                std::panic::catch_unwind(|| checked_vxl_len(limb_count, body_len, tailers_len));
            assert!(
                res.is_err(),
                "expected panic for limb_count={limb_count}, body_len={body_len}, tailers_len={tailers_len}"
            );
        }

        assert_eq!(checked_column_offset(0), 0);
        assert_eq!(checked_column_offset(i32::MAX as usize), i32::MAX);
        for bad_ofs in [i32::MAX as usize + 1, usize::MAX] {
            let res = std::panic::catch_unwind(|| checked_column_offset(bad_ofs));
            assert!(res.is_err(), "expected panic for column offset {bad_ofs}");
        }
    }
}
