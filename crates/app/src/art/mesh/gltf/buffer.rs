//! GLB chunks and glTF 2.0 typed arrays. Check address arithmetic on the
//! target platform before any slicing or per-vertex work.

use std::{collections::BTreeMap, sync::Arc};

use base64::{Engine, engine::general_purpose::STANDARD_PAD_INDIFFERENT};
use glam::{Mat4, Vec3, Vec4};
use image::{ImageFormat, RgbaImage};
use serde::Deserialize;

use super::{Resources, Result, extension};
use crate::art::resources::ImageKey;

fn word(bytes: &[u8]) -> usize {
    u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize
}

pub(super) fn glb(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    if bytes.len() < 12
        || &bytes[..4] != b"glTF"
        || word(&bytes[4..]) != 2
        || word(&bytes[8..]) != bytes.len()
    {
        return Err("invalid GLB 2.0 header");
    }
    let mut rest = &bytes[12..];
    let (mut json, mut bin) = (None, None);
    while !rest.is_empty() {
        let header = rest.get(..8).ok_or("short GLB chunk")?;
        let n = word(header);
        if !n.is_multiple_of(4) || n > rest.len() - 8 {
            return Err("invalid GLB chunk length");
        }
        let (chunk, tail) = rest[8..].split_at(n);
        match &header[4..] {
            b"JSON" if json.is_none() => json = Some(chunk),
            b"BIN\0" if json.is_some() && bin.is_none() => bin = Some(chunk),
            b"BIN\0" | b"JSON" => return Err("unexpected GLB chunk"),
            _ if json.is_none() => return Err("expected JSON first in GLB"),
            _ => {}
        }
        rest = tail;
    }
    Ok((json.ok_or("missing GLB JSON")?, bin))
}

pub(super) fn data(uri: &str) -> Result<(&str, Vec<u8>)> {
    let (mime, payload) = uri
        .strip_prefix("data:")
        .and_then(|s| s.split_once(";base64,"))
        .ok_or("expected a base64 data URI")?;
    let data = STANDARD_PAD_INDIFFERENT
        .decode(payload)
        .map_err(|_| "invalid base64 data")?;
    Ok((mime, data))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Buffer {
    byte_length: usize,
    uri: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct View {
    buffer: usize,
    #[serde(default)]
    byte_offset: usize,
    byte_length: usize,
    byte_stride: Option<usize>,
    pub target: Option<u32>,
    extensions: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Accessor {
    buffer_view: usize,
    #[serde(default)]
    byte_offset: usize,
    component_type: u32,
    #[serde(default)]
    normalized: bool,
    count: usize,
    #[serde(rename = "type")]
    shape: String,
    sparse: Option<serde::de::IgnoredAny>,
}

pub(super) async fn read(
    files: &mut Resources<'_>,
    buffers: &[Buffer],
    mut bin: Option<&[u8]>,
) -> Result<Vec<Arc<Vec<u8>>>> {
    let mut out = Vec::new();
    for (i, b) in buffers.iter().enumerate() {
        let bytes = match b.uri.as_deref() {
            None if i == 0 => {
                let chunk = bin.take().ok_or("missing GLB binary chunk")?;
                if chunk.len().saturating_sub(b.byte_length) > 3 {
                    return Err("invalid GLB padding");
                }
                Arc::new(
                    chunk
                        .get(..b.byte_length)
                        .ok_or("short GLB buffer")?
                        .to_vec(),
                )
            }
            Some(uri) if uri.starts_with("data:") => {
                let (mime, bytes) = data(uri)?;
                if !matches!(mime, "application/octet-stream" | "application/gltf-buffer") {
                    return Err("unsupported buffer media type");
                }
                Arc::new(bytes)
            }
            Some(uri) if extension(uri) == "bin" => files.read(uri).await?,
            _ => return Err("expected a local .bin or embedded buffer"),
        };
        if b.byte_length == 0 || bytes.len() != b.byte_length {
            return Err("incorrect buffer length");
        }
        out.push(bytes);
    }
    if bin.is_some() {
        return Err("unreferenced GLB binary chunk");
    }
    Ok(out)
}

// Buffer index, offset, length and declared media type within one document.
type EmbeddedRange = (usize, usize, usize, &'static str);

pub(super) struct Arrays<'a> {
    pub sources: &'a [Buffer],
    pub buffers: &'a [Arc<Vec<u8>>],
    pub views: &'a [View],
    pub accessors: &'a [Accessor],
    pub embedded: BTreeMap<EmbeddedRange, Arc<RgbaImage>>,
}

pub(super) enum Usage {
    Position,
    Colour,
    Uv,
    Indices,
    Joints,
    Weights,
    ScalarFloat,
    Vec3Float,
    Vec4Float,
    Mat4Float,
}

impl Arrays<'_> {
    fn view(&self, id: usize) -> Result<(&View, &[u8])> {
        let v = self.views.get(id).ok_or("unknown buffer view")?;
        if v.extensions.is_some() {
            return Err("extended buffer views are unsupported");
        }
        let bytes = self.buffers.get(v.buffer).ok_or("unknown buffer")?;
        let range = bytes
            .get(v.byte_offset..)
            .and_then(|s| s.get(..v.byte_length))
            .ok_or("view outside buffer")?;
        Ok((v, range))
    }

    pub(super) fn image(
        &mut self,
        id: usize,
        files: &mut Resources<'_>,
        format: ImageFormat,
    ) -> Result<Arc<RgbaImage>> {
        let (view, bytes) = self.view(id)?;
        if view.byte_stride.is_some() {
            return Err("invalid image stride");
        }
        // Only a named .bin can be shared across documents. GLB chunks
        // and data URIs are local to the document that owns them.
        if let Some(name) = self.sources[view.buffer].uri.as_deref()
            && !name.starts_with("data:")
        {
            let key = ImageKey::Range {
                file: name.to_ascii_lowercase(),
                offset: view.byte_offset,
                length: bytes.len(),
                mime: format.to_mime_type(),
            };
            return files.cached_image(key, bytes, format);
        }
        // Distinct image records and views can name the very same bytes.
        // Keep local buffer numbers scoped to this glTF document.
        let key = (
            view.buffer,
            view.byte_offset,
            bytes.len(),
            format.to_mime_type(),
        );
        if let Some(image) = self.embedded.get(&key) {
            return Ok(image.clone());
        }
        let image = files.decode(bytes, format)?;
        self.embedded.insert(key, image.clone());
        Ok(image)
    }

    pub(super) fn rows(&self, id: usize, usage: Usage) -> Result<Rows<'_>> {
        let a = self.accessors.get(id).ok_or("unknown accessor")?;
        if a.sparse.is_some() || a.count == 0 || a.count > super::TRIANGLES * 3 {
            return Err("sparse, empty or oversized accessor");
        }
        let (v, bytes) = self.view(a.buffer_view)?;
        let non_vertex_buffer = matches!(
            usage,
            Usage::ScalarFloat | Usage::Vec3Float | Usage::Vec4Float | Usage::Mat4Float
        );
        if non_vertex_buffer && v.target.is_some() {
            return Err("unexpected bufferView target");
        }
        let components = match (a.shape.as_str(), &usage) {
            ("VEC3", Usage::Colour | Usage::Position | Usage::Vec3Float) => 3,
            ("VEC4", Usage::Colour | Usage::Joints | Usage::Weights | Usage::Vec4Float) => 4,
            ("VEC2", Usage::Uv) => 2,
            ("SCALAR", Usage::Indices | Usage::ScalarFloat) => 1,
            ("MAT4", Usage::Mat4Float) => 16,
            _ => return Err("invalid accessor shape"),
        };
        // glTF componentType enumerants, section 3.6.2.
        let width = match (a.component_type, a.normalized, &usage) {
            (5121, false, Usage::Indices | Usage::Joints)
            | (5121, true, Usage::Colour | Usage::Uv | Usage::Weights) => 1,
            (5123, false, Usage::Indices | Usage::Joints)
            | (5123, true, Usage::Colour | Usage::Uv | Usage::Weights) => 2,
            (5125, false, Usage::Indices)
            | (
                5126,
                false,
                Usage::Position
                | Usage::Colour
                | Usage::Uv
                | Usage::Weights
                | Usage::ScalarFloat
                | Usage::Vec3Float
                | Usage::Vec4Float
                | Usage::Mat4Float,
            ) => 4,
            _ => return Err("unsupported accessor component type"),
        };
        let row = width * components;
        let stride = v.byte_stride.unwrap_or(row);
        if !a.byte_offset.is_multiple_of(width)
            || !v.byte_offset.is_multiple_of(width)
            || stride < row
            || stride > 252
            || v.byte_stride.is_some()
                && (!stride.is_multiple_of(4)
                    || matches!(usage, Usage::Indices)
                    || non_vertex_buffer)
        {
            return Err("invalid accessor stride or alignment");
        }
        let end = (a.count - 1) * stride + row; // count and stride bounded above
        let bytes = bytes
            .get(a.byte_offset..)
            .and_then(|b| b.get(..end))
            .ok_or("accessor outside view")?;
        Ok(Rows {
            bytes,
            stride,
            count: a.count,
            width,
            components,
        })
    }
}

/// All row reads below are inside the range validated in Arrays::rows.
pub(super) struct Rows<'a> {
    bytes: &'a [u8],
    stride: usize,
    pub count: usize,
    width: usize,
    components: usize,
}

impl Rows<'_> {
    pub(super) fn index(&self, row: usize) -> usize {
        let b = &self.bytes[row * self.stride..];
        match self.width {
            1 => usize::from(b[0]),
            2 => usize::from(u16::from_le_bytes([b[0], b[1]])),
            _ => word(b),
        }
    }

    pub(super) fn vector(&self, row: usize) -> Vec4 {
        let mut v = Vec4::ONE;
        for i in 0..self.components {
            let b = &self.bytes[row * self.stride + i * self.width..];
            v[i] = match self.width {
                1 => f32::from(b[0]) / 255.0,
                2 => f32::from(u16::from_le_bytes([b[0], b[1]])) / 65535.0,
                _ => f32::from_le_bytes(b[..4].try_into().unwrap()),
            };
        }
        v
    }

    pub(super) fn joints(&self, row: usize) -> [u16; 4] {
        let b = &self.bytes[row * self.stride..];
        let mut out = [0u16; 4];
        for (i, dst) in out.iter_mut().enumerate() {
            *dst = match self.width {
                1 => u16::from(b[i]),
                _ => u16::from_le_bytes([b[i * 2], b[i * 2 + 1]]),
            };
        }
        out
    }

    pub(super) fn weights(&self, row: usize) -> [f32; 4] {
        self.vector(row).to_array()
    }

    pub(super) fn scalar(&self, row: usize) -> f32 {
        let b = &self.bytes[row * self.stride..];
        f32::from_le_bytes([b[0], b[1], b[2], b[3]])
    }

    pub(super) fn vec3(&self, row: usize) -> Vec3 {
        let b = &self.bytes[row * self.stride..];
        Vec3::new(
            f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            f32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        )
    }

    pub(super) fn vec4(&self, row: usize) -> Vec4 {
        let b = &self.bytes[row * self.stride..];
        Vec4::new(
            f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            f32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            f32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        )
    }

    pub(super) fn mat4(&self, row: usize) -> Mat4 {
        let b = &self.bytes[row * self.stride..];
        let mut cols = [0.0f32; 16];
        for (i, dst) in cols.iter_mut().enumerate() {
            let off = i * 4;
            *dst = f32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]);
        }
        Mat4::from_cols_array(&cols)
    }
}
