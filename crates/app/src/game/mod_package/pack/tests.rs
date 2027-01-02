use std::fs;
use std::path::PathBuf;

use super::*;
use crate::art::tests::{glb, png, triangle};
use crate::game::mod_package::tests::tiny;

#[test]
fn comic_boom_bundle_matches_its_source() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR"));
    let temp = tempfile::tempdir().unwrap();
    let zip = temp.path().join("Comic-Boom.zip");
    let report = pack(&app.join("examples/comic_boom/content"), &zip).unwrap();
    assert_eq!(report["files"], json!(["mod.json", "boom.png"]));
    let shipped = fs::read(app.join("../../site/mods/Comic-Boom.zip")).unwrap();
    assert!(fs::read(zip).unwrap() == shipped, "repack Comic-Boom.zip");
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("glasnost staging ")
            .tempdir()
            .unwrap();
        fs::create_dir(root.path().join("source")).unwrap();
        Self(root)
    }

    fn source(&self) -> PathBuf {
        self.0.path().join("source")
    }

    fn put(&self, name: &str, data: impl AsRef<[u8]>) {
        let path = self.source().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data).unwrap();
    }

    fn manifest(&self, mut fields: Value) {
        fields["schema"] = json!(1);
        fields["name"] = json!("Gate");
        self.put("mod.json", fields.to_string());
    }

    fn art(&self, entries: Value) {
        self.art_v(1, entries);
    }

    fn art_v(&self, version: u32, entries: Value) {
        self.manifest(json!({"art":"glasnost-art/pack.json"}));
        self.put(
            "glasnost-art/pack.json",
            json!({"version":version,"entries":entries}).to_string(),
        );
    }

    fn build(&self, out: &str) -> Value {
        let out = self.0.path().join(out);
        let report = pack(&self.source(), &out).unwrap();
        let data = fs::read(out).unwrap();
        let archive = zip::ZipArchive::new(Cursor::new(&data)).unwrap();
        let names: Vec<_> = archive.file_names().map(|n| n.unwrap()).collect();
        assert_eq!(
            report,
            json!({"ok":true,"scope":"pack","name":"Gate","files":names,"bytes":data.len()})
        );
        assert_eq!(ModPackage::parse(&data).unwrap().name(), "Gate");
        report["files"].clone()
    }

    fn rejects(&self, expected: &str) {
        let dest = self.0.path().join("failed.zip");
        let why = pack(&self.source(), &dest).unwrap_err();
        assert!(!dest.exists(), "{why}");
        assert!(why.contains(expected), "{expected}: {why}");
    }
}

#[test]
fn failed_write_leaves_the_name_available_and_concurrent_creators_win() {
    let dir = Folder::new();
    let output = dir.0.path().join("new.zip");
    let error = publish_new(&output, |file| {
        file.write_all(b"partial")?;
        Err(std::io::Error::other("write failed"))
    })
    .unwrap_err();
    assert!(error.contains("Cannot write ZIP"));
    assert!(!output.exists());
    assert_eq!(fs::read_dir(dir.0.path()).unwrap().count(), 1);
    let error = publish_new(&output, |file| {
        file.write_all(b"finished")?;
        fs::write(&output, b"another author")
    })
    .unwrap_err();
    assert!(error.contains("new filename"));
    assert_eq!(fs::read(output).unwrap(), b"another author");
}

#[test]
fn only_declared_members_in_stable_order_with_original_spelling() {
    let dir = Folder::new();
    dir.manifest(json!({
        "rules":["base/RULES.jsonc","Base/Extra.jsonc"],
        "ai":"ai/seat.lua",
        "scripts":[{"file":"effect.lua","events":["start"]}],
        "maps":[{"name":"Quartz","file":"a.map"}],
        "generators":[{"name":"Shore","file":"coast.lua"}]
    }));
    let rules = br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":4100}}}}"#;
    dir.put("Base/Rules.jsonc", rules);
    dir.put("Base/Extra.jsonc", rules);
    dir.put("AI/seat.lua", "return");
    dir.put("effect.lua", "game.notify('ready')");
    dir.put("coast.lua", "map.require_version(1)");
    dir.put("a.map", tiny().text());
    dir.put(".hidden", "private");
    dir.put("Base/draft.jsonc", "private");
    dir.put("old.zip", "private");
    dir.put("glasnost-art/pack.json", "private");
    let files = dir.build("first.zip");
    assert_eq!(
        files,
        json!([
            "mod.json",
            "Base/Rules.jsonc",
            "Base/Extra.jsonc",
            "AI/seat.lua",
            "coast.lua",
            "a.map",
            "effect.lua"
        ])
    );
    dir.put("Base/draft.jsonc", "different private contents");
    assert_eq!(dir.build("another.zip"), files);
    let bytes = fs::read(dir.0.path().join("first.zip")).unwrap();
    assert_eq!(bytes, fs::read(dir.0.path().join("another.zip")).unwrap());
    dir.put("effect.lua", "return");
    let path = dir.0.path().join("first.zip");
    assert!(
        pack(&dir.source(), &path)
            .unwrap_err()
            .contains("new filename")
    );
    assert_eq!(fs::read(path).unwrap(), bytes);
    let input = dir.source().join("mod.json");
    let original = fs::read(&input).unwrap();
    assert!(pack(&dir.source(), &input).is_err());
    assert_eq!(fs::read(input).unwrap(), original);
}

#[test]
fn every_grid_must_fit_even_when_an_icon_used_the_image_first() {
    let dir = Folder::new();
    dir.art(json!([
        {"icon":"Plane","file":"sheet.png"},
        {"sprite":"example.shp","file":"SHEET.PNG","columns":2}
    ]));
    dir.put("glasnost-art/sheet.png", png(3, 1, [255; 4]));
    dir.rejects("divide image dimensions");
    dir.put("glasnost-art/sheet.png", png(1026, 1, [255; 4]));
    dir.rejects("512 pixels");
    dir.put("glasnost-art/sheet.png", png(1024, 1, [255; 4]));
    assert_eq!(dir.build("valid.zip").as_array().unwrap().len(), 3);
}

#[test]
fn follows_obj_mtl_and_external_texture_once() {
    let dir = Folder::new();
    dir.art(json!([
        {"model":"Vehicle","file":"hull.obj"},
        {"model":"Aircraft","file":"HULL.OBJ"},
        {"icon":"Plane","file":"coat.png"}
    ]));
    dir.put("glasnost-art/Hull.obj",
        "mtllib paint.mtl\nv 0 0 0\nv 1 0 0\nv 0 0 1\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl gold\nf 1/1 2/2 3/3\n");
    dir.put("glasnost-art/paint.mtl", "newmtl gold\nmap_Kd Coat.PNG\n");
    dir.put("glasnost-art/unused.png", "private");
    dir.rejects("Coat.PNG");
    dir.put("glasnost-art/coat.png", png(2, 1, [255; 4]));
    assert_eq!(
        dir.build("output.zip"),
        json!([
            "mod.json",
            "glasnost-art/pack.json",
            "glasnost-art/Hull.obj",
            "glasnost-art/paint.mtl",
            "glasnost-art/coat.png"
        ])
    );
    dir.put(
        "glasnost-art/paint.mtl",
        "newmtl gold\nmap_Kd ../private.png\n",
    );
    dir.rejects("plain file name");
}

#[test]
fn gltf_and_glb_share_textures_and_package_external_buffers() {
    let dir = Folder::new();
    dir.art(json!([{"model":"Hull","file":"a.gltf"},{"model":"Boat","file":"b.glb"}]));
    let (mut doc, data) = triangle(4);
    doc["images"] = json!([{"uri":"paint.png"}]);
    doc["textures"] = json!([{"source":0}]);
    doc["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    dir.put("glasnost-art/a.gltf", doc.to_string());
    dir.put("glasnost-art/b.glb", glb(doc, data.clone()));
    dir.put("glasnost-art/unused.bin", "private");
    dir.rejects("LOCAL.BIN");
    dir.put("glasnost-art/local.bin", data);
    dir.rejects("paint.png");
    dir.put("glasnost-art/paint.png", png(1, 2, [255; 4]));
    assert_eq!(
        dir.build("output.zip"),
        json!([
            "mod.json",
            "glasnost-art/pack.json",
            "glasnost-art/a.gltf",
            "glasnost-art/local.bin",
            "glasnost-art/paint.png",
            "glasnost-art/b.glb"
        ])
    );
}

#[test]
fn rejects_broken_manifests_bad_inputs_and_runtime_reader_errors_before_writing() {
    let dir = Folder::new();
    dir.put(
        "mod.json",
        r#"{"schema":1,"name":"Gate","ai":"x.lua","ai":"y.lua"}"#,
    );
    dir.rejects("duplicate field");
    dir.manifest(json!({"ai":"bad.exe"}));
    dir.rejects(".lua");
    for name in [
        "../bad.lua",
        "/bad.lua",
        r"bad\x.lua",
        ".private.lua",
        "x//y.lua",
        "a/b/c/d/e/f/g/h/i.lua",
    ] {
        dir.manifest(json!({"ai":name}));
        dir.rejects("relative ZIP");
    }
    dir.manifest(json!({"ai":"bad.lua"}));
    dir.rejects("Missing");
    dir.put("bad.lua", "impossible(");
    dir.rejects("Lua");
    dir.put("bad.lua", "return");
    dir.manifest(json!({"ai":"bad.lua","scripts":[{"file":"Bad.Lua","every":1}]}));
    dir.rejects("Already declared");
    dir.art(json!([{"icon":"Boat","file":"../outside.png"}]));
    dir.rejects("invalid file name");
    dir.art(json!([{"icon":"Boat","file":"icon.png"}]));
    dir.put("glasnost-art/icon.png", "not an image");
    dir.rejects("image header");
}

#[test]
fn size_checks_precede_read_and_decode() {
    let dir = Folder::new();
    for (fields, name, limit) in [
        (
            json!({"ai":"bot.lua"}),
            "bot.lua",
            glasnost_ai::lua::SOURCE_LIMIT,
        ),
        (
            json!({"id":"base","modules":[{"name":"a","file":"a.lua"}],"exports":{"modules":["a"]}}),
            "a.lua",
            glasnost_ai::lua::SOURCE_LIMIT,
        ),
        (
            json!({"id":"base","exports":{"rules":[{"name":"a","file":"a.jsonc"}]}}),
            "a.jsonc",
            user_rules::MAX_BYTES,
        ),
        (
            json!({"id":"base","exports":{"assets":[{"name":"a","file":"a.png","columns":1,"rows":1}]}}),
            "a.png",
            art::EffectGrid::MAX_BYTES,
        ),
        (
            json!({"rules":["deal.jsonc"]}),
            "deal.jsonc",
            user_rules::MAX_BYTES,
        ),
        (
            json!({"maps":[{"name":"Map","file":"m.map"}]}),
            "m.map",
            layout::MAX_MAP,
        ),
        (
            json!({"art":"glasnost-art/pack.json"}),
            "glasnost-art/pack.json",
            128 * 1024,
        ),
        (
            json!({"ai":"bot.lua"}),
            "mod.json",
            archive::MAX_MANIFEST as usize,
        ),
    ] {
        dir.manifest(fields);
        dir.put(name, "");
        File::options()
            .write(true)
            .open(dir.source().join(name))
            .unwrap()
            .set_len(limit as u64 + 1)
            .unwrap();
        dir.rejects(&format!("{limit} bytes"));
    }
}

#[cfg(unix)]
#[test]
fn refuses_links_in_inputs_and_preserves_existing_destinations() {
    use std::os::unix::fs::symlink;
    let dir = Folder::new();
    let outside = dir.0.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let path = outside.join("first.lua");
    fs::write(&path, "return").unwrap();
    dir.manifest(json!({"ai":"first.lua"}));
    symlink(&path, dir.source().join("first.lua")).unwrap();
    dir.rejects("links");
    dir.manifest(json!({
        "id":"base","modules":[{"name":"first","file":"first.lua"}],"exports":{"modules":["first"]}
    }));
    dir.rejects("links");
    dir.manifest(json!({"ai":"alias/first.lua"}));
    symlink(&outside, dir.source().join("alias")).unwrap();
    dir.rejects("links");
    let link = dir.0.path().join("link");
    symlink(dir.source(), &link).unwrap();
    dir.manifest(json!({"ai":"valid.lua"}));
    dir.put("valid.lua", "return");
    let output = dir.0.path().join("output.zip");
    assert!(pack(&link.join("."), &output).is_err());
    assert!(!output.exists());
    symlink(&path, &output).unwrap();
    assert!(pack(&dir.source(), &output).is_err());
    assert_eq!(fs::read(path).unwrap(), b"return");
}

#[test]
fn case_collisions_on_case_sensitive_sources_never_pick_a_winner() {
    let dir = Folder::new();
    dir.manifest(json!({"ai":"bot.lua"}));
    dir.put("bot.lua", "return");
    if File::create_new(dir.source().join("BOT.LUA")).is_ok() {
        dir.rejects("Ambiguous");
    }
}

fn crc32_ieee(type_and_data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in type_and_data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

/// Insert a valid ancillary PNG chunk (`glAs`) before `IEND` so the file
/// exceeds `min_len` bytes while staying fast to construct and decode.
fn padded_png(w: u32, h: u32, rgba: [u8; 4], min_len: usize) -> Vec<u8> {
    let mut bytes = png(w, h, rgba);
    const IEND: &[u8] = b"\x00\x00\x00\x00IEND\xae\x42\x60\x82";
    assert!(bytes.ends_with(IEND));
    let body_len = min_len.saturating_sub(bytes.len() + 12);
    bytes.truncate(bytes.len() - IEND.len());
    let mut chunk = Vec::with_capacity(4 + body_len);
    chunk.extend_from_slice(b"glAs");
    chunk.resize(4 + body_len, b'a');
    let crc = crc32_ieee(&chunk);
    bytes.extend_from_slice(&(body_len as u32).to_be_bytes());
    bytes.extend_from_slice(&chunk);
    bytes.extend_from_slice(&crc.to_be_bytes());
    bytes.extend_from_slice(IEND);
    assert!(bytes.len() >= min_len);
    bytes
}

#[test]
fn version_2_art_pack_supports_hd_entries_and_over_4m_pixel_sheets() {
    let dir = Folder::new();
    let (doc, data) = triangle(4);
    let model = glb(doc, data);
    // 2560x2048 = 5,242,880 px (> v1 4 Mi-px cap); cell 1280x1024 at scale 4 -> logical 320x256.
    let big_sheet = png(2560, 2048, [100, 150, 200, 255]);
    dir.put("glasnost-art/hd2.png", png(4, 2, [255; 4]));
    dir.put("glasnost-art/hd4.png", &big_sheet);
    dir.put("glasnost-art/icon2.png", png(4, 4, [255; 4]));
    dir.put("glasnost-art/icon4.png", png(8, 8, [255; 4]));
    dir.put("glasnost-art/hull2.glb", &model);
    dir.put("glasnost-art/hull4.glb", &model);

    dir.art_v(
        2,
        json!([
            {"sprite":"tank.shp","file":"hd2.png","columns":2,"rows":1,"scale":2},
            {"sprite":"plane.shp","file":"hd4.png","columns":2,"rows":2,"scale":4},
            {"icon":"Tank","file":"icon2.png","scale":2},
            {"icon":"Plane","file":"icon4.png","scale":4},
            {"model":"Tank","file":"hull2.glb","scale":2},
            {"model":"Plane","file":"hull4.glb","scale":4}
        ]),
    );
    assert_eq!(dir.build("hd-v2.zip").as_array().unwrap().len(), 8);

    // Version 1 rejects `scale` on sprite, model, and icon entries.
    for entry in [
        json!({"sprite":"tank.shp","file":"hd2.png","columns":2,"rows":1,"scale":2}),
        json!({"model":"Tank","file":"hull2.glb","scale":2}),
        json!({"icon":"Tank","file":"icon2.png","scale":2}),
    ] {
        dir.art_v(1, json!([entry]));
        dir.rejects("scale requires pack version 2");
    }

    // Version 1 rejects sheets above the 4 Mi-pixel limit (5x4 cells of 512x512).
    dir.art_v(
        1,
        json!([{"sprite":"plane.shp","file":"hd4.png","columns":5,"rows":4}]),
    );
    dir.rejects("pixel limit");
}

#[test]
fn version_2_art_pack_rejects_bad_cells_and_null_scale() {
    let dir = Folder::new();
    let (doc, data) = triangle(4);
    dir.put("glasnost-art/hull.glb", glb(doc, data));
    dir.put("glasnost-art/icon.png", png(2, 2, [255; 4]));

    // 6x4 with columns: 2 -> 3x4 cell, not divisible by scale 2.
    dir.put("glasnost-art/sheet.png", png(6, 4, [255; 4]));
    dir.art_v(
        2,
        json!([{"sprite":"tank.shp","file":"sheet.png","columns":2,"rows":1,"scale":2}]),
    );
    dir.rejects("divisible by scale");

    // 1026x2 with columns: 1, scale: 2 -> 513x1 logical cell (> 512 px cap).
    dir.put("glasnost-art/wide.png", png(1026, 2, [255; 4]));
    dir.art_v(
        2,
        json!([{"sprite":"tank.shp","file":"wide.png","columns":1,"rows":1,"scale":2}]),
    );
    dir.rejects("512 pixels");

    // Explicit `"scale": null` is rejected in both version 1 and version 2.
    for version in [1, 2] {
        for entry in [
            json!({"sprite":"tank.shp","file":"sheet.png","columns":2,"rows":1,"scale":null}),
            json!({"model":"Tank","file":"hull.glb","scale":null}),
            json!({"icon":"Tank","file":"icon.png","scale":null}),
        ] {
            dir.art_v(version, json!([entry]));
            dir.rejects("invalid art entry");
        }
    }
}

#[test]
fn hd_vehicle_destroyed_packing_and_byte_limits() {
    let dir = Folder::new();

    // Scale 2 packs cleanly.
    dir.put("fx2.png", png(4, 2, [255, 128, 0, 255]));
    dir.manifest(json!({
        "vehicle_destroyed": {"file":"fx2.png","columns":2,"rows":1,"scale":2}
    }));
    assert_eq!(dir.build("fx2.zip"), json!(["mod.json", "fx2.png"]));

    // Scale 4 packs cleanly.
    dir.put("fx4.png", png(8, 4, [255, 128, 0, 255]));
    dir.manifest(json!({
        "vehicle_destroyed": {"file":"fx4.png","columns":2,"rows":1,"scale":4}
    }));
    assert_eq!(dir.build("fx4.zip"), json!(["mod.json", "fx4.png"]));

    // A valid PNG just over 4 MiB is rejected at scale 1, accepted at scale 2.
    let over_4m = padded_png(
        4,
        2,
        [255, 64, 32, 255],
        crate::art::EffectGrid::MAX_BYTES + 1024,
    );
    assert!(over_4m.len() > crate::art::EffectGrid::MAX_BYTES);
    assert!(over_4m.len() < crate::art::EffectGrid::HD_MAX_BYTES);
    dir.put("big_fx.png", &over_4m);

    dir.manifest(json!({
        "vehicle_destroyed": {"file":"big_fx.png","columns":2,"rows":1,"scale":1}
    }));
    dir.rejects(&format!("{} bytes", crate::art::EffectGrid::MAX_BYTES));

    dir.manifest(json!({
        "vehicle_destroyed": {"file":"big_fx.png","columns":2,"rows":1,"scale":2}
    }));
    assert_eq!(dir.build("big_fx2.zip"), json!(["mod.json", "big_fx.png"]));
    let data = fs::read(dir.0.path().join("big_fx2.zip")).unwrap();
    let pkg = ModPackage::parse(&data).unwrap();
    let sheet = pkg.vehicle_destroyed.as_ref().unwrap();
    assert_eq!(sheet.scale, 2);
    assert_eq!(sheet.physical_size, (2, 2));
    assert_eq!(sheet.logical_size, (1, 1));
}

#[test]
fn hd_vehicle_destroyed_rejects_bad_cells_and_scales() {
    let dir = Folder::new();
    dir.put("fx.png", png(6, 2, [255; 4]));

    // 6x2 with columns: 2 -> 3x2 cell, not divisible by scale 2.
    dir.manifest(json!({
        "vehicle_destroyed": {"file":"fx.png","columns":2,"rows":1,"scale":2}
    }));
    dir.rejects("divisible by scale");

    for bad_scale in [0, 5] {
        dir.manifest(json!({
            "vehicle_destroyed": {"file":"fx.png","columns":2,"rows":1,"scale":bad_scale}
        }));
        dir.rejects("scale must be between 1 and 4");
    }
}

#[test]
fn articulated_model_pack_follows_turret_and_barrel_sidecars() {
    let dir = Folder::new();
    dir.art(json!([{
        "model": "Tank",
        "file": "hull.obj",
        "turret_file": "turret.obj",
        "barrel_file": "barrel.obj",
        "turret_offset": [0.0, 0.5, 0.0],
        "barrel_offset": [0.0, 0.1, 0.4]
    }]));
    dir.put(
        "glasnost-art/hull.obj",
        "v -1 0 -1\nv 1 0 -1\nv 0 1 1\nf 1 2 3\n",
    );
    dir.put(
        "glasnost-art/turret.obj",
        "mtllib turret.mtl\nv -0.5 0 -0.5\nv 0.5 0 -0.5\nv 0 0.5 0.5\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl paint\nf 1/1 2/2 3/3\n",
    );
    dir.put(
        "glasnost-art/turret.mtl",
        "newmtl paint\nmap_Kd turret_tex.png\n",
    );
    dir.put("glasnost-art/turret_tex.png", png(2, 2, [50, 200, 50, 255]));
    dir.put(
        "glasnost-art/barrel.obj",
        "v -0.1 0 0\nv 0.1 0 0\nv 0 0.1 1\nf 1 2 3\n",
    );
    assert_eq!(
        dir.build("articulated.zip"),
        json!([
            "mod.json",
            "glasnost-art/pack.json",
            "glasnost-art/hull.obj",
            "glasnost-art/turret.obj",
            "glasnost-art/turret.mtl",
            "glasnost-art/turret_tex.png",
            "glasnost-art/barrel.obj"
        ])
    );

    // Explicit null or out-of-range offsets must be rejected.
    dir.art(json!([{
        "model": "Tank",
        "file": "hull.obj",
        "turret_file": null
    }]));
    dir.rejects("invalid art entry");
    dir.art(json!([{
        "model": "Tank",
        "file": "hull.obj",
        "turret_offset": [2000.0, 0.0, 0.0]
    }]));
    dir.rejects("offset out of range");
}

#[test]
fn effects_pack_supports_destroyed_and_anim_hooks_and_shared_pngs() {
    let dir = Folder::new();
    dir.put("boom.png", png(8, 4, [255, 80, 10, 255]));
    dir.put("flash.png", png(16, 8, [40, 180, 255, 255]));
    dir.manifest(json!({
        "effects": [
            {"on": "destroyed", "target": "MESKIFF", "file": "boom.png", "columns": 2, "rows": 1},
            {"on": "destroyed", "target": "CARX", "file": "boom.png", "columns": 2, "rows": 1, "offset": [0, -8]},
            {"on": "anim", "target": "ART-EXP1", "file": "flash.png", "columns": 2, "rows": 1, "scale": 2}
        ]
    }));
    // `boom.png` is referenced twice but packed once in deterministic order.
    assert_eq!(
        dir.build("effects.zip"),
        json!(["mod.json", "boom.png", "flash.png"])
    );

    // Missing target on `anim` effect is rejected.
    dir.manifest(json!({
        "effects": [
            {"on": "anim", "file": "boom.png", "columns": 2, "rows": 1}
        ]
    }));
    dir.rejects("requires a target");
}

#[test]
fn pack_surfaces_optional_manifest_metadata_when_present() {
    let dir = Folder::new();
    dir.put("bot.lua", "return");
    dir.manifest(json!({
        "id": "gate-ai",
        "version": "1.0.0",
        "author": "Test Author",
        "description": "Custom AI opponent.",
        "target_game": "free",
        "requires": ["core-rules"],
        "conflicts": ["old-ai"],
        "load_after": ["base-ai"],
        "ai": "bot.lua"
    }));
    let out = dir.0.path().join("meta.zip");
    let report = pack(&dir.source(), &out).unwrap();
    assert_eq!(report["ok"], json!(true));
    assert_eq!(report["name"], json!("Gate"));
    assert_eq!(report["id"], json!("gate-ai"));
    assert_eq!(report["version"], json!("1.0.0"));
    assert_eq!(report["author"], json!("Test Author"));
    assert_eq!(report["description"], json!("Custom AI opponent."));
    assert_eq!(report["target_game"], json!("free"));
    assert_eq!(report["requires"], json!(["core-rules"]));
    assert_eq!(report["conflicts"], json!(["old-ai"]));
    assert_eq!(report["load_after"], json!(["base-ai"]));
}

#[test]
fn pack_includes_strings_json_and_rejects_invalid() {
    let dir = Folder::new();
    dir.put(
        "strings.json",
        json!({
            "schema": 1,
            "labels": {"NAME:E1": "Rifle Trooper"},
            "units": {"LANTERN": "Relay Rover"},
            "countries": {"Frost": "Northern Frost"}
        })
        .to_string(),
    );
    dir.manifest(json!({"strings": "strings.json"}));
    assert_eq!(
        dir.build("strings.zip"),
        json!(["mod.json", "strings.json"])
    );

    dir.put(
        "strings.json",
        r#"{"schema":1,"labels":{"A":"line1\nline2"}}"#,
    );
    assert_eq!(
        dir.build("multiline_label.zip"),
        json!(["mod.json", "strings.json"])
    );

    dir.put("strings.json", r#"{"schema":1,"labels":{"A":"bad\rline"}}"#);
    dir.rejects("control characters");
    dir.put("strings.json", r#"{"schema":1,"units":{"A":"bad\nline"}}"#);
    dir.rejects("control characters");
}

#[test]
fn pack_stages_audio_manifest_and_referenced_files_deterministically() {
    use glasnost_fmt::aud::{AudCompression, AudWriter};
    use glasnost_fmt::pcm::Pcm;

    let pcm = Pcm::synthetic_tone(11025, 1, 256, 40, 6000, 7);
    let wav = pcm.to_wav();
    let aud = AudWriter {
        compression: AudCompression::Ima,
        pcm,
        chunk_frames: 128,
    }
    .write();

    let dir = Folder::new();
    dir.manifest(json!({"audio": "audio/audio.json"}));
    dir.put(
        "audio/audio.json",
        json!({
            "schema": 1,
            "sounds": {
                "Zeta": {"files": ["audio/z.aud"]},
                "Alpha": {"files": ["audio/shared.wav", "audio/z.aud"]}
            },
            "speech": {
                "EVA_Ping": {"file": "audio/shared.wav", "sides": ["allied"]}
            },
            "music": [
                {"id": "MOD_THEME", "name": "Test Theme", "file": "audio/theme.wav"}
            ]
        })
        .to_string(),
    );
    dir.put("audio/shared.wav", &wav);
    dir.put("audio/z.aud", &aud);
    dir.put("audio/theme.wav", &wav);
    dir.put("audio/unused.wav", &wav);

    let files = dir.build("audio1.zip");
    assert_eq!(
        files,
        json!([
            "mod.json",
            "audio/audio.json",
            "audio/shared.wav",
            "audio/z.aud",
            "audio/theme.wav"
        ])
    );
    // Deterministic byte-for-byte repack.
    assert_eq!(dir.build("audio2.zip"), files);
    assert_eq!(
        fs::read(dir.0.path().join("audio1.zip")).unwrap(),
        fs::read(dir.0.path().join("audio2.zip")).unwrap()
    );

    // Corrupt WAV is rejected before publishing the ZIP.
    dir.put("audio/theme.wav", b"not a wav");
    dir.rejects("WAV");
}

#[test]
fn pack_stages_named_ais_deterministically_and_rejects_overlap() {
    let dir = Folder::new();
    dir.manifest(json!({
        "ai": "ai/legacy.lua",
        "ais": [
            {"name": "Rusher", "file": "ai/rusher.lua"},
            {"name": "Turtle", "file": "ai/turtle.lua"}
        ]
    }));
    dir.put("ai/legacy.lua", "return");
    dir.put("ai/rusher.lua", "memory.mode = 'rush'");
    dir.put("ai/turtle.lua", "memory.mode = 'turtle'");
    dir.put("ai/unused.lua", "private");

    let files = dir.build("ais1.zip");
    assert_eq!(
        files,
        json!([
            "mod.json",
            "ai/legacy.lua",
            "ai/rusher.lua",
            "ai/turtle.lua"
        ])
    );
    assert_eq!(dir.build("ais2.zip"), files);
    assert_eq!(
        fs::read(dir.0.path().join("ais1.zip")).unwrap(),
        fs::read(dir.0.path().join("ais2.zip")).unwrap()
    );

    // Same file referenced by `ai` and `ais` is rejected before writing.
    dir.manifest(json!({
        "ai": "ai/rusher.lua",
        "ais": [{"name": "Rusher", "file": "AI/RUSHER.LUA"}]
    }));
    dir.rejects("Already declared");
}

#[test]
fn pack_bytes_and_read_inputs_preserve_mixed_zip_and_dir_order() {
    use crate::game::mod_package::{ModInput, ModLibrary, load_mod_set};

    let dir_a = Folder::new();
    dir_a.put("a.lua", "memory.a = 1");
    dir_a.put(
        "mod.json",
        json!({"schema": 1, "name": "DirAlpha", "ai": "a.lua"}).to_string(),
    );

    let dir_b = Folder::new();
    dir_b.put("b.lua", "memory.b = 2");
    dir_b.put(
        "mod.json",
        json!({"schema": 1, "name": "ZipBeta", "ai": "b.lua"}).to_string(),
    );
    let zip_b = dir_b.0.path().join("beta.zip");
    pack(&dir_b.source(), &zip_b).unwrap();

    // `pack_bytes` produces the exact same bytes as `pack` on disk, with zero temp files.
    let (in_mem, names) = pack_bytes(&dir_b.source()).unwrap();
    assert_eq!(names, ["mod.json", "b.lua"]);
    assert_eq!(in_mem.as_ref(), fs::read(&zip_b).unwrap().as_slice());

    let dir_c = Folder::new();
    dir_c.put("c.lua", "memory.c = 3");
    dir_c.put(
        "mod.json",
        json!({"schema": 1, "name": "DirGamma", "scripts": [{"file": "c.lua", "events": ["start"]}]}).to_string(),
    );

    let inputs = [
        ModInput::Dir(dir_a.source()),
        ModInput::Zip(zip_b),
        ModInput::Dir(dir_c.source()),
    ];
    let library = ModLibrary::read_inputs(&inputs).unwrap();
    assert_eq!(library.entries.len(), 3);
    assert_eq!(library.entries[0].package.name(), "DirAlpha");
    assert_eq!(
        library.entries[0].source_dir.as_deref(),
        Some(dir_a.source().as_path())
    );
    assert_eq!(library.entries[1].package.name(), "ZipBeta");
    assert!(library.entries[1].source_dir.is_none());
    assert_eq!(library.entries[2].package.name(), "DirGamma");
    assert_eq!(
        library.entries[2].source_dir.as_deref(),
        Some(dir_c.source().as_path())
    );

    let set = load_mod_set(&inputs).unwrap();
    assert_eq!(set.scripts().len(), 1);
    assert!(set.ai().is_some());
}

#[test]
fn library_pack_is_deterministic_and_imports_never_read_local_files() {
    let dir = Folder::new();
    dir.manifest(json!({
        "id":"base", "version":"1",
        "modules":[
            {"name":"geom.line","file":"lib/impl.lua"},
            {"name":"helper","file":"lib/private.lua"}
        ],
        "exports":{
            "modules":["geom.line"],
            "rules":[{"name":"setup","file":"rules/base.jsonc"}],
            "assets":[{"name":"fx.flash","file":"vfx/flash.png","columns":2,"rows":1,"scale":2,"offset":[0,-6]}]
        }
    }));
    dir.put("Lib/Impl.LUA", "return require('helper')");
    dir.put("Lib/private.lua", "return 7");
    dir.put(
        "rules/base.jsonc",
        br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":4100}}}}"#,
    );
    dir.put("vfx/flash.png", png(4, 2, [255; 4]));
    dir.put("Lib/draft.lua", "invalid draft");
    let out = dir.0.path().join("base.zip");
    let report = pack(&dir.source(), &out).unwrap();
    assert_eq!(
        report["files"],
        json!([
            "mod.json",
            "rules/base.jsonc",
            "Lib/Impl.LUA",
            "Lib/private.lua",
            "vfx/flash.png"
        ])
    );
    let bytes = fs::read(out).unwrap();
    let provider = ModPackage::parse(&bytes).unwrap();
    assert_eq!(provider.effect_count(), 0);
    assert!(provider.rules.is_empty());
    dir.put("Lib/draft.lua", "return 99");
    assert_eq!(
        pack_bytes(&dir.source()).unwrap().0.as_ref(),
        bytes.as_slice()
    );

    let pins = json!([{"id":"base","version":"1","sha256":provider.sha256_hex()}]);
    dir.manifest(json!({
        "dependencies":pins,
        "ai":"bot.lua",
        "imports":{
            "modules":[{"from":"base","name":"geom.line","as":"common.line"}],
            "rules":[{"from":"base","name":"setup"}],
            "assets":[{"from":"base","name":"fx.flash","on":"anim","target":"signal"}]
        }
    }));
    dir.put("bot.lua", "memory.n = require('common.line')");
    dir.put("common/line.lua", "invalid draft");
    let report = pack(&dir.source(), &dir.0.path().join("consumer.zip")).unwrap();
    assert_eq!(report["files"], json!(["mod.json", "bot.lua"]));
    assert_eq!(report["dependencies"], pins);
}

#[test]
fn library_inputs_require_dedicated_members_and_safe_paths() {
    let dir = Folder::new();
    dir.put("same.lua", "return 1");
    dir.manifest(json!({"ai":"same.lua","modules":[{"name":"mod","file":"SAME.lua"}]}));
    dir.rejects("Already declared");
    dir.put("same.jsonc", "{}");
    dir.manifest(json!({
        "id":"provider","rules":["same.jsonc"],
        "exports":{"rules":[{"name":"setup","file":"Same.JSONC"}]}
    }));
    dir.rejects("Already declared");
    for (fields, reason) in [
        (
            json!({"id":"base","modules":[{"name":"x","file":"../x.lua"}],"exports":{"modules":["x"]}}),
            "relative ZIP",
        ),
        (
            json!({"id":"base","exports":{"rules":[{"name":"r","file":"../x.jsonc"}]}}),
            "relative ZIP",
        ),
        (
            json!({"id":"base","exports":{"assets":[{"name":"a","file":"/x.png","columns":1,"rows":1}]}}),
            "relative ZIP",
        ),
        (
            json!({"id":"base","modules":[{"name":"x","file":"x.txt"}],"exports":{"modules":["x"]}}),
            ".lua",
        ),
        (
            json!({"id":"base","exports":{"rules":[{"name":"r","file":"x.json"}]}}),
            ".jsonc",
        ),
        (
            json!({"id":"base","exports":{"assets":[{"name":"a","file":"x.jpg","columns":1,"rows":1}]}}),
            ".png",
        ),
    ] {
        dir.manifest(fields);
        dir.rejects(reason);
    }
}

#[test]
fn library_limits_apply_before_reading_excess_inputs() {
    let dir = Folder::new();
    let mut modules = Vec::new();
    for i in 0..8 {
        let path = format!("m{i}.lua");
        dir.put(&path, " ".repeat(glasnost_ai::lua::SOURCE_LIMIT));
        modules.push(json!({"name":format!("m{i}"),"file":path}));
    }
    dir.manifest(json!({"id":"base","modules":modules,"exports":{"modules":["m0"]}}));
    assert_eq!(pack_bytes(&dir.source()).unwrap().1.len(), 9);
    dir.put("extra.lua", " ");
    modules.push(json!({"name":"extra","file":"extra.lua"}));
    dir.manifest(json!({"id":"base","modules":modules,"exports":{"modules":["m0"]}}));
    dir.rejects("remaining limit of 0 bytes");

    let paths: Vec<_> = (0..user_rules::MAX_FILES)
        .map(|i| format!("r{i}.jsonc"))
        .collect();
    dir.manifest(json!({"id":"base","rules":paths,"exports":{"rules":[{"name":"extra","file":"extra.jsonc"}]}}));
    dir.rejects("32 rules files");
    dir.manifest(
        json!({"rules":paths,"dependencies":[{"id":"base","version":"1"}],
        "imports":{"rules":[{"from":"base","name":"extra"}]}}),
    );
    dir.rejects("32 rules files");
}
