//! Static base colour, texture and coverage from the glTF material.

use image::ImageFormat;
use serde::Deserialize;

use super::{
    Alpha, Arc, Material, Mesh, Resources, Result, RgbaImage, Texture, Vec4, Wrap, buffer,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Image {
    buffer_view: Option<usize>,
    uri: Option<String>,
    mime_type: Option<String>,
}

fn format(mime: &str) -> Result<ImageFormat> {
    match mime {
        "image/png" => Ok(ImageFormat::Png),
        "image/jpeg" => Ok(ImageFormat::Jpeg),
        "image/webp" => Ok(ImageFormat::WebP),
        _ => Err("unsupported image media type"),
    }
}

impl Image {
    async fn read(
        &self,
        files: &mut Resources<'_>,
        arrays: &mut buffer::Arrays<'_>,
    ) -> Result<Arc<RgbaImage>> {
        let declared = self.mime_type.as_deref().map(format).transpose()?;
        match (self.uri.as_deref(), self.buffer_view) {
            (None, Some(at)) => {
                let mime = declared.ok_or("missing embedded image type")?;
                arrays.image(at, files, mime)
            }
            (Some(uri), None) if uri.starts_with("data:") => {
                let (mime, bytes) = buffer::data(uri)?;
                let fmt = format(mime)?;
                if declared.is_some_and(|d| d != fmt) {
                    return Err("conflicting image types");
                }
                files.decode(&bytes, fmt)
            }
            (Some(uri), None) => {
                if let Some(fmt) = declared
                    && ImageFormat::from_extension(super::extension(uri)) != Some(fmt)
                {
                    return Err("conflicting image types");
                }
                files.image(uri).await
            }
            _ => Err("expected one texture source"),
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Map {
    source: usize,
    sampler: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct Sampler {
    wrap_s: Option<u32>,
    wrap_t: Option<u32>,
}

fn wrap(code: Option<u32>) -> Result<Wrap> {
    // glTF sampler.wrapS and sampler.wrapT.
    match code {
        None | Some(10497) => Ok(Wrap::Repeat),
        Some(33071) => Ok(Wrap::Clamp),
        Some(33648) => Ok(Wrap::Mirror),
        _ => Err("invalid texture wrap mode"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextureInfo {
    index: usize,
    #[serde(default)]
    tex_coord: usize,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Pbr {
    base_color_factor: Option<[f32; 4]>,
    base_color_texture: Option<TextureInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Surface {
    name: Option<String>,
    #[serde(default)]
    pbr_metallic_roughness: Pbr,
    alpha_mode: Option<String>,
    alpha_cutoff: Option<f32>,
}

pub(super) async fn load(
    mesh: &mut Mesh,
    doc: &super::Document,
    files: &mut Resources<'_>,
    arrays: &mut buffer::Arrays<'_>,
) -> Result<()> {
    load_into(
        &mut mesh.materials,
        &doc.materials,
        &doc.textures,
        &doc.images,
        &doc.samplers,
        files,
        arrays,
    )
    .await
}

pub(super) async fn load_into(
    out: &mut Vec<Material>,
    surfaces: &[Surface],
    textures: &[Map],
    images: &[Image],
    samplers: &[Sampler],
    files: &mut Resources<'_>,
    arrays: &mut buffer::Arrays<'_>,
) -> Result<()> {
    // Material 0 is used by primitives with no explicit material.
    // 1 implicit default + up to 255 authored glTF materials = 256 total.
    if out.len().saturating_add(1).saturating_add(surfaces.len()) > super::MATERIALS {
        return Err("too many materials");
    }
    out.push(Material::default());
    let mut decoded = vec![None; images.len()];
    for m in surfaces {
        let pbr = &m.pbr_metallic_roughness;
        let colour = pbr.base_color_factor.map_or(Vec4::ONE, Vec4::from_array);
        if !colour.is_finite() || colour.min_element() < 0. || colour.max_element() > 1. {
            return Err("invalid base colour");
        }
        let alpha = match m.alpha_mode.as_deref() {
            None | Some("OPAQUE") => Alpha::Opaque,
            Some("BLEND") => Alpha::Blend,
            Some("MASK") => {
                let threshold = m.alpha_cutoff.unwrap_or(0.5);
                if threshold < 0. || !threshold.is_finite() {
                    return Err("invalid alpha cutoff");
                }
                Alpha::Mask(threshold)
            }
            _ => return Err("invalid alpha mode"),
        };
        let texture = if let Some(info) = &pbr.base_color_texture {
            if info.tex_coord != 0 {
                return Err("expected TEXCOORD_0");
            }
            let map = textures.get(info.index).ok_or("unknown texture")?;
            let source = images.get(map.source).ok_or("unknown image")?;
            if decoded[map.source].is_none() {
                decoded[map.source] = Some(source.read(files, arrays).await?);
            }
            let image = decoded[map.source].as_ref().unwrap().clone();
            let wrap = if let Some(id) = map.sampler {
                let sampler = samplers.get(id).ok_or("unknown texture sampler")?;
                [wrap(sampler.wrap_s)?, wrap(sampler.wrap_t)?]
            } else {
                [Wrap::Repeat; 2]
            };
            Some(Texture { image, wrap })
        } else {
            None
        };
        let team = m
            .name
            .as_ref()
            .is_some_and(|n| n.eq_ignore_ascii_case("team"));
        out.push(Material {
            colour,
            texture,
            team,
            alpha,
        });
    }
    Ok(())
}
