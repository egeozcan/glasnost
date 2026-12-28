//! Small, faceted vehicles built from stacked rings and flat wings.

use std::{collections::BTreeMap, fmt::Write, fs, io, path::Path};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;

type Point = [f32; 3];
type Triangle = [Point; 3];
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Finish {
    Hull,
    Shadow,
    Team,
    Trim,
    Glass,
    Lamp,
    Steel,
    Jet,
}

use Finish::*;

impl Finish {
    fn surface(self) -> (&'static str, [u8; 3]) {
        match self {
            Hull => ("porcelain", [150, 182, 205]),
            Shadow => ("charcoal", [4, 9, 16]),
            Team => ("team", [255, 255, 255]),
            Trim => ("copper", [250, 68, 6]),
            Glass => ("glass", [3, 30, 43]),
            Lamp => ("gold", [255, 187, 52]),
            Steel => ("steel", [62, 82, 99]),
            Jet => ("ion", [8, 233, 238]),
        }
    }
}

#[derive(Default)]
struct Model(BTreeMap<Finish, Vec<Triangle>>);

impl Model {
    fn face(&mut self, finish: Finish, vertices: &[Point]) {
        for edge in vertices[1..].windows(2) {
            self.0
                .entry(finish)
                .or_default()
                .push([vertices[0], edge[0], edge[1]]);
        }
    }

    /// The rings give the height, width, length and finish at each step.
    fn shell(&mut self, x: f32, z: f32, rings: &[(f32, f32, f32, Finish)]) {
        let mut last = None::<[Point; 8]>;
        for &(y, width, length, finish) in rings {
            let (w, h) = (width / 2., length / 2.);
            let c = 0.46 * w.min(h);
            let ring = [
                [-w + c, -h],
                [w - c, -h],
                [w, -h + c],
                [w, h - c],
                [w - c, h],
                [-w + c, h],
                [-w, h - c],
                [-w, -h + c],
            ]
            .map(|[a, b]| [x + a, y, z + b]);
            if let Some(bottom) = last {
                for j in 0..8 {
                    let i = (j + 1) % 8;
                    self.face(finish, &[bottom[i], bottom[j], ring[j], ring[i]]);
                }
            } else {
                self.face(finish, &ring);
            }
            last = Some(ring);
        }
        let mut lid = last.unwrap();
        lid.reverse();
        self.face(rings.last().unwrap().3, &lid);
    }

    fn panel(&mut self, [x, y, z]: Point, [w, h, d]: Point, m: Finish) {
        self.shell(x, z, &[(y, w, d, m), (y + h, w, d, m)]);
    }
}

fn foil() -> Model {
    let mut m = Model::default();
    m.shell(
        0.,
        0.,
        &[
            (0., 3.8, 7.2, Shadow),
            (0.9, 6.6, 9.3, Shadow),
            (1.5, 6.6, 9.4, Glass),
            (2.2, 5.45, 8.5, Hull),
            (2.45, 3.8, 7.7, Hull),
        ],
    );
    m.shell(
        0.,
        -0.8,
        &[
            (2.4, 3.8, 5.3, Shadow),
            (2.68, 3.85, 5.1, Shadow),
            (3.6, 2.4, 3.1, Glass),
            (3.72, 1.8, 2.7, Jet),
        ],
    );
    for s in [-1., 1.] {
        let x = 3.1 * s;
        m.shell(
            x,
            -0.05,
            &[
                (0.25, 1.38, 8.25, Shadow),
                (1., 2.25, 10.1, Shadow),
                (1.42, 2.25, 10.1, Trim),
                (2.28, 1.5, 9.38, Team),
                (2.52, 1., 7.6, Team),
            ],
        );
        m.panel([x, 2.5, 2.3], [0.96, 0.08, 0.6], Hull);
        m.panel([x, 2.5, 1.54], [0.96, 0.08, 0.26], Hull);
        m.panel([x, 1.11, 5.05], [1.5, 0.4, 0.15], Jet);
        m.panel([1.13 * s, 1.2, -4.75], [1.8, 1., 0.65], Jet);
    }
    m.shell(
        0.,
        3.45,
        &[(2.3, 1.65, 2.28, Team), (2.73, 0.91, 1.81, Team)],
    );
    m
}

fn pincer() -> Model {
    let mut m = Model::default();
    m.shell(
        0.,
        -0.25,
        &[
            (0.5, 4.2, 6., Shadow),
            (1.92, 5.3, 6.8, Glass),
            (2.25, 5.1, 6.5, Hull),
        ],
    );
    m.shell(
        0.,
        -0.68,
        &[
            (2.22, 5., 4.85, Shadow),
            (2.64, 4.6, 4.6, Shadow),
            (3.9, 3.1, 3.2, Team),
            (4.18, 2.8, 3.1, Team),
        ],
    );
    m.panel([0., 4.15, -1.], [1.8, 0.24, 1.5], Glass);
    m.panel([0., 4.33, -0.74], [1.44, 0.2, 0.4], Jet);
    for s in [-1., 1.] {
        m.shell(
            3. * s,
            0.,
            &[
                (0., 1.75, 6.7, Shadow),
                (0.77, 2., 8.55, Shadow),
                (1.88, 2., 8.35, Shadow),
                (2.3, 1.66, 6.4, Team),
            ],
        );
        for j in 0..3 {
            m.panel(
                [3. * s, 2.28, -2.62 + j as f32 * 0.72],
                [1.36, 0.18, 0.33],
                Steel,
            );
        }
        m.panel([3. * s, 2.28, 2.55], [1.45, 0.14, 0.67], Lamp);
        let x = 1.28 * s;
        m.panel([x, 2.85, 2.9], [0.8, 0.82, 4.9], Steel);
        m.panel([x, 2.64, 5.4], [1.15, 1.3, 2.], Trim);
        m.panel([x, 2.88, 6.44], [0.77, 0.86, 0.25], Shadow);
    }
    m
}

fn sweep() -> Model {
    let mut m = Model::default();
    for s in [-1., 1.] {
        let a = [s * 0.6, 1.02, 3.5];
        let b = [s * 6., 1.3, -4.38];
        let c = [s * 0.5, 1.16, -2.63];
        let d = [s * 2., 0.4, -1.3];
        let e = [s * 5.2, 1.92, -3.3];
        m.face(Hull, &[a, c, e]);
        m.face(Team, &[c, b, e]);
        m.face(Team, &[a, e, b]);
        m.face(Shadow, &[a, b, d]);
        m.face(Glass, &[c, d, b]);
        m.face(Shadow, &[a, d, c]);
        m.face(
            Trim,
            &[
                [s * 3., 1.2, -3.72],
                [s * 4., 3.5, -4.75],
                [s * 4.8, 1.4, -3.83],
            ],
        );
        m.panel([s * 2.7, 0.74, -3.56], [1., 0.78, 1.05], Jet);
    }
    m.shell(
        0.,
        0.1,
        &[
            (0., 1.9, 9.3, Shadow),
            (1., 2.77, 11.44, Glass),
            (1.64, 1.17, 10.85, Team),
        ],
    );
    m.shell(0., 1.85, &[(1.51, 1.6, 3.2, Glass), (2.3, 1.13, 2.3, Jet)]);
    m
}

fn obj(out: &Path, model: Model) -> io::Result<()> {
    let mut text = String::from("mtllib pincer.mtl\no Pincer\n");
    let mut library = String::new();
    for (finish, triangles) in model.0 {
        let (name, rgb) = finish.surface();
        let [r, g, b] = rgb.map(|c| f32::from(c) / 255.);
        writeln!(library, "newmtl {name}\nKd {r} {g} {b}").unwrap();
        writeln!(text, "usemtl {name}").unwrap();
        for tri in triangles {
            for [x, y, z] in tri {
                writeln!(text, "v {x} {y} {z}").unwrap();
            }
            text.push_str("f -3 -2 -1\n");
        }
    }
    fs::write(out.join("pincer.mtl"), library)?;
    fs::write(out.join("pincer.obj"), text)
}

/// Build two non-indexed triangle lists with interleaved position and
/// colour. The second list uses the owner's colour in game.
fn gltf(out: &Path, model: Model, binary: bool) -> io::Result<()> {
    let mut data = Vec::new();
    let mut accessors = Vec::new();
    let mut primitives = Vec::new();
    for team in [false, true] {
        let start = data.len();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for (&finish, triangles) in &model.0 {
            if (finish == Team) != team {
                continue;
            }
            for p in triangles.iter().flatten() {
                for i in 0..3 {
                    min[i] = min[i].min(p[i]);
                    max[i] = max[i].max(p[i]);
                    data.extend(p[i].to_le_bytes());
                }
                data.extend(finish.surface().1);
                data.push(255);
            }
        }
        let count = (data.len() - start) / 16;
        let i = accessors.len();
        accessors.push(json!({"bufferView":0,"byteOffset":start,"componentType":5126,"count":count,"type":"VEC3","min":min,"max":max}));
        accessors.push(json!({"bufferView":0,"byteOffset":start+12,"componentType":5121,"normalized":true,"count":count,"type":"VEC4"}));
        primitives
            .push(json!({"attributes":{"POSITION":i,"COLOR_0":i+1},"material":usize::from(team)}));
    }
    let mut doc = json!({
        "asset":{"version":"2.0","generator":"Glasnost example"},
        "scene":0, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
        "meshes":[{"primitives":primitives}],
        "materials":[{"name":"hull","doubleSided":true},{"name":"team","doubleSided":true}],
        "buffers":[{"byteLength":data.len()}],
        "bufferViews":[{"buffer":0,"byteLength":data.len(),"byteStride":16}],
        "accessors":accessors
    });
    if !binary {
        doc["buffers"][0]["uri"] = json!(format!(
            "data:application/octet-stream;base64,{}",
            STANDARD.encode(data)
        ));
        return fs::write(out.join("sweep.gltf"), doc.to_string());
    }
    let mut json = doc.to_string().into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut glb = b"glTF".to_vec();
    glb.extend(2u32.to_le_bytes());
    glb.extend(((28 + json.len() + data.len()) as u32).to_le_bytes());
    for (tag, chunk) in [(b"JSON", json), (b"BIN\0", data)] {
        glb.extend((chunk.len() as u32).to_le_bytes());
        glb.extend(tag);
        glb.extend(chunk);
    }
    fs::write(out.join("foil.glb"), glb)
}

pub(super) fn write(out: &Path) -> io::Result<()> {
    obj(out, pincer())?;
    gltf(out, foil(), true)?;
    gltf(out, sweep(), false)
}
