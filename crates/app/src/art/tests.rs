//! Synthetic, local-only pack and mesh tests.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use glasnost_render::scene::Scene;
use glasnost_vfs::{MemSource, PickedFile};
use image::ImageFormat;
use mesh::rig::{EVALUATED_NODES, EVALUATED_SWEEP_TRIS};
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
    let size = 45;
    let s2 = (size + 2) as usize;
    Model {
        id: 0,
        layer: None,
        entry: 1,
        mesh,
        prepared_rest: None,
        turret: None,
        barrel: None,
        turret_offset: [0.0; 3],
        barrel_offset: [0.0; 3],
        rig: None,
        rig_centre: [0.0; 3],
        rig_inv_span: 1.0,
        animations: ModelAnimations::default(),
        size,
        yaw: 0.0,
        shadow: true,
        ground_anchor: false,
        max_scale: 1,
        raster_origin: size as i32 + 1,
        max_body_w_1x: s2,
        max_body_h_1x: s2,
        max_shadow_w_1x: s2,
        max_shadow_h_1x: s2,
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

#[test]
fn sample_time_handles_zero_duration_and_exact_endpoint() {
    assert_eq!(sample_time(0, 12, 0.0), 0.0);
    assert_eq!(sample_time(11, 12, 0.0), 0.0);
    assert_eq!(sample_time(0, 12, 1.5), 0.0);
    assert_eq!(sample_time(11, 12, 1.5), 1.5);
    assert_eq!(sample_time(20, 12, 1.5), 1.5);
    assert!((sample_time(1, 3, 2.0) - 1.0).abs() < 1e-6);
}

#[test]
fn decode_mod_image_checks_header_bounds_and_format() {
    let ok = png(4, 3, [10, 20, 30, 255]);
    let img = decode_mod_image(&ok, ImageFormat::Png, 12, 4).unwrap();
    assert_eq!(img.dimensions(), (4, 3));
    assert!(decode_mod_image(&ok, ImageFormat::Png, 11, 4).is_err());
    assert!(decode_mod_image(&ok, ImageFormat::Png, 100, 3).is_err());
    assert!(decode_mod_image(&ok, ImageFormat::WebP, 100, 16).is_err());
}

/// Builds a synthetic 2-joint skinned GLB with non-identity `inverseBindMatrices`
/// AND a translated mesh node (`translation: [100, 0, 0]`) so we prove vertex
/// skinning computes `world[joint] * inv_bind` WITHOUT duplicating `world[mesh_node]`.
pub(super) fn synthetic_skinned_source() -> (Value, Vec<u8>) {
    let mut bin = Vec::new();
    let push_f32s = |buf: &mut Vec<u8>, vals: &[f32]| -> (usize, usize) {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        let off = buf.len();
        for v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (off, buf.len() - off)
    };
    let push_u8s = |buf: &mut Vec<u8>, vals: &[u8]| -> (usize, usize) {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
        let off = buf.len();
        buf.extend_from_slice(vals);
        (off, buf.len() - off)
    };

    // 3 vertices: v0 bound to joint 0, v1 & v2 bound to joint 1 (placed at x=2 in bind pose).
    // v2 is offset by +1 in X from joint 1 so Y-rotation moves it visibly in XZ.
    let (pos_off, pos_len) = push_f32s(
        &mut bin,
        &[
            0.0, 0.0, 0.0, // v0
            2.0, 0.0, 0.0, // v1
            3.0, 1.0, 0.0, // v2
        ],
    );
    let (jnt_off, jnt_len) = push_u8s(&mut bin, &[0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
    let (wgt_off, wgt_len) = push_f32s(
        &mut bin,
        &[
            1.0, 0.0, 0.0, 0.0, // v0
            1.0, 0.0, 0.0, 0.0, // v1
            1.0, 0.0, 0.0, 0.0, // v2
        ],
    );
    // Inverse bind matrices: joint 0 = identity, joint 1 = translate(-2, 0, 0).
    let ibm0 = glam::Mat4::IDENTITY.to_cols_array();
    let ibm1 = glam::Mat4::from_translation(Vec3::new(-2.0, 0.0, 0.0)).to_cols_array();
    let mut ibms = Vec::with_capacity(32);
    ibms.extend_from_slice(&ibm0);
    ibms.extend_from_slice(&ibm1);
    let (ibm_off, ibm_len) = push_f32s(&mut bin, &ibms);

    // Animation clip "move": joint 1 translates from [2,0,0] at t=0 to [2,2,0] at t=1.
    let (t_off, t_len) = push_f32s(&mut bin, &[0.0, 1.0]);
    let (tr_off, tr_len) = push_f32s(&mut bin, &[2.0, 0.0, 0.0, 2.0, 2.0, 0.0]);
    // Second animation clip "spin": joint 1 rotates 90 deg around Y via LINEAR hemisphere flip.
    let q0 = glam::Quat::IDENTITY;
    let q1 = -glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2); // opposite hemisphere
    let (rot_off, rot_len) = push_f32s(&mut bin, &[q0.x, q0.y, q0.z, q0.w, q1.x, q1.y, q1.z, q1.w]);
    // Third animation clip "cubic": CUBICSPLINE rotation with zero tangents from identity to 90 deg Y.
    let q1_pos = glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let (cub_off, cub_len) = push_f32s(
        &mut bin,
        &[
            0.0, 0.0, 0.0, 0.0, // in tangent 0
            q0.x, q0.y, q0.z, q0.w, // value 0
            0.0, 0.0, 0.0, 0.0, // out tangent 0
            0.0, 0.0, 0.0, 0.0, // in tangent 1
            q1_pos.x, q1_pos.y, q1_pos.z, q1_pos.w, // value 1
            0.0, 0.0, 0.0, 0.0, // out tangent 1
        ],
    );

    let doc = json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": [0, 2] }],
        "nodes": [
            { "children": [1] },                              // 0: joint 0 at origin
            { "translation": [2.0, 0.0, 0.0] },               // 1: joint 1 at x=2
            { "mesh": 0, "skin": 0, "translation": [100.0, 0.0, 0.0] } // 2: translated mesh node!
        ],
        "skins": [{ "joints": [0, 1], "inverseBindMatrices": 3 }],
        "meshes": [{
            "primitives": [{
                "attributes": { "POSITION": 0, "JOINTS_0": 1, "WEIGHTS_0": 2 }
            }]
        }],
        "animations": [
            {
                "name": "move",
                "samplers": [{ "input": 4, "output": 5, "interpolation": "LINEAR" }],
                "channels": [{ "sampler": 0, "target": { "node": 1, "path": "translation" } }]
            },
            {
                "name": "spin",
                "samplers": [{ "input": 4, "output": 6, "interpolation": "LINEAR" }],
                "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }]
            },
            {
                "name": "cubic",
                "samplers": [{ "input": 4, "output": 7, "interpolation": "CUBICSPLINE" }],
                "channels": [{ "sampler": 0, "target": { "node": 1, "path": "rotation" } }]
            }
        ],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len },
            { "buffer": 0, "byteOffset": jnt_off, "byteLength": jnt_len },
            { "buffer": 0, "byteOffset": wgt_off, "byteLength": wgt_len },
            { "buffer": 0, "byteOffset": ibm_off, "byteLength": ibm_len },
            { "buffer": 0, "byteOffset": t_off, "byteLength": t_len },
            { "buffer": 0, "byteOffset": tr_off, "byteLength": tr_len },
            { "buffer": 0, "byteOffset": rot_off, "byteLength": rot_len },
            { "buffer": 0, "byteOffset": cub_off, "byteLength": cub_len }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5121, "count": 3, "type": "VEC4" },
            { "bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC4" },
            { "bufferView": 3, "componentType": 5126, "count": 2, "type": "MAT4" },
            { "bufferView": 4, "componentType": 5126, "count": 2, "type": "SCALAR" },
            { "bufferView": 5, "componentType": 5126, "count": 2, "type": "VEC3" },
            { "bufferView": 6, "componentType": 5126, "count": 2, "type": "VEC4" },
            { "bufferView": 7, "componentType": 5126, "count": 6, "type": "VEC4" }
        ]
    });
    (doc, bin)
}

pub(crate) fn synthetic_skinned_glb() -> Vec<u8> {
    let (doc, bin) = synthetic_skinned_source();
    glb(doc, bin)
}

#[test]
fn gltf_skinned_rig_ignores_mesh_node_translation_and_evaluates_linear_and_cubicspline_quats() {
    let bytes = synthetic_skinned_glb();
    let vfs = picked(vec![("mech.glb", bytes)]);
    let mut files = Resources::picked(&vfs).unwrap();

    // Static loader MUST reject skinned GLB, while rig loader accepts it cleanly!
    assert!(block_on(mesh::load_raw(&mut files, "mech.glb")).is_err());
    let rig = block_on(mesh::load_rig(
        &mut files,
        "mech.glb",
        &mut RigDecodeBudget::default(),
    ))
    .unwrap();
    assert_eq!(rig.total_triangles, 1);

    // Rest pose: joint 1 is at [2,0,0] and inv_bind is translate(-2,0,0) -> skin_mat = I.
    // Mesh node's [100,0,0] translation MUST NOT be applied!
    let rest = rig.evaluate_rest(Vec3::ZERO, 1.0).unwrap();
    let rv = rest.triangles[0].vertices;
    assert!((rv[0].position - Vec3::new(0.0, 0.0, 0.0)).length() < 1e-5);
    assert!((rv[1].position - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5);
    assert!((rv[2].position - Vec3::new(3.0, 1.0, 0.0)).length() < 1e-5);

    // Clip 0 ("move") at t=1.0: joint 1 moved +2 in Y -> v1 moves to (2,2,0), v2 to (3,3,0), v0 stays (0,0,0).
    let moved = rig.evaluate_pose(0, 1.0, Vec3::ZERO, 1.0).unwrap();
    let mv = moved.triangles[0].vertices;
    assert!((mv[0].position - Vec3::new(0.0, 0.0, 0.0)).length() < 1e-5);
    assert!((mv[1].position - Vec3::new(2.0, 2.0, 0.0)).length() < 1e-5);
    assert!((mv[2].position - Vec3::new(3.0, 3.0, 0.0)).length() < 1e-5);

    // Clip 1 ("spin", LINEAR with opposite hemisphere) and Clip 2 ("cubic", CUBICSPLINE) at t=0.5:
    // Both rotate joint 1 by +45 deg around Y, moving v2 = joint1 + (1,1,0) -> (2+cos45, 1, -sin45)!
    let spin_mid = rig.evaluate_pose(1, 0.5, Vec3::ZERO, 1.0).unwrap();
    let cubic_mid = rig.evaluate_pose(2, 0.5, Vec3::ZERO, 1.0).unwrap();
    let expected_v2 = Vec3::new(
        2.0 + std::f32::consts::FRAC_1_SQRT_2,
        1.0,
        -std::f32::consts::FRAC_1_SQRT_2,
    );
    assert!((spin_mid.triangles[0].vertices[2].position - expected_v2).length() < 1e-4);
    assert!((cubic_mid.triangles[0].vertices[2].position - expected_v2).length() < 1e-4);
}

fn try_rig(doc: Value, bin: Vec<u8>) -> Result<Arc<mesh::rig::RawRig>> {
    let vfs = picked(vec![("rig.glb", glb(doc, bin))]);
    block_on(mesh::load_rig(
        &mut Resources::picked(&vfs).unwrap(),
        "rig.glb",
        &mut RigDecodeBudget::default(),
    ))
}

fn write_view_floats(doc: &Value, bin: &mut [u8], view: usize, values: &[f32]) {
    let view = &doc["bufferViews"][view];
    let start = view["byteOffset"].as_u64().unwrap() as usize;
    let len = std::mem::size_of_val(values);
    assert!(len <= view["byteLength"].as_u64().unwrap() as usize);
    for (dst, value) in bin[start..start + len]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(values)
    {
        dst.copy_from_slice(&value.to_le_bytes());
    }
}

#[test]
fn gltf_rig_rejects_oversized_parent_child_matrix_at_rest() {
    // The triangle lies in the XY plane, so scaling Z cannot move its vertices.
    let (mut doc, bin) = synthetic_skinned_source();
    doc["nodes"][0]["scale"] = json!([1, 1, 2000]);
    doc["nodes"][1]["scale"] = json!([1, 1, 1000]);
    assert_eq!(
        try_rig(doc, bin).unwrap_err(),
        "node world matrix out of range"
    );
}

#[test]
fn gltf_rig_rejects_oversized_joint_inverse_bind_product_at_rest() {
    let (mut doc, mut bin) = synthetic_skinned_source();
    doc["nodes"][0]["scale"] = json!([1, 1, 2000]);
    // Only joint 0's skin matrix crosses the limit, on the negative side.
    let inverse_bind = glam::Mat4::from_scale(Vec3::new(1.0, 1.0, -1000.0));
    write_view_floats(&doc, &mut bin, 3, &inverse_bind.to_cols_array());
    assert_eq!(try_rig(doc, bin).unwrap_err(), "skin matrix out of range");
}

#[test]
fn gltf_rig_accepts_world_and_skin_matrices_at_the_component_limit() {
    let (mut doc, bin) = synthetic_skinned_source();
    doc["nodes"][0]["scale"] = json!([1, 1, 2000]);
    doc["nodes"][1]["scale"] = json!([1, 1, 500]);
    let rig = try_rig(doc, bin).unwrap();
    assert_eq!(rig.rest_min, Vec3::ZERO);
    assert_eq!(rig.rest_max, Vec3::new(3.0, 1.0, 0.0));
}

#[test]
fn gltf_rig_rejects_matrix_overflow_only_on_the_last_clip_step() {
    let (mut doc, mut bin) = synthetic_skinned_source();
    doc["nodes"][0]["scale"] = json!([1, 1, 2000]);
    doc["animations"][0]["channels"][0]["target"]["path"] = json!("scale");
    doc["animations"][0]["samplers"][0]["interpolation"] = json!("STEP");
    write_view_floats(&doc, &mut bin, 5, &[1.0, 1.0, 500.0, 1.0, 1.0, 501.0]);
    let rig = try_rig(doc, bin).unwrap();
    let duration = rig.clip_duration(0).unwrap();
    let steps = 12;
    for step in 0..steps - 1 {
        let t = sample_time(step, steps, duration);
        let (min, max, _) = rig.evaluate_raw_bounds(0, t, Vec3::ZERO).unwrap();
        assert_eq!((min, max), (rig.rest_min, rig.rest_max));
    }
    let end = sample_time(steps - 1, steps, duration);
    assert_eq!(
        rig.evaluate_raw_bounds(0, end, Vec3::ZERO).unwrap_err(),
        "node world matrix out of range"
    );
    assert_eq!(
        rig.evaluate_pose(0, end, Vec3::ZERO, 1.0).unwrap_err(),
        "node world matrix out of range"
    );
}

#[test]
fn gltf_rig_rejects_invalid_targets_weights_and_non_unit_rotations() {
    let (base_doc, base_bin) = synthetic_skinned_source();

    // 1. JOINTS_1 rejected.
    let mut d = base_doc.clone();
    d["meshes"][0]["primitives"][0]["attributes"]["JOINTS_1"] = json!(1);
    assert!(try_rig(d, base_bin.clone()).is_err());

    // 2. "weights" animation path rejected.
    let mut d = base_doc.clone();
    d["animations"][0]["channels"][0]["target"]["path"] = json!("weights");
    assert!(try_rig(d, base_bin.clone()).is_err());

    // 3. Duplicate (node, path) in one animation clip rejected.
    let mut d = base_doc.clone();
    let ch0 = d["animations"][0]["channels"][0].clone();
    d["animations"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .push(ch0);
    assert!(try_rig(d, base_bin.clone()).is_err());

    // 4. Non-None bufferView.target on animation input rejected.
    let mut d = base_doc.clone();
    d["bufferViews"][4]["target"] = json!(34962);
    assert!(try_rig(d, base_bin.clone()).is_err());

    // 5. Non-None bufferView.target on inverseBindMatrices rejected.
    let mut d = base_doc.clone();
    d["bufferViews"][3]["target"] = json!(34962);
    assert!(try_rig(d, base_bin.clone()).is_err());

    // 6. Matrix-node animation target rejected.
    let mut d = base_doc.clone();
    d["nodes"][1] = json!({
        "matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 2,0,0,1]
    });
    assert!(try_rig(d, base_bin.clone()).is_err());
}

#[test]
fn bundle_check_zip_enforces_cosmetic_animations_gate_and_explicit_kinds() {
    let glb_bytes = synthetic_skinned_glb();
    let pack = json!({
        "version": 2,
        "entries": [{
            "model": "E1",
            "kind": "infantry",
            "file": "mech.glb",
            "animations": {
                "idle": "move",
                "attack": { "clip": "spin", "loop": false, "steps": 6 }
            }
        }]
    })
    .to_string()
    .into_bytes();

    // Non-cosmetic ZIP rejects `animations` with the exact Section 0.1 message.
    let err = Bundle::new_zip(
        [
            ("pack.json".into(), pack.clone()),
            ("mech.glb".into(), glb_bytes.clone()),
        ]
        .into_iter(),
        false,
    )
    .err()
    .expect("non-cosmetic ZIP must reject animations");
    assert_eq!(err, ANIMATED_ZIP_ERROR);

    // Cosmetic ZIP accepts `animations` and explicit `infantry`/`building` kinds.
    let ok = Bundle::new_zip(
        [
            ("pack.json".into(), pack),
            ("mech.glb".into(), glb_bytes.clone()),
        ]
        .into_iter(),
        true,
    )
    .expect("cosmetic ZIP accepts animations");
    assert!(ok.has_animations());

    // `"loop": true` on attack/deploy/death is rejected.
    for state in ["attack", "deploy", "death"] {
        let bad = json!({
            "version": 1,
            "entries": [{
                "model": "E1",
                "kind": "building",
                "file": "mech.glb",
                "animations": {
                    state: { "clip": 0, "loop": true }
                }
            }]
        })
        .to_string()
        .into_bytes();
        assert!(
            Bundle::new_zip(
                [
                    ("pack.json".into(), bad),
                    ("mech.glb".into(), glb_bytes.clone()),
                ]
                .into_iter(),
                true,
            )
            .is_err(),
            "{state} must reject loop: true"
        );
    }

    // Explicit null inside `animations` is rejected.
    let null_anim = json!({
        "version": 1,
        "entries": [{
            "model": "E1",
            "file": "mech.glb",
            "animations": { "idle": null }
        }]
    })
    .to_string()
    .into_bytes();
    assert!(package_entries(&null_anim).is_err());

    // stage_files dispatches skinned GLB in animated role cleanly!
    let stage_pack = json!({
        "version": 2,
        "entries": [{
            "model": "E1",
            "kind": "infantry",
            "file": "mech.glb",
            "animations": { "idle": "move" }
        }]
    })
    .to_string()
    .into_bytes();
    block_on(stage_files(&mut |name, _| match name {
        "pack.json" => Ok(stage_pack.clone()),
        "mech.glb" => Ok(glb_bytes.clone()),
        _ => Err("missing"),
    }))
    .expect("stage_files must load skinned GLB in AnimatedRig mode");
}

fn rig_bundle(entries: Value, part_triangles: usize) -> Bundle {
    rig_bundle_with_body(entries, part_triangles, synthetic_skinned_glb())
}

fn rig_bundle_with_body(entries: Value, part_triangles: usize, body: Vec<u8>) -> Bundle {
    let mut part = String::from("v 0 0 0\nv 0.1 0 0\nv 0 0 0.1\n");
    part.push_str(&"f 1 2 3\n".repeat(part_triangles));
    Bundle::new(
        [
            (
                MANIFEST.into(),
                json!({"version":2, "entries":entries})
                    .to_string()
                    .into_bytes(),
            ),
            ("one.glb".into(), body),
            ("two.glb".into(), synthetic_skinned_glb()),
            ("part.obj".into(), part.into_bytes()),
        ]
        .into_iter(),
    )
    .unwrap()
}

fn stage_rig_layer(
    bundle: &Bundle,
    budget: &mut RigDecodeBudget,
) -> std::result::Result<(), String> {
    block_on(stage_files_with_budget(
        &mut |name, _| {
            bundle
                .get(name)
                .map(|data| data.as_ref().clone())
                .ok_or("missing")
        },
        budget,
    ))
}

fn activate_rig_layer(bundle: &Bundle, budgets: &mut LoadBudgets, pack: &mut Pack) -> Vec<String> {
    use glasnost_convert::inputs::{InputFile, Inputs};
    use glasnost_convert::{ImportOptions, convert};

    let rules = b"[VehicleTypes]\n0=PINE\n1=CEDAR\n2=ASPEN\n3=ALDER\n\
                  4=ASH\n5=BEECH\n6=BIRCH\n7=ELM\n8=OAK\n9=FIR\n10=MAPLE\n11=WILLOW\n\
                  [InfantryTypes]\n0=SCOUT\n[BuildingTypes]\n0=SHED\n\
                  [PINE]\n[CEDAR]\n[ASPEN]\n[ALDER]\n[SCOUT]\n[SHED]\n\
                  [ASH]\n[BEECH]\n[BIRCH]\n[ELM]\n[OAK]\n[FIR]\n[MAPLE]\n[WILLOW]\n";
    let import = convert(
        &Inputs {
            base: Some(InputFile {
                name: "rules.ini".into(),
                origin: "test".into(),
                bytes: rules.to_vec(),
            }),
            ..Default::default()
        },
        &ImportOptions::default(),
    );
    let mut warnings = Vec::new();
    block_on(load_layer(
        Resources::bundled(bundle),
        Some("fixture"),
        false,
        &import,
        &Assets::default(),
        None,
        budgets,
        pack,
        &mut warnings,
    ));
    warnings
}

pub(super) fn thin_endpoint_pack() -> Pack {
    let (mut doc, mut bin) = synthetic_skinned_source();
    // Scale both joints about the root. At size 24 and the unrotated facing
    // (spec: S-0105 claims 1–3), one raw X unit spans ~12 pixels. The rest
    // centre is -0.021, so the endpoint spans x ≈ 0.19..0.31. Only the 1×
    // grid samples the strip at 0.25, between the 4× taps at 0.125 and 0.375.
    write_view_floats(
        &doc,
        &mut bin,
        0,
        &[-0.521, 0., 0., 0.479, 0., 0., 0.479, 1., 0.],
    );
    doc["animations"][0]["channels"][0]["target"] = json!({"node":0, "path":"scale"});
    write_view_floats(&doc, &mut bin, 5, &[1., 1., 1., 0.01, 1., 1.]);
    let bundle = rig_bundle_with_body(
        json!([{"model":"PINE","file":"one.glb","size":24,"scale":4,"animations":{"idle":"move"}}]),
        1,
        glb(doc, bin),
    );
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut LoadBudgets::default(), &mut pack);
    assert!(warnings.is_empty(), "{warnings:?}");
    pack
}

pub(super) fn thin_endpoint_request(pack: &Pack) -> AnimatedPoseRequest<'_> {
    let model = &pack.models[&(ArtKind::Vehicles, 0)];
    let Some(ClipBinding::Resolved(clip)) = model.animations.idle else {
        panic!("expected resolved idle clip");
    };
    let body = 16384;
    let key = AnimatedKey::new(
        model,
        clip.clip_idx,
        clip.steps - 1,
        clip.steps,
        body,
        0,
        glasnost_render::voxel::ELEVATION_LEVEL,
    );
    AnimatedPoseRequest {
        key,
        model,
        body,
        turret: 0,
        duration_sec: clip.duration_sec,
    }
}

#[test]
fn empty_animated_hd_upgrade_keeps_visible_base_and_settles() {
    let pack = thin_endpoint_pack();
    let request = thin_endpoint_request(&pack);
    let AnimatedPoseRequest { key, model, .. } = request;
    let mut scene = Scene::default();
    let mut poses = Poses::default();
    poses.service_animated_frame(&mut scene, &[request], 1, 4, 1);
    assert_eq!(poses.animated_density(key), Some(1));
    assert!(poses.animated_hd_settled(key));
    assert!(!poses.has_pending_redraw());
    assert!(poses.warning.is_none());
    let pose = poses.lookup_animated(&mut scene, model, key).unwrap();
    let image = &scene.images[pose.body.0 as usize];
    assert_eq!(image.width(), 1);
    assert!(image.pixels().iter().filter(|&&alpha| alpha != 0).count() > 1);

    // Clear the positive cache only. An optional miss must not poison re-admission.
    poses.clear_animated(&mut scene);
    poses.service_animated_frame(&mut scene, &[request], 2, 1, 2);
    assert_eq!(
        poses.admitted_frame().slots,
        [(key, raster::SlotState::Ready)]
    );
}

#[test]
fn collapsed_animation_step_warns_once_per_model_and_keeps_pinned_rest() {
    let (doc, mut bin) = synthetic_skinned_source();
    // At the last key, joint 1 moves vertex 1 onto vertex 0, collapsing the triangle.
    write_view_floats(&doc, &mut bin, 5, &[2.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    let bundle = rig_bundle_with_body(
        json!([{"model":"PINE","file":"one.glb","animations":{"idle":"move"}}]),
        1,
        glb(doc, bin),
    );
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut LoadBudgets::default(), &mut pack);
    assert!(warnings.is_empty(), "{warnings:?}");
    let model = &pack.models[&(ArtKind::Vehicles, 0)];
    let Some(ClipBinding::Resolved(clip)) = model.animations.idle else {
        panic!("expected resolved idle clip");
    };
    let mut scene = Scene::default();
    let mut poses = Poses::default();
    let rest = poses.ensure_pinned_rest(&mut scene, model).unwrap();

    // Re-admit the failed key, then fail a distinct facing of the same model.
    for (generation, body) in [(1, 0), (2, 0), (3, 16384)] {
        let key = AnimatedKey::new(
            model,
            clip.clip_idx,
            clip.steps - 1,
            clip.steps,
            body,
            0,
            glasnost_render::voxel::ELEVATION_LEVEL,
        );
        let request = AnimatedPoseRequest {
            key,
            model,
            body,
            turret: 0,
            duration_sec: clip.duration_sec,
        };
        poses.service_animated_frame(&mut scene, &[request], generation, 1, generation);
        assert_eq!(
            poses.admitted_frame().slots,
            [(key, raster::SlotState::Failed)]
        );
        let fallback = poses.lookup_animated(&mut scene, model, key).unwrap();
        assert_eq!(fallback.body, rest.body);
        assert_eq!(fallback.shadow, rest.shadow);
        if generation == 1 {
            let warning = poses.warning.take().unwrap();
            assert!(warning.contains("glasnost-art entry 1"), "{warning}");
            assert!(warning.contains("no visible model pixels"), "{warning}");
            assert!(warning.contains("pinned rest pose"), "{warning}");
        } else {
            assert!(poses.warning.is_none());
        }
    }
}

#[test]
fn staging_shares_rig_limits_across_files_and_rolls_back_rejected_layers() {
    let first = json!({"model":"PINE","file":"one.glb","animations":{"idle":"move"}});
    let single = rig_bundle(json!([first]), 1);
    let pair = rig_bundle(
        json!([
            first,
            {"model":"CEDAR","file":"two.glb","animations":{"idle":"move"}}
        ]),
        1,
    );
    let mut measured = RigDecodeBudget::default();
    stage_rig_layer(&single, &mut measured).unwrap();
    let bytes = MAX_RIG_RETAINED_BYTES - measured.bytes;
    assert_eq!(MAX_RIG_EXPANDED_TRIS - measured.triangles, 2);
    assert_eq!(MAX_EXPANDED_KEY_VALUES_PACK - measured.key_values, 10);

    // Enough for two files. After staging one, a two-file layer must fail
    // on its second file and leave enough allowance for a replacement.
    for (mut budget, reason) in [
        (
            RigDecodeBudget {
                triangles: 4,
                ..RigDecodeBudget::default()
            },
            "rig triangle budget exceeded",
        ),
        (
            RigDecodeBudget {
                key_values: 20,
                ..RigDecodeBudget::default()
            },
            "rig keyframe budget exceeded",
        ),
        (
            RigDecodeBudget {
                bytes: 2 * bytes,
                ..RigDecodeBudget::default()
            },
            "rig retained byte budget exceeded",
        ),
    ] {
        stage_rig_layer(&single, &mut budget).unwrap();
        let before = budget;
        let error = stage_rig_layer(&pair, &mut budget).unwrap_err();
        assert!(
            error.contains("two.glb (entry 2)") && error.contains(reason),
            "{error}"
        );
        assert_eq!(budget, before);
        stage_rig_layer(&single, &mut budget).unwrap();
    }
}

#[test]
fn activation_rolls_back_rejected_rig_and_part_before_retry_across_layers() {
    let first = rig_bundle(
        json!([
            {"model":"PINE","file":"one.glb","animations":{"idle":"move"}}
        ]),
        1,
    );
    let second = rig_bundle(
        json!([
            {"model":"CEDAR","file":"two.glb","animations":{"idle":"move"},"turret_file":"part.obj"},
            {"model":"CEDAR","file":"two.glb","animations":{"idle":{"clip":"move","steps":24}}},
            {"model":"CEDAR","file":"two.glb","animations":{"idle":"move"}},
            {"model":"ASPEN","file":"one.glb","animations":{"idle":"move"}}
        ]),
        1,
    );
    let mut budgets = LoadBudgets {
        rig_budget: RigDecodeBudget {
            triangles: 4,
            key_values: 20,
            ..RigDecodeBudget::default()
        },
        triangles: 1,
        // The second attempt fails preflight before any sweep work.
        // The third must be able to reuse both allowances.
        rig_sweep_tris: 24,
        ..LoadBudgets::default()
    };
    let mut pack = Pack::default();
    EVALUATED_SWEEP_TRIS.set(0);
    assert!(activate_rig_layer(&first, &mut budgets, &mut pack).is_empty());
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 12);
    let spent = MAX_RIG_RETAINED_BYTES - budgets.rig_budget.bytes;
    let warnings = activate_rig_layer(&second, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[0].contains("entry 1 skipped (rig triangle budget exceeded)"));
    assert!(warnings[1].contains("entry 2 skipped (animated rig sweep budget exceeded)"));
    assert!(warnings[2].contains("entry 4 skipped (rig triangle budget exceeded)"));
    assert_eq!(pack.models.len(), 2);
    assert_eq!(pack.models[&(ArtKind::Vehicles, 1)].entry, 3);
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 24);
    assert_eq!(budgets.triangles, 1);
    assert_eq!(budgets.rig_sweep_tris, 0);
    assert_eq!(budgets.rig_budget.triangles, 0);
    assert_eq!(budgets.rig_budget.key_values, 0);
    assert_eq!(budgets.rig_budget.bytes, MAX_RIG_RETAINED_BYTES - 2 * spent);
}

#[test]
fn shared_raw_sweeps_charge_each_grid_and_each_rest_evaluation_once() {
    // Most active nodes have no mesh. Two instances share one geometry,
    // and two channels share a sampler but both are sampled at each step.
    let (mut doc, bin) = synthetic_skinned_source();
    for i in 3..32 {
        doc["nodes"].as_array_mut().unwrap().push(json!({}));
        doc["nodes"][0]["children"]
            .as_array_mut()
            .unwrap()
            .push(json!(i));
    }
    doc["nodes"][4] = json!({"mesh":0,"skin":0});
    doc["animations"][0]["channels"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sampler":0,"target":{"node":3,"path":"translation"}}));
    let bundle = rig_bundle_with_body(
        json!([
            {"model":"PINE","file":"one.glb","animations":{"idle":{"clip":"move","steps":2}}},
            {"model":"CEDAR","file":"ONE.GLB","size":32,"turret_file":"part.obj",
                "turret_offset":[0,4,0],"animations":{"move":{"clip":0,"steps":2,"speed":2}}},
            {"model":"ASPEN","file":"one.glb","animations":{"idle":{"clip":"move","steps":3}}},
            {"model":"ALDER","file":"one.glb","animations":{"idle":{"clip":"spin","steps":2}}},
            {"model":"ASH","file":"one.glb","animations":{"idle":{"clip":"move","steps":4}}}
        ]),
        1,
        glb(doc, bin),
    );
    // One raw rest, four normalized rests, five move and two spin samples.
    let rest = 32 + 2 + 2 * 3;
    let mut budgets = LoadBudgets {
        model_work: resources::ModelWork {
            rig_evaluations: 5 * rest + 5 * (rest + 2) + 2 * (rest + 1),
            ..Default::default()
        },
        ..LoadBudgets::default()
    };
    let mut pack = Pack::default();
    EVALUATED_NODES.set(0);
    EVALUATED_SWEEP_TRIS.set(0);
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("entry 5 skipped (rig evaluation work budget exceeded)"));
    assert_eq!(pack.models.len(), 4);
    let first = &pack.models[&(ArtKind::Vehicles, 0)];
    let second = &pack.models[&(ArtKind::Vehicles, 1)];
    assert_ne!(first.rig_inv_span, second.rig_inv_span);
    assert_eq!(EVALUATED_NODES.get(), 32 * (5 + 7));
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 2 * 7);
    assert_eq!(budgets.rig_sweep_tris, MAX_SWEEP_TRIS_PACK - 2 * 7);
    assert_eq!(budgets.model_work.rig_evaluations, 0);
}

#[test]
fn unresolved_clips_still_pay_for_rest_transforms_before_expansion() {
    let bundle = rig_bundle(
        json!([
            {"model":"PINE","file":"one.glb","animations":{"idle":"missing"}},
            {"model":"CEDAR","file":"one.glb","animations":{"idle":"missing"}}
        ]),
        1,
    );
    let mut budgets = LoadBudgets {
        model_work: resources::ModelWork {
            rig_evaluations: 2 * 8,
            rig_triangles: 3,
            ..Default::default()
        },
        ..LoadBudgets::default()
    };
    let mut pack = Pack::default();
    EVALUATED_NODES.set(0);
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("entry 2 skipped (rig evaluation work budget exceeded)")),
        "{warnings:?}"
    );
    assert_eq!(pack.models.len(), 1);
    assert_eq!(EVALUATED_NODES.get(), 2 * 3);
    assert_eq!(budgets.rig_sweep_tris, MAX_SWEEP_TRIS_PACK);
    assert_eq!(budgets.model_work.rig_evaluations, 0);
    assert_eq!(budgets.model_work.rig_triangles, 1);
}

#[test]
fn failed_grid_keeps_compute_charge_and_only_reuses_error_within_layer() {
    let (doc, mut bin) = synthetic_skinned_source();
    // Reject the first sample. All four steps must stay charged.
    write_view_floats(&doc, &mut bin, 5, &[2.0, 20.0, 0.0, 2.0, 0.0, 0.0]);
    let first =
        json!({"model":"PINE","file":"one.glb","animations":{"idle":{"clip":"move","steps":4}}});
    let alias =
        json!({"model":"CEDAR","file":"ONE.GLB","animations":{"attack":{"clip":0,"steps":4}}});
    let failed = rig_bundle_with_body(json!([first, alias]), 1, glb(doc, bin));
    let next = rig_bundle(json!([first]), 1);
    // Three raw rest passes. The second layer has one unit too little
    // left to run its own grid, even though its geometry fits.
    let mut budgets = LoadBudgets {
        model_work: resources::ModelWork {
            rig_evaluations: 3 * 8 + 2 * 4 * 9 - 1,
            ..Default::default()
        },
        ..LoadBudgets::default()
    };
    let retained = budgets.rig_budget;
    let mut pack = Pack::default();
    EVALUATED_NODES.set(0);
    EVALUATED_SWEEP_TRIS.set(0);
    let warnings = activate_rig_layer(&failed, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .all(|w| w.contains("animated clip excursion exceeds limit"))
    );
    assert_eq!(budgets.rig_budget, retained);
    assert_eq!(EVALUATED_NODES.get(), 3 * (2 + 1));
    let warnings = activate_rig_layer(&next, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("rig evaluation work budget exceeded"));
    assert!(pack.models.is_empty());
    assert_eq!(EVALUATED_NODES.get(), 3 * (3 + 1));
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 1);
    assert_eq!(budgets.rig_sweep_tris, MAX_SWEEP_TRIS_PACK - 4);
    assert_eq!(budgets.model_work.rig_evaluations, 4 * 9 - 1);
    assert_eq!(budgets.rig_budget, retained);
}

#[test]
fn failed_final_sample_keeps_sweep_charge_across_entries_and_layers() {
    // Two triangles per sample. Only the exact endpoint exceeds the excursion limit.
    let (mut doc, mut bin) = synthetic_skinned_source();
    let primitive = &doc["meshes"][0]["primitives"][0];
    doc["meshes"][0]["primitives"] = json!([primitive, primitive]);
    doc["animations"][0]["samplers"][0]["interpolation"] = json!("STEP");
    write_view_floats(&doc, &mut bin, 5, &[2.0, 0.0, 0.0, 2.0, 20.0, 0.0]);
    let body = glb(doc, bin);
    let failed = json!({
        "model":"PINE", "file":"one.glb", "turret_file":"part.obj",
        "animations":{"idle":{"clip":"move","steps":12}}
    });
    let retry = json!({
        "model":"CEDAR", "file":"one.glb", "turret_file":"part.obj",
        "animations":{"idle":{"clip":"spin","steps":12}}
    });
    let first = rig_bundle_with_body(json!([failed, retry]), 1, body.clone());
    let next = rig_bundle_with_body(json!([retry]), 1, body);
    let mut budgets = LoadBudgets {
        rig_sweep_tris: 2 * 12,
        triangles: 1,
        model_work: resources::ModelWork {
            static_triangles: 3,
            rig_triangles: 6,
            key_values: 30,
            ..Default::default()
        },
        ..LoadBudgets::default()
    };
    let storage = budgets.rig_budget;
    let mut pack = Pack::default();
    EVALUATED_SWEEP_TRIS.set(0);
    let warnings = activate_rig_layer(&first, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("entry 1 skipped (animated clip excursion exceeds limit)"));
    assert!(warnings[1].contains("entry 2 skipped (animated rig sweep budget exceeded)"));
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 2 * 12);
    assert_eq!(budgets.rig_sweep_tris, 0);
    assert_eq!(budgets.rig_budget.bytes, storage.bytes);
    assert_eq!(budgets.rig_budget, storage);
    assert_eq!(budgets.triangles, 1);

    // Both attempts decoded the rig and part. Neither reached rest expansion.
    assert_eq!(budgets.model_work.static_triangles, 1);
    assert_eq!(budgets.model_work.rig_triangles, 2);
    assert_eq!(budgets.model_work.key_values, 10);
    let warnings = activate_rig_layer(&next, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("entry 1 skipped (animated rig sweep budget exceeded)"));
    assert_eq!(EVALUATED_SWEEP_TRIS.get(), 2 * 12);
    assert_eq!(budgets.rig_budget, storage);
    assert_eq!(budgets.triangles, 1);
    assert_eq!(budgets.model_work.static_triangles, 0);
    assert_eq!(budgets.model_work.rig_triangles, 0);
    assert_eq!(budgets.model_work.key_values, 0);
    assert!(pack.models.is_empty());
}

#[test]
fn animated_turret_and_barrel_rest_copies_hit_cross_layer_triangle_limit() {
    let assembled = mesh::rig::MAX_ANIMATED_TRIANGLES;
    for part in ["turret", "barrel"] {
        let entry = |name: &str, scale: u8| {
            let mut model = json!({
                "model": name, "file":"one.glb", "animations":{"idle":"move"},
                "size":24, "scale":scale, "yaw":17
            });
            model[format!("{part}_file")] = json!("part.obj");
            // Change the actual normalization as well as the HD scale.
            model[format!("{part}_offset")] = json!([0, 3 + scale, 0]);
            model
        };
        let first = rig_bundle(json!([entry("PINE", 1), entry("CEDAR", 2)]), assembled - 1);
        let last = rig_bundle(json!([entry("ASPEN", 3)]), assembled - 1);
        let second = rig_bundle(json!([entry("ASPEN", 3), entry("ALDER", 4)]), assembled - 1);

        // Two raw rigs (one per layer) plus three complete rest poses and
        // just one spare triangle. A body-only charge would admit entry four.
        let mut staged = RigDecodeBudget {
            triangles: 2 + 3 * assembled + 1,
            ..RigDecodeBudget::default()
        };
        let mut budgets = LoadBudgets {
            rig_budget: staged,
            ..LoadBudgets::default()
        };
        let mut pack = Pack::default();
        stage_rig_layer(&first, &mut staged).unwrap();
        let error = stage_rig_layer(&second, &mut staged).unwrap_err();
        assert!(
            error.contains("entry 2") && error.contains("rig triangle budget exceeded"),
            "{error}"
        );
        stage_rig_layer(&last, &mut staged).unwrap();

        let warnings = activate_rig_layer(&first, &mut budgets, &mut pack);
        assert!(warnings.is_empty(), "{warnings:?}");
        let a = &pack.models[&(ArtKind::Vehicles, 0)];
        let b = &pack.models[&(ArtKind::Vehicles, 1)];
        assert!(Arc::ptr_eq(
            a.rig.as_ref().unwrap(),
            b.rig.as_ref().unwrap()
        ));
        assert_ne!(a.rig_inv_span, b.rig_inv_span);
        let warnings = activate_rig_layer(&second, &mut budgets, &mut pack);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("entry 2 skipped (rig triangle budget exceeded)"));
        assert_eq!(pack.models.len(), 3);
        assert!(!pack.models.contains_key(&(ArtKind::Vehicles, 3)));
        let last_model = &pack.models[&(ArtKind::Vehicles, 2)];
        assert_eq!(last_model.assembled_triangles(), assembled);
        assert_eq!(last_model.turret.is_some(), part == "turret");
        assert_eq!(last_model.barrel.is_some(), part == "barrel");
        assert_eq!(budgets.rig_budget, staged);
        assert_eq!(staged.triangles, 1);
        assert!(
            MAX_RIG_RETAINED_BYTES - staged.bytes
                >= (3 * assembled * size_of::<mesh::Triangle>()) as u64
        );
    }
}

#[test]
fn animated_rest_reserves_both_part_copies_before_the_byte_limit() {
    let mut entry = json!({"model":"PINE","file":"one.glb","animations":{"idle":"move"}});
    let body = rig_bundle(json!([entry]), 3);
    entry["turret_file"] = json!("part.obj");
    entry["barrel_file"] = json!("PART.OBJ");
    let both = rig_bundle(json!([entry]), 3);
    let mut body_only = RigDecodeBudget::default();
    let mut complete = RigDecodeBudget::default();
    stage_rig_layer(&body, &mut body_only).unwrap();
    stage_rig_layer(&both, &mut complete).unwrap();
    let minimum =
        size_of::<mesh::Mesh>() + 3 * size_of::<mesh::Triangle>() + size_of::<mesh::Material>();
    assert!(body_only.bytes - complete.bytes >= 2 * minimum as u64);
    assert_eq!(body_only.triangles - complete.triangles, 6);

    let limit = RigDecodeBudget {
        bytes: MAX_RIG_RETAINED_BYTES - complete.bytes - 1,
        ..RigDecodeBudget::default()
    };
    let mut budgets = LoadBudgets {
        rig_budget: limit,
        ..LoadBudgets::default()
    };
    let mut pack = Pack::default();
    let error = stage_rig_layer(&both, &mut budgets.rig_budget).unwrap_err();
    assert!(
        error.contains("rig retained byte budget exceeded"),
        "{error}"
    );
    assert_eq!(budgets.rig_budget, limit);
    let warnings = activate_rig_layer(&both, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("rig retained byte budget exceeded"));
    assert!(pack.models.is_empty());
    assert_eq!(budgets.rig_budget, limit);
    assert_eq!(budgets.triangles, resources::PACK_TRIANGLES);
}

fn obj_bundle(entries: Value, part_triangles: usize) -> Bundle {
    let body = "v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n";
    // Keep one visible face and make additional triangles cheap to rasterize.
    let part = format!("{body}{}", "f 1 1 1\n".repeat(part_triangles - 1));
    Bundle::new(
        [
            (
                MANIFEST.into(),
                json!({"version":2,"entries":entries})
                    .to_string()
                    .into_bytes(),
            ),
            ("body.obj".into(), body.as_bytes().to_vec()),
            ("part.obj".into(), part.into_bytes()),
        ]
        .into_iter(),
    )
    .unwrap()
}

fn animated_obj(name: &str) -> Value {
    json!({"model":name,"file":"body.obj","turret_file":"part.obj","size":4,
        "animations":{"idle":"missing"}})
}

#[test]
fn session_pinning_reuses_validated_images_and_skips_legacy_models() {
    let bundle = rig_bundle(
        json!([
            {"model":"PINE","file":"part.obj","size":16},
            {"model":"CEDAR","file":"PART.OBJ","size":16},
            {"model":"ASPEN","file":"part.obj","size":16,"turret_file":"part.obj"},
            {"model":"SHED","kind":"building","file":"part.obj","size":16},
            {"model":"SCOUT","kind":"infantry","file":"part.obj","size":16,"turret_file":"part.obj"},
            {"model":"ALDER","file":"part.obj","size":16,"animations":{"attack":"missing"}},
            {"model":"ASH","file":"one.glb","size":16,"animations":{"idle":"move"}}
        ]),
        4,
    );
    let mut budgets = LoadBudgets {
        model_work: resources::ModelWork {
            rest_samples: 100_000,
            ..Default::default()
        },
        ..LoadBudgets::default()
    };
    let mut pack = Pack::default();
    raster::REST_RASTERS.set(0);
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert_eq!(pack.models.len(), 7, "{warnings:?}");
    assert!(Arc::ptr_eq(
        &pack.models[&(ArtKind::Vehicles, 0)].mesh,
        &pack.models[&(ArtKind::Vehicles, 1)].mesh
    ));
    assert_eq!(raster::REST_RASTERS.get(), 4);
    assert!(budgets.model_work.rest_samples < 100_000);
    for pack in [&pack, &pack.clone()] {
        let mut scene = Scene::default();
        let mut poses = Poses::default();
        poses.pin_all_rest_poses(&mut scene, pack);
        let installed = scene.images.len();
        for key in [
            (ArtKind::Buildings, 0),
            (ArtKind::Infantry, 0),
            (ArtKind::Vehicles, 3),
            (ArtKind::Vehicles, 4),
        ] {
            let pose = poses
                .ensure_pinned_rest(&mut scene, &pack.models[&key])
                .unwrap();
            assert!(scene.images[pose.body.0 as usize].width() > 0);
        }
        assert_eq!(scene.images.len(), installed);
        assert_eq!(raster::REST_RASTERS.get(), 4);
    }
}

#[test]
fn rejected_obj_rest_charges_work_once_per_variant_and_releases_storage_across_layers() {
    // The 2×2 body grid at size 64 has enough budget for setup and part of
    // the four overlapping faces (spec: S-0105 claims 1–3).
    let large = json!({"model":"PINE","file":"part.obj","size":64,"animations":{"idle":"missing"}});
    let mut turned = large.clone();
    turned["yaw"] = json!(15);
    let mut resized = large.clone();
    resized["size"] = json!(63);
    let first = rig_bundle(json!([large, large, turned, resized]), 4);
    let next = obj_bundle(
        json!([
            large,
            {"model":"CEDAR","file":"body.obj","size":4,"animations":{"idle":"missing"}}
        ]),
        1,
    );
    let mut budgets = LoadBudgets {
        triangles: 4,
        rig_budget: RigDecodeBudget {
            triangles: 4,
            ..Default::default()
        },
        model_work: resources::ModelWork {
            static_triangles: 14,
            rig_triangles: 14,
            rest_samples: 20 * 65 * 65 + 8 + 5700,
            ..Default::default()
        },
        ..Default::default()
    };
    let storage = budgets.rig_budget;
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&first, &mut budgets, &mut pack);
    for entry in [1, 2] {
        assert!(
            warnings.iter().any(|w| w.contains(&format!(
                "entry {entry} skipped (model raster work limit exceeded)"
            ))),
            "{warnings:?}"
        );
    }
    for entry in [3, 4] {
        assert!(
            warnings.iter().any(|w| w.contains(&format!(
                "entry {entry} skipped (rest validation work budget exceeded)"
            ))),
            "{warnings:?}"
        );
    }
    assert!(pack.models.is_empty());
    assert_eq!(budgets.rig_budget, storage);
    assert_eq!(budgets.triangles, 4);
    // The identical retry reuses its rejection. Both changed projections
    // consume decode and normalization work even though setup no longer fits.
    assert_eq!(budgets.model_work.static_triangles, 2);
    assert_eq!(budgets.model_work.rig_triangles, 2);
    let remaining = budgets.model_work.rest_samples;
    assert!((1000..5700).contains(&remaining), "{remaining}");

    let warnings = activate_rig_layer(&next, &mut budgets, &mut pack);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("entry 1 skipped (rest validation work budget exceeded)")),
        "{warnings:?}"
    );
    assert_eq!(pack.models.len(), 1);
    assert_eq!(pack.models[&(ArtKind::Vehicles, 1)].entry, 2);
    assert_eq!(budgets.triangles, 3);
    assert_eq!(budgets.rig_budget.triangles, 3);
    assert_eq!(budgets.model_work.static_triangles, 0);
    assert_eq!(budgets.model_work.rig_triangles, 0);
    assert!(budgets.model_work.rest_samples < remaining);
}

#[test]
fn rejected_assembly_does_not_poison_a_part_that_fits_alone() {
    let bundle = obj_bundle(
        json!([
            animated_obj("PINE"),
            {"model":"CEDAR","file":"part.obj"}
        ]),
        1,
    );
    let mut budgets = LoadBudgets {
        triangles: 1,
        model_work: resources::ModelWork {
            static_triangles: 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("entry 1 skipped (model or pack triangle limit exceeded)"));
    assert_eq!(pack.models[&(ArtKind::Vehicles, 1)].entry, 2);
    assert_eq!(budgets.triangles, 0);
    assert_eq!(budgets.model_work.static_triangles, 0);
}

#[test]
fn failed_source_decode_spends_work_but_keeps_room_for_a_smaller_mesh() {
    let bad = b"v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\nf 1 2 3\nf 1 2 9\n";
    let entries = json!([
        {"model":"PINE","file":"bad.obj"},
        {"model":"CEDAR","file":"BAD.OBJ","yaw":10}
    ]);
    let first = Bundle::new(
        [
            (
                MANIFEST.into(),
                json!({"version":2,"entries":entries})
                    .to_string()
                    .into_bytes(),
            ),
            ("bad.obj".into(), bad.to_vec()),
        ]
        .into_iter(),
    )
    .unwrap();
    let small = obj_bundle(json!([{"model":"CEDAR","file":"body.obj"}]), 1);
    let mut budgets = LoadBudgets {
        triangles: 2,
        model_work: resources::ModelWork {
            source_bytes: (bad.len() + small.get("body.obj").unwrap().len()) as u64,
            static_triangles: 3,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&first, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings
            .iter()
            .all(|w| w.contains("OBJ index outside array")),
        "{warnings:?}"
    );
    assert_eq!(budgets.triangles, 2);
    assert_eq!(budgets.model_work.static_triangles, 1);
    assert!(activate_rig_layer(&small, &mut budgets, &mut pack).is_empty());
    assert_eq!(budgets.triangles, 1);
    assert_eq!(budgets.model_work.static_triangles, 0);
    assert_eq!(budgets.model_work.source_bytes, 0);
    assert_eq!(pack.models.len(), 1);
}

#[test]
fn failed_rig_sampler_spends_expansion_work_across_layers() {
    let (doc, mut bin) = synthetic_skinned_source();
    write_view_floats(&doc, &mut bin, 4, &[0., 0.]);
    let first = rig_bundle_with_body(
        json!([
            {"model":"PINE","file":"one.glb","animations":{"idle":"move"}},
            {"model":"CEDAR","file":"ONE.GLB","animations":{"idle":"spin"}}
        ]),
        1,
        glb(doc, bin),
    );
    let next = rig_bundle(
        json!([
            {"model":"PINE","file":"one.glb","animations":{"idle":"move"}},
            {"model":"CEDAR","file":"two.glb","animations":{"idle":"move"}}
        ]),
        1,
    );
    let mut budgets = LoadBudgets {
        model_work: resources::ModelWork {
            rig_triangles: 4,
            key_values: 20,
            ..Default::default()
        },
        ..Default::default()
    };
    let storage = budgets.rig_budget;
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&first, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings
            .iter()
            .all(|w| w.contains("animation timestamps must be strictly increasing")),
        "{warnings:?}"
    );
    assert_eq!(budgets.rig_budget, storage);
    assert_eq!(budgets.model_work.rig_triangles, 3);
    assert_eq!(budgets.model_work.key_values, 10);
    let warnings = activate_rig_layer(&next, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("entry 2 skipped (rig keyframe work budget exceeded)"));
    assert_eq!(pack.models.len(), 1);
    assert_eq!(pack.models[&(ArtKind::Vehicles, 0)].entry, 1);
    assert_eq!(budgets.rig_budget.triangles, storage.triangles - 2);
    assert_eq!(budgets.model_work.rig_triangles, 1);
    assert_eq!(budgets.model_work.key_values, 0);
}

#[test]
fn animated_obj_assembled_limit_includes_cached_parts_and_body() {
    let bundle = obj_bundle(
        json!([
            {"model":"PINE","file":"part.obj"},
            animated_obj("CEDAR"),
            {"model":"ASPEN","file":"PART.OBJ","animations":{"idle":"missing"}}
        ]),
        mesh::rig::MAX_ANIMATED_TRIANGLES,
    );
    let mut budgets = LoadBudgets::default();
    let error = stage_rig_layer(&bundle, &mut budgets.rig_budget).unwrap_err();
    assert!(
        error.contains("entry 2") && error.contains("animated model exceeds 16384"),
        "{error}"
    );
    assert_eq!(budgets.rig_budget, RigDecodeBudget::default());
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("entry 2 skipped (animated model exceeds 16384")),
        "{warnings:?}"
    );
    assert!(!pack.models.contains_key(&(ArtKind::Vehicles, 1)));
    let first = &pack.models[&(ArtKind::Vehicles, 0)];
    let last = &pack.models[&(ArtKind::Vehicles, 2)];
    assert!(Arc::ptr_eq(&first.mesh, &last.mesh));
    assert_eq!(
        budgets.rig_budget.triangles,
        MAX_RIG_EXPANDED_TRIS - mesh::rig::MAX_ANIMATED_TRIANGLES
    );
    assert_eq!(
        budgets.triangles,
        resources::PACK_TRIANGLES - mesh::rig::MAX_ANIMATED_TRIANGLES
    );
}

#[test]
fn animated_obj_shared_sources_charge_each_articulated_rest_copy() {
    let names = [
        "PINE", "CEDAR", "ASPEN", "ALDER", "ASH", "BEECH", "BIRCH", "ELM", "OAK", "FIR", "MAPLE",
        "WILLOW",
    ];
    let bundle = obj_bundle(json!(names.map(animated_obj)), 12_000);
    // Lift just the byte ceiling to isolate the cumulative triangle cap.
    let limit = RigDecodeBudget {
        bytes: 32 * 1024 * 1024,
        ..RigDecodeBudget::default()
    };
    let mut budgets = LoadBudgets {
        rig_budget: limit,
        ..LoadBudgets::default()
    };
    let error = stage_rig_layer(&bundle, &mut budgets.rig_budget).unwrap_err();
    assert!(
        error.contains("entry 11") && error.contains("rig triangle budget exceeded"),
        "{error}"
    );
    assert_eq!(budgets.rig_budget, limit);
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.contains("rig triangle budget exceeded"))
            .count(),
        2,
        "{warnings:?}"
    );
    assert_eq!(pack.models.len(), 10);
    for idx in 0..10 {
        let model = &pack.models[&(ArtKind::Vehicles, idx)];
        assert!(model.is_animated());
        assert_eq!(model.assembled_triangles(), 12_001);
    }
    assert_eq!(budgets.triangles, resources::PACK_TRIANGLES - 12_001);
    assert_eq!(
        budgets.rig_budget.triangles,
        MAX_RIG_EXPANDED_TRIS - 10 * 12_001
    );
}

#[test]
fn animated_obj_byte_budget_counts_shared_bodies_once_and_copies_separately() {
    let mut entries = vec![
        json!({"model":"PINE","file":"body.obj"}),
        json!({"model":"CEDAR","file":"BODY.OBJ","animations":{"idle":"missing"}}),
        json!({"model":"ASPEN","file":"body.obj","animations":{"idle":"missing"}}),
    ];
    let shared = obj_bundle(json!(entries), 3);
    let mut measured = RigDecodeBudget::default();
    stage_rig_layer(&shared, &mut measured).unwrap();
    assert_eq!(MAX_RIG_EXPANDED_TRIS - measured.triangles, 1);
    let body_bytes = MAX_RIG_RETAINED_BYTES - measured.bytes;
    let mut both = animated_obj("ALDER");
    both["barrel_file"] = json!("PART.OBJ");
    entries.push(both);
    let bundle = obj_bundle(json!(entries), 3);
    let mut complete = RigDecodeBudget::default();
    stage_rig_layer(&bundle, &mut complete).unwrap();
    assert_eq!(measured.triangles - complete.triangles, 7);
    assert_eq!(
        measured.bytes - complete.bytes,
        3 * body_bytes + 4 * size_of::<mesh::Triangle>() as u64
    );

    let limit = RigDecodeBudget {
        bytes: MAX_RIG_RETAINED_BYTES - complete.bytes - 1,
        ..RigDecodeBudget::default()
    };
    let mut budgets = LoadBudgets {
        rig_budget: limit,
        ..LoadBudgets::default()
    };
    let error = stage_rig_layer(&bundle, &mut budgets.rig_budget).unwrap_err();
    assert!(
        error.contains("entry 4") && error.contains("rig retained byte budget exceeded"),
        "{error}"
    );
    assert_eq!(budgets.rig_budget, limit);
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("entry 4 skipped (rig retained byte budget exceeded)")),
        "{warnings:?}"
    );
    assert_eq!(pack.models.len(), 3);
    for idx in [1, 2] {
        assert!(Arc::ptr_eq(
            &pack.models[&(ArtKind::Vehicles, 0)].mesh,
            &pack.models[&(ArtKind::Vehicles, idx)].mesh
        ));
    }
    assert_eq!(budgets.rig_budget.bytes, limit.bytes - body_bytes);
    assert_eq!(budgets.triangles, resources::PACK_TRIANGLES - 1);
}

#[test]
fn explicit_articulated_infantry_and_buildings_charge_copies_but_legacy_vehicles_do_not() {
    let bundle = obj_bundle(
        json!([
            {"model":"PINE","file":"body.obj","turret_file":"part.obj"},
            {"kind":"Infantry","model":"SCOUT","file":"body.obj","barrel_file":"part.obj"},
            {"kind":"Building","model":"SHED","file":"body.obj","turret_file":"part.obj"}
        ]),
        3,
    );
    let mut budgets = LoadBudgets::default();
    budgets.rig_budget.triangles = 7;
    let error = stage_rig_layer(&bundle, &mut budgets.rig_budget).unwrap_err();
    assert!(
        error.contains("entry 3") && error.contains("rig triangle budget exceeded"),
        "{error}"
    );
    let mut pack = Pack::default();
    let warnings = activate_rig_layer(&bundle, &mut budgets, &mut pack);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("entry 3 skipped (rig triangle budget exceeded)"));
    assert!(pack.models.contains_key(&(ArtKind::Vehicles, 0)));
    assert!(pack.models.contains_key(&(ArtKind::Infantry, 0)));
    assert!(!pack.models.contains_key(&(ArtKind::Buildings, 0)));
    assert_eq!(budgets.rig_budget.triangles, 3);
    assert!(budgets.rig_budget.bytes < MAX_RIG_RETAINED_BYTES);
}
