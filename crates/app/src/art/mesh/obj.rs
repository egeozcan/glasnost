//! Wavefront polygon faces and local diffuse materials. Fans give convex
//! n-gons the winding of the input. File names never become paths.

use std::{collections::BTreeMap, str::SplitWhitespace};

use super::*;

fn lines(bytes: &[u8]) -> Result<impl Iterator<Item = Result<(&str, &str)>>> {
    Ok(std::str::from_utf8(bytes)
        .map_err(|_| "expected UTF-8 model text")?
        .lines()
        .map(|line| {
            if line.len() > 16_384 {
                return Err("model line too long");
            }
            let s = line.split('#').next().unwrap_or("").trim();
            let (key, value) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
            Ok((key, value.trim()))
        }))
}

fn number(s: &str) -> Result<f32> {
    s.parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or("invalid OBJ number")
}

fn vector(parts: &mut SplitWhitespace<'_>) -> Result<Vec3> {
    let mut next = || number(parts.next().ok_or("missing coordinate")?);
    Ok(Vec3::new(next()?, next()?, next()?))
}

fn index(s: &str, n: usize) -> Result<usize> {
    let i = s.parse::<i64>().map_err(|_| "invalid OBJ index")?;
    let i = if i < 0 { n as i64 + i } else { i - 1 };
    usize::try_from(i)
        .ok()
        .filter(|&i| i < n)
        .ok_or("OBJ index outside array")
}

#[derive(Default)]
struct Attributes {
    vertices: Vec<(Vec3, Vec4)>,
    uvs: Vec<Vec2>,
    normals: usize,
}

impl Attributes {
    fn vertex(&self, token: &str, textured: bool) -> Result<Vertex> {
        let mut parts = token.split('/');
        let at = index(parts.next().unwrap_or(""), self.vertices.len())?;
        let (position, colour) = self.vertices[at];
        let uv = match parts.next() {
            Some(s) if !s.is_empty() => self.uvs[index(s, self.uvs.len())?],
            _ if textured => return Err("missing texture coordinates"),
            _ => Vec2::ZERO,
        };
        if let Some(normal) = parts.next() {
            index(normal, self.normals)?;
        } else if token.ends_with('/') {
            return Err("incomplete OBJ face reference");
        }
        if parts.next().is_some() {
            return Err("invalid OBJ face reference");
        }
        Ok(Vertex {
            position,
            uv,
            colour,
        })
    }
}

async fn parse_library(files: &mut Resources<'_>, name: &str) -> Result<Arc<Library>> {
    let bytes = files.read(name).await?;
    let mut library = Library::new();
    for line in lines(&bytes)? {
        let (key, value) = line?;
        if key == "newmtl" {
            if value.is_empty() || value.len() > 128 {
                return Err("invalid material name");
            }
            if library.len() >= MATERIALS - 1 {
                return Err("too many materials");
            }
            library.push((
                value.to_owned(),
                Material {
                    team: value.eq_ignore_ascii_case("team"),
                    ..Material::default()
                },
            ));
            continue;
        }
        if !matches!(key, "Kd" | "map_Kd" | "d" | "Tr") {
            continue;
        }
        let (_, m) = library.last_mut().ok_or("missing newmtl")?;
        match key {
            "Kd" => {
                let rgb = vector(&mut value.split_whitespace())?;
                if rgb.min_element() < 0. || rgb.max_element() > 1. {
                    return Err("invalid diffuse colour");
                }
                m.colour = rgb.extend(m.colour.w);
            }
            "map_Kd" => {
                if m.texture.is_some() {
                    return Err("duplicate diffuse map");
                }
                m.texture = Some(Texture {
                    image: files.image(value).await?,
                    wrap: [Wrap::Repeat; 2],
                });
                m.alpha = Alpha::Blend;
            }
            "d" | "Tr" => {
                let opacity = number(value)?;
                if !(0.0..=1.0).contains(&opacity) {
                    return Err("invalid opacity");
                }
                m.colour.w = if key == "Tr" { 1.0 - opacity } else { opacity };
                m.alpha = Alpha::Blend;
            }
            _ => unreachable!(),
        }
    }
    Ok(Arc::new(library))
}

// Different models may refer to a single, potentially large material
// library. Parse it at most once per pack, including on failure.
async fn materials(
    files: &mut Resources<'_>,
    mesh: &mut Mesh,
    ids: &mut BTreeMap<String, usize>,
    name: &str,
) -> Result<()> {
    if extension(name) != "mtl" {
        return Err("expected a local MTL file");
    }
    let key = name.to_ascii_lowercase();
    let library = if let Some(result) = files.libraries.get(&key) {
        result.clone()?
    } else {
        let result = parse_library(files, name).await;
        files.libraries.insert(key, result.clone());
        result?
    };
    for (name, material) in library.iter() {
        let at = mesh.add_material(material.clone())?;
        if ids.insert(name.clone(), at).is_some() {
            return Err("duplicate material name");
        }
    }
    Ok(())
}

pub(super) async fn load(files: &mut Resources<'_>, bytes: &[u8]) -> Result<Mesh> {
    let mut mesh = Mesh::default();
    let mut material = mesh.add_material(Material::default())?;
    let mut ids = BTreeMap::new();
    let mut attrs = Attributes::default();
    let mut libraries = 0;
    for line in lines(bytes)? {
        let (key, value) = line?;
        let mut parts = value.split_whitespace();
        match key {
            "v" => {
                let mut pos = vector(&mut parts)?;
                let colour = match parts.clone().count() {
                    0 => Vec4::ONE,
                    1 => {
                        pos /= number(parts.next().unwrap())?;
                        if !pos.is_finite() {
                            return Err("invalid homogeneous vertex");
                        }
                        Vec4::ONE
                    }
                    3 => vector(&mut parts)?.extend(1.0),
                    _ => return Err("unsupported vertex fields"),
                };
                attrs.vertices.push((pos, colour));
            }
            "vt" => {
                let u = number(parts.next().ok_or("missing texture coordinate")?)?;
                let v = number(parts.next().unwrap_or("0"))?;
                // OBJ V runs bottom to top.
                attrs.uvs.push(Vec2::new(u, 1.0 - v));
            }
            "vn" => {
                vector(&mut parts)?;
                attrs.normals += 1;
            }
            "mtllib" => {
                libraries += 1;
                if libraries > 16 {
                    return Err("too many material libraries");
                }
                materials(files, &mut mesh, &mut ids, value).await?;
            }
            "usemtl" => {
                material = *ids.get(value).ok_or("unknown OBJ material")?;
            }
            "f" => {
                let textured = mesh.materials[material].texture.is_some();
                let mut vertices = parts.map(|p| attrs.vertex(p, textured));
                let mut next = || vertices.next().ok_or("face needs three vertices")?;
                let a = next()?;
                let b = next()?;
                let mut c = next()?;
                mesh.push(files, [a, b, c], material)?;
                for d in vertices {
                    let d = d?;
                    mesh.push(files, [a, c, d], material)?;
                    c = d;
                }
            }
            // Groups, smoothing, object names and other non-face data.
            _ => {}
        }
        if attrs.vertices.len() + attrs.uvs.len() + attrs.normals > 3 * super::TRIANGLES * 3 {
            return Err("too many OBJ attributes");
        }
    }
    Ok(mesh)
}
