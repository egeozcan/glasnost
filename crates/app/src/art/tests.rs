//! Synthetic, local-only pack and mesh tests.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use glasnost_render::scene::Scene;
use glasnost_vfs::{MemSource, PickedFile};
use image::ImageFormat;
use pollster::block_on;
use serde_json::{Value, json};
use std::rc::Rc;

pub(crate) fn rgba_pixels(scene: &Scene, id: u32) -> Vec<[u8; 4]> {
    scene
        .rgb_indices(id)
        .unwrap()
        .iter()
        .zip(scene.images[id as usize].pixels())
        .map(|(&[r, g, b, _], &a)| [r, g, b, a])
        .collect()
}

pub(crate) fn picked(entries: Vec<(&str, Vec<u8>)>) -> Vfs {
    let mut vfs = Vfs::default();
    let mut files = vec![PickedFile {
        path: "glasnost-art/PACK.JSON".into(),
        source: Rc::new(MemSource(vec![])),
    }];
    files.extend(entries.into_iter().map(|(name, data)| PickedFile {
        path: format!("glasnost-art/{name}"),
        source: Rc::new(MemSource(data)),
    }));
    block_on(vfs.mount_install(files));
    vfs
}

pub(crate) fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    RgbaImage::from_pixel(w, h, image::Rgba(rgba))
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[test]
fn only_the_manifest_directory_supplies_resources() {
    let mut vfs = picked(vec![("a.bin", vec![8])]);
    let sibling = |file: &str| PickedFile {
        path: format!("GLASNOST-ART/{file}"),
        source: Rc::new(MemSource(vec![1])),
    };
    block_on(vfs.mount_install(vec![sibling("a.bin"), sibling("other.bin")]));
    let mut files = Resources::picked(&vfs).unwrap();
    assert_eq!(&**block_on(files.read("A.BIN")).unwrap(), &[8]);
    assert!(block_on(files.read("other.bin")).is_err());
    block_on(vfs.mount_install(vec![sibling("pack.json")]));
    let mut files = Resources::picked(&vfs).unwrap();
    assert!(
        block_on(files.read(MANIFEST))
            .unwrap_err()
            .contains("ambiguous")
    );
}

#[test]
fn flat_names_case_collisions_and_input_limits() {
    let mut vfs = picked(vec![
        ("a.bin", vec![4]),
        ("B.bin", vec![8]),
        ("b.BIN", vec![9]),
        ("deep/more.bin", vec![1]),
        ("a%2fb.bin", vec![5]),
    ]);
    // No bytes need to be allocated or read to reject this entry.
    block_on(vfs.mount_install(vec![PickedFile {
        path: "glasnost-art/huge.bin".into(),
        source: Rc::new(glasnost_vfs::source::Unopened(8 * 1024 * 1024 + 1)),
    }]));
    let mut files = Resources::picked(&vfs).unwrap();
    let first = block_on(files.read("A.BIN")).unwrap();
    assert_eq!(&**first, &[4]);
    assert!(Arc::ptr_eq(&first, &block_on(files.read("a.bin")).unwrap()));
    for invalid in [
        "/a.bin",
        r"..\a.bin",
        "a%2fb.bin",
        "deep/more.bin",
        "C:a.bin",
        "./a.bin",
        "../a.bin",
        "file:a.bin",
        "https://example.test/a.bin",
        "a.bin\n",
        ".hidden",
        "a.bin.",
    ] {
        assert!(!valid_name(invalid), "{invalid}");
        assert!(block_on(files.read(invalid)).is_err());
    }
    assert!(
        block_on(files.read("B.BIN"))
            .unwrap_err()
            .contains("ambiguous")
    );
    assert!(
        block_on(files.read("huge.bin"))
            .unwrap_err()
            .contains("size")
    );
}

#[test]
fn image_limits_apply_before_expansion_and_format_must_match() {
    let vfs = picked(vec![
        ("high.png", png(1, 4097, [200; 4])),
        ("wrong.webp", png(1, 1, [200; 4])),
        ("fine.PNG", png(1, 1, [1, 7, 9, 83])),
    ]);
    let mut files = Resources::picked(&vfs).unwrap();
    assert!(block_on(files.image("high.png")).is_err());
    assert!(block_on(files.image("wrong.webp")).is_err());
    let a = block_on(files.image("fine.png")).unwrap();
    assert_eq!(a.as_raw(), &[1, 7, 9, 83]);
    assert!(Arc::ptr_eq(&a, &block_on(files.image("FINE.PNG")).unwrap()));
    assert!(
        files
            .decode(&png(2049, 2048, [0; 4]), ImageFormat::Png)
            .is_err()
    );
}

#[test]
fn sheet_and_triangle_limits_preserve_previous_entries() {
    let grid = || serde_json::from_value(json!({"sprite":"a.shp","file":"a.png"})).unwrap();
    let mut remaining = 5;
    let small = Arc::new(RgbaImage::new(1, 1));
    let large = Arc::new(RgbaImage::new(2, 2));
    let first = Sheet::new(0, None, 1, large.clone(), 1, grid(), 1, &mut remaining).unwrap();
    assert!(Sheet::new(1, None, 2, large, 1, grid(), 1, &mut remaining).is_err());
    assert!(Sheet::new(2, None, 3, small, 1, grid(), 1, &mut remaining).is_ok());
    assert_eq!(first.cell(0), Some(0));
    assert_eq!(remaining, 0);

    let one = b"v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    let vfs = picked(vec![("a.obj", one.to_vec()), ("b.obj", one.to_vec())]);
    let mut files = Resources::picked(&vfs).unwrap();
    files.triangles = 1;
    let first = block_on(mesh::load(&mut files, "a.obj")).unwrap();
    assert!(
        block_on(mesh::load(&mut files, "b.obj"))
            .unwrap_err()
            .contains("triangle limit")
    );
    assert_eq!(first.triangles.len(), 1);
    assert_eq!(files.triangles, 0);
}

#[test]
fn native_picks_are_lazy_flat_and_shareable() {
    let root = std::env::temp_dir().join(format!("glasnost-art-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let dir = root.join("GLASNOST-art");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("pack.json"), b"{}").unwrap();
    std::fs::write(dir.join("present.obj"), b"original").unwrap();
    std::fs::write(root.join("absent.obj"), b"top").unwrap();
    std::fs::create_dir(dir.join("nested")).unwrap();
    std::fs::write(dir.join("nested/deep.obj"), b"deep").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("absent.obj"), dir.join("link.obj")).unwrap();
    let mut vfs = Vfs::default();
    let picked = crate::files::native_files(&root).unwrap();
    assert!(
        picked
            .iter()
            .filter(|f| f.path.contains('/'))
            .all(|f| f.source.shared().is_some())
    );
    block_on(vfs.mount_install(picked));
    let mut files = Resources::picked(&vfs).unwrap();
    assert_eq!(&**block_on(files.read("present.obj")).unwrap(), b"original");
    assert!(block_on(files.read("absent.obj")).is_err());
    assert!(block_on(files.read("deep.obj")).is_err());
    assert!(block_on(files.read("link.obj")).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

fn model(mesh: Arc<mesh::Mesh>) -> Model {
    Model {
        id: 0,
        layer: None,
        entry: 1,
        mesh,
        turret: None,
        barrel: None,
        turret_offset: [0.0; 3],
        barrel_offset: [0.0; 3],
        size: 45,
        yaw: 0.0,
        shadow: true,
        ground_anchor: false,
        max_scale: 1,
    }
}

#[test]
fn obj_relative_indices_materials_textures_and_invalid_references() {
    let obj = b"mtllib cabin.mtl\nv -1 0 0\nv -1 0 2\nv 1 0 2\nv 1 0 0\n\
                vt 0 0\nvn 0 1 0\nusemtl sky\nf -4/1/1 -3/1/1 -2/1/1 -1/1/1 # fan";
    let vfs = picked(vec![
        ("cabin.obj", obj.to_vec()),
        (
            "hatch.obj",
            b"mtllib CABIN.MTL\nv 0 0 0\nv 1 0 0\nv 0 0 2\nf 1 2 3".to_vec(),
        ),
        (
            "CABIN.mtl",
            b"newmtl sky\nKd 1 1 1\nmap_Kd ink.png".to_vec(),
        ),
        ("ink.png", png(1, 1, [0, 80, 254, 123])),
    ]);
    let mut files = Resources::picked(&vfs).unwrap();
    let m = model(block_on(mesh::load(&mut files, "CABIN.OBJ")).unwrap());
    assert_eq!(m.mesh.triangles.len(), 2);
    let library = files.libraries["cabin.mtl"].clone().unwrap();
    assert!(block_on(mesh::load(&mut files, "hatch.obj")).is_ok());
    assert!(Arc::ptr_eq(
        &library,
        files.libraries["cabin.mtl"].as_ref().unwrap()
    ));
    let mut cache = Poses::default();
    let mut scene = Scene::default();
    let pose = cache.get(&mut scene, &m, 0).unwrap();
    let rgba = rgba_pixels(&scene, pose.body.0);
    assert!(
        rgba.iter()
            .any(|&[r, g, b, a]| r == 0 && b > g && g > 0 && a == 123)
    );
    for bad in [
        "f 1 2 4",
        "f 0 1 2",
        "f 1 -4 -1",
        "f 1/1 2 3",
        "f 1 2 3//1",
        "f 1 2",
        "f 1 1 1",
        "f 1 2 4294967299",
        "f 1 2 3/",
        "mtllib ../cabin.mtl\nf 1 2 3",
        "usemtl unknown\nf 1 2 3",
    ] {
        let vfs = picked(vec![(
            "bad.obj",
            format!("v 0 0 0\nv 1 0 0\nv 0 0 1\n{bad}").into_bytes(),
        )]);
        let mut files = Resources::picked(&vfs).unwrap();
        assert!(
            block_on(mesh::load(&mut files, "bad.obj")).is_err(),
            "{bad}"
        );
    }
}

// Three vertices, interleaved normalized UVs and vertex colours, then
// indices. Both a view offset and an accessor offset are exercised.
pub(crate) fn triangle(width: usize) -> (Value, Vec<u8>) {
    let mut data = vec![0; 4];
    for [x, y, z] in [[0f32, 0., 0.], [1., 0., 0.], [0., 0., 2.]] {
        for v in [x, y, z] {
            data.extend(v.to_le_bytes());
        }
        data.extend([0, 255, 0, 0, 32, 64, 255, 255]);
    }
    for i in [0u32, 1, 2] {
        data.extend(&i.to_le_bytes()[..width]);
    }
    let code = match width {
        1 => 5121,
        2 => 5123,
        _ => 5125,
    };
    let json = json!({
        "asset":{"version":"2.0"},"scene":1,"scenes":[{"nodes":[]},{"nodes":[0]}],
        "nodes":[{"translation":[5,8,2],"children":[1]},
          {"scale":[2,1,1],"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1,"COLOR_0":2},"indices":3}]}],
        "buffers":[{"byteLength":data.len(),"uri":"LOCAL.BIN"}],
        "bufferViews":[{"buffer":0,"byteOffset":4,"byteLength":60,"byteStride":20},
                       {"buffer":0,"byteOffset":64,"byteLength":3*width}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"},
          {"bufferView":0,"byteOffset":12,"componentType":5121,"normalized":true,"count":3,"type":"VEC2"},
          {"bufferView":0,"byteOffset":16,"componentType":5121,"normalized":true,"count":3,"type":"VEC4"},
          {"bufferView":1,"componentType":code,"count":3,"type":"SCALAR"}]
    });
    (json, data)
}

pub(crate) fn glb(mut doc: Value, mut data: Vec<u8>) -> Vec<u8> {
    doc["buffers"][0].as_object_mut().unwrap().remove("uri");
    let mut json = doc.to_string().into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    while !data.len().is_multiple_of(4) {
        data.push(0);
    }
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2u32.to_le_bytes());
    bytes.extend(((28 + json.len() + data.len()) as u32).to_le_bytes());
    for (tag, chunk) in [(b"JSON", json), (b"BIN\0", data)] {
        bytes.extend((chunk.len() as u32).to_le_bytes());
        bytes.extend(tag);
        bytes.extend(chunk);
    }
    bytes
}

fn read(doc: &Value, data: Vec<u8>) -> Result<Arc<mesh::Mesh>> {
    let vfs = picked(vec![
        ("test.gltf", doc.to_string().into_bytes()),
        ("local.bin", data),
    ]);
    block_on(mesh::load(
        &mut Resources::picked(&vfs).unwrap(),
        "test.gltf",
    ))
}

#[test]
fn gltf_glb_scenes_transforms_offsets_strides_and_all_unsigned_indices() {
    for width in [1, 2, 4] {
        let (mut doc, data) = triangle(width);
        let glb = glb(doc.clone(), data.clone());
        let local = read(&doc, data.clone()).unwrap();
        doc["buffers"][0]["uri"] = json!(format!(
            "data:application/gltf-buffer;base64,{}",
            STANDARD.encode(&data)
        ));
        let vfs = picked(vec![
            ("embedded.gltf", doc.to_string().into_bytes()),
            ("test.glb", glb),
        ]);
        let mut files = Resources::picked(&vfs).unwrap();
        let embedded = block_on(mesh::load(&mut files, "embedded.gltf")).unwrap();
        let binary = block_on(mesh::load(&mut files, "test.glb")).unwrap();
        for m in [local, embedded, binary] {
            assert_eq!(m.triangles.len(), 1);
            let [a, b, c] = m.triangles[0].vertices;
            // Parent translation cancels under normalization, child X
            // scaling makes the two originally unequal legs the same.
            assert!((b.position.x - c.position.z).abs() < 0.0001);
            assert!(a.position.x < 0. && a.position.z < 0.);
            assert_eq!(a.uv.to_array(), [0., 1.]);
            assert_eq!(a.colour.to_array(), [32. / 255., 64. / 255., 1., 1.]);
        }
    }
}

#[test]
fn gltf_samples_distinct_texels_from_local_and_embedded_images() {
    let (mut doc, mut data) = triangle(2);
    // Interpolate U from 0 to 1. V is 1 at all vertices, so CLAMP_TO_EDGE
    // must sample the bottom row even at the edge of the texture.
    data[4 + 20 + 12] = 255;
    let texels = RgbaImage::from_fn(2, 2, |x, y| {
        image::Rgba(match (x, y) {
            (_, 0) => [0, 0, 255, 255],
            (0, _) => [255, 0, 0, 255],
            _ => [0, 255, 0, 128],
        })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    texels.write_to(&mut out, ImageFormat::Png).unwrap();
    let png = out.into_inner();
    doc["samplers"] = json!([{"wrapT":33071}]);
    doc["textures"] = json!([{"source":0,"sampler":0}]);
    doc["materials"] =
        json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}},"alphaMode":"BLEND"}]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    for uri in [
        "ink.png".to_owned(),
        format!("data:image/png;base64,{}", STANDARD.encode(&png)),
    ] {
        doc["images"] = json!([{"uri":uri}]);
        let vfs = picked(vec![
            ("test.gltf", doc.to_string().into_bytes()),
            ("local.bin", data.clone()),
            ("INK.PNG", png.clone()),
        ]);
        let mut files = Resources::picked(&vfs).unwrap();
        let m = model(block_on(mesh::load(&mut files, "test.gltf")).unwrap());
        let mut scene = Scene::default();
        let pose = Poses::default().get(&mut scene, &m, 0).unwrap();
        let rgba = rgba_pixels(&scene, pose.body.0);
        assert!(rgba.iter().any(|&[r, g, _, a]| r > 0 && g == 0 && a == 255));
        assert!(rgba.iter().any(|&[r, g, _, a]| r == 0 && g > 0 && a == 128));
        assert!(rgba.iter().all(|p| p[2] == 0));
    }
}

#[test]
fn glb_texture_from_buffer_view_and_masked_nonindexed_primitive() {
    let (mut doc, mut data) = triangle(4);
    let pixel = png(1, 1, [3, 4, 255, 80]);
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer":0,"byteOffset":data.len(),"byteLength":pixel.len()}));
    data.extend(pixel);
    doc["buffers"][0]["byteLength"] = json!(data.len());
    doc["images"] = json!([{"bufferView":2,"mimeType":"image/png"}]);
    doc["textures"] = json!([{"source":0}]);
    doc["materials"] =
        json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}},"alphaMode":"MASK"}]);
    let p = doc["meshes"][0]["primitives"][0].as_object_mut().unwrap();
    p.remove("indices");
    p.insert("material".into(), json!(0));
    let vfs = picked(vec![("masked.glb", glb(doc, data))]);
    let m = model(
        block_on(mesh::load(
            &mut Resources::picked(&vfs).unwrap(),
            "masked.glb",
        ))
        .unwrap(),
    );
    let mut cache = Poses::default();
    let mut scene = Scene::default();
    for _ in 0..2 {
        assert!(cache.get(&mut scene, &m, 0).is_none());
        assert!(
            scene.images.is_empty(),
            "no partial image or orphaned shadow"
        );
    }
}

#[test]
fn gltf_invalid_graphs_buffers_geometry_and_uris_fail_locally() {
    let (doc, data) = triangle(4);
    for (path, value) in [
        ("/asset/version", json!("1.0")),
        ("/nodes/0/children", json!([0])),
        ("/nodes/0/children", json!([1, 1])),
        ("/nodes/0/children", json!([3])),
        ("/scene", json!(2)),
        ("/buffers/0/uri", json!("../local.bin")),
        ("/buffers/0/uri", json!("https://example.test/local.bin")),
        ("/bufferViews/0/byteOffset", json!(u64::MAX)),
        ("/bufferViews/0/byteStride", json!(8)),
        ("/accessors/0/count", json!(u32::MAX)),
        ("/accessors/0/byteOffset", json!(u64::MAX)),
        ("/meshes/0/primitives/0/indices", json!(44)),
        ("/nodes/1/scale", json!([0, 0, 0])),
    ] {
        let mut bad = doc.clone();
        let target = bad.pointer_mut(path);
        if let Some(t) = target {
            *t = value;
        } else {
            bad["accessors"][0]["byteOffset"] = value;
        }
        assert!(read(&bad, data.clone()).is_err(), "{path}");
    }
    for (path, value) in [("mode", json!(5)), ("targets", json!([{}]))] {
        let mut bad = doc.clone();
        bad["meshes"][0]["primitives"][0][path] = value;
        assert!(read(&bad, data.clone()).is_err());
    }
    let mut bad = doc.clone();
    bad["extensionsRequired"] = json!(["KHR_draco_mesh_compression"]);
    assert!(read(&bad, data.clone()).is_err());
    let mut bad = doc.clone();
    bad["accessors"][0]["sparse"] = json!({});
    assert!(read(&bad, data.clone()).is_err());
    let mut beyond = data.clone();
    beyond[64] = 3;
    assert!(read(&doc, beyond).is_err());
    let mut nan = data.clone();
    nan[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(read(&doc, nan).is_err());
    let mut deep = doc.clone();
    let mut nodes: Vec<_> = (0..65).map(|i| json!({"children":[i+1]})).collect();
    nodes.push(json!({"mesh":0}));
    deep["nodes"] = json!(nodes);
    assert!(read(&deep, data.clone()).is_err());
    let mut broken = glb(doc, data);
    broken[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    for length in [0, 4, 8, 12, 16, broken.len() - 1, broken.len()] {
        let vfs = picked(vec![("bad.glb", broken[..length].to_vec())]);
        assert!(block_on(mesh::load(&mut Resources::picked(&vfs).unwrap(), "bad.glb")).is_err());
    }
}

#[test]
fn malformed_records_leave_neighbours_deserializable() {
    let pack = manifest(
        br#"{"version":1,"entries":[
        {"file":"a.glb","model":"a","yaw":1e9999},
        {"file":"a.obj","file":"b.obj","model":"b"},
        {"file":"ok.webp","icon":"c"}
    ]}"#,
    )
    .unwrap();
    let valid = pack
        .entries
        .iter()
        .map(|v| serde_json::from_str::<Entry>(v.get()).is_ok())
        .collect::<Vec<_>>();
    assert_eq!(valid, [false, false, true]);
    assert!(manifest(b"{\"entries\":[").is_err());
    let vfs = Vfs::default();
    assert!(Resources::picked(&vfs).is_none());
}

#[test]
fn same_geometry_has_the_right_size_and_orientation_for_every_entry() {
    let obj = b"v -1 0 0\nv 1 0 0\nv 0 1 3\nv 0 0 3\nf 1 2 3\nf 1 2 4\n";
    let vfs = picked(vec![("a.obj", obj.to_vec())]);
    let first =
        model(block_on(mesh::load(&mut Resources::picked(&vfs).unwrap(), "a.obj")).unwrap());
    let rotated = Model {
        id: 1,
        yaw: 90.,
        ..first.clone()
    };
    let bigger = Model {
        id: 2,
        size: 117,
        ..first.clone()
    };
    let mut scene = Scene::default();
    let mut poses = Poses::default();
    let mut draw = |model: &Model, heading| {
        let p = poses.get(&mut scene, model, heading).unwrap();
        rgba_pixels(&scene, p.body.0)
    };
    let original = draw(&first, 0);
    assert_ne!(original, draw(&rotated, 0));
    assert_eq!(draw(&first, 16384), draw(&rotated, 0));
    assert!(draw(&bigger, 0).len() > original.len());
    for facing in 0..32 {
        draw(&first, facing * 2048);
    }
    // 32 body + colour + shadow sets, plus one of each for two other entries.
    assert_eq!(scene.images.len(), 34 * 3);
}

#[test]
fn v2_manifest_scale_admission_per_cell_divisibility_and_v1_rejection() {
    // v1 rejects scale on sprite/model/icon; v2 accepts scale 1..=4.
    let v1_manifest = manifest(br#"{"version":1,"entries":[]}"#).unwrap();
    assert_eq!(v1_manifest.version, 1);
    let v2_manifest = manifest(br#"{"version":2,"entries":[]}"#).unwrap();
    assert_eq!(v2_manifest.version, 2);
    assert!(manifest(br#"{"version":3,"entries":[]}"#).is_err());

    let grid_s2 = || -> sheet::Grid {
        serde_json::from_value(json!({"sprite":"a.shp","file":"a.png","scale":2})).unwrap()
    };
    let img4 = Arc::new(RgbaImage::new(4, 4));
    let mut rem = 100_000;
    // v1 must reject scale > 1.
    assert!(Sheet::new(0, None, 1, img4.clone(), 1, grid_s2(), 1, &mut rem).is_err());
    // v2 accepts scale 2 with divisible cell size.
    let hd = Sheet::new(0, None, 1, img4.clone(), 1, grid_s2(), 2, &mut rem).unwrap();
    assert_eq!(hd.scale, 2);
    assert_eq!(hd.physical_size, (4, 4));
    assert_eq!(hd.logical_size, (2, 2));

    // Per-cell divisibility invariant: 6x2 image with 2 columns has 3x2 physical cells,
    // which is NOT divisible by scale 2, so it must be rejected before Frames::get.
    let bad_cell_grid: sheet::Grid = serde_json::from_value(
        json!({"sprite":"b.shp","file":"b.png","columns":2,"rows":1,"scale":2}),
    )
    .unwrap();
    let img6x2 = Arc::new(RgbaImage::new(6, 2));
    assert!(Sheet::new(1, None, 2, img6x2, 2, bad_cell_grid, 2, &mut rem).is_err());

    // Logical 512px cap: 1024x1024 single-cell sheet at scale 2 (logical 512x512) succeeds on v2,
    // while 1026x1026 at scale 2 (logical 513x513) is rejected.
    let mut big_rem = 32 * 1024 * 1024;
    let ok_grid = || -> sheet::Grid {
        serde_json::from_value(json!({"sprite":"c.shp","file":"c.png","scale":2})).unwrap()
    };
    let ok_sheet = Sheet::new(
        2,
        None,
        3,
        Arc::new(RgbaImage::new(1024, 1024)),
        1,
        ok_grid(),
        2,
        &mut big_rem,
    )
    .unwrap();
    assert_eq!(ok_sheet.logical_size, (512, 512));
    assert_eq!(ok_sheet.physical_size, (1024, 1024));
    assert!(
        Sheet::new(
            3,
            None,
            4,
            Arc::new(RgbaImage::new(1026, 1026)),
            1,
            ok_grid(),
            2,
            &mut big_rem,
        )
        .is_err()
    );

    // Standalone EffectGrid shares the exact per-cell divisibility rule and scale byte caps.
    let bad_effect: EffectGrid =
        serde_json::from_value(json!({"file":"fx.png","columns":2,"rows":1,"scale":2})).unwrap();
    assert_eq!(bad_effect.max_bytes(), Ok(EffectGrid::HD_MAX_BYTES));
    assert!(bad_effect.decode(&png(6, 2, [255, 0, 0, 255])).is_err());
    let ok_effect: EffectGrid =
        serde_json::from_value(json!({"file":"fx.png","columns":2,"rows":1,"scale":2})).unwrap();
    let fx = ok_effect.decode(&png(8, 4, [255, 0, 0, 255])).unwrap();
    assert_eq!(fx.scale, 2);
    assert_eq!(fx.physical_size, (4, 4));
    assert_eq!(fx.logical_size, (2, 2));
    let effect_1x: EffectGrid =
        serde_json::from_value(json!({"file":"fx.png","columns":1,"rows":1})).unwrap();
    assert_eq!(effect_1x.max_bytes(), Ok(EffectGrid::MAX_BYTES));
    let effect_bad_scale: EffectGrid =
        serde_json::from_value(json!({"file":"fx.png","columns":1,"rows":1,"scale":5})).unwrap();
    assert!(effect_bad_scale.max_bytes().is_err());
}

#[test]
fn explicit_null_scale_is_rejected_in_v1_and_v2() {
    for version in [1u32, 2] {
        for entry in [
            json!({"model":"TANK","file":"tank.glb","scale":null}),
            json!({"icon":"TANK","file":"tank.png","scale":null}),
            json!({"sprite":"TANK.SHP","file":"tank.png","scale":null}),
        ] {
            let bytes = json!({"version":version,"entries":[entry]}).to_string();
            assert!(
                package_entries(bytes.as_bytes()).is_err(),
                "version {version} must reject null scale: {entry}"
            );
            assert!(
                serde_json::from_value::<Entry>(entry.clone()).is_err(),
                "Entry must reject null scale: {entry}"
            );
        }
    }
    assert!(
        serde_json::from_value::<sheet::Grid>(
            json!({"sprite":"TANK.SHP","file":"tank.png","scale":null})
        )
        .is_err()
    );
}
