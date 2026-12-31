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
        self.manifest(json!({"art":"glasnost-art/pack.json"}));
        self.put(
            "glasnost-art/pack.json",
            json!({"version":1,"entries":entries}).to_string(),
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
