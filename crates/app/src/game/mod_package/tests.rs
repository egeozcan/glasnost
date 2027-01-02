//! All inputs here are synthetic, including the complete tiny skirmish layout.

use std::io::{Cursor, Write};

use glasnost_convert::map::synth::{MapText, Record, record_bytes};
use glasnost_fmt::mappack::ISO_TILE_LEN;
use glasnost_map::Footprint;
use serde_json::json;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::*;

pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, data) in files {
        let options = SimpleFileOptions::default().compression_method(if data.len() < 1024 {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        });
        if name.ends_with('/') {
            zip.add_directory(name, options).unwrap();
        } else {
            zip.start_file(name, options).unwrap();
            zip.write_all(data).unwrap();
        }
    }
    zip.finish().unwrap().into_inner()
}

fn error(files: &[(&str, &[u8])]) -> String {
    ModPackage::parse(&zip(files)).unwrap_err()
}

const AI: &[u8] = br#"{"schema":1,"name":"Dawn","ai":"AI/first.lua"}"#;
const SIMPLE: &[u8] = b"function tick() return 7 end";
const RULE: &[u8] = br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":4100}}}}"#;
const ART: &[u8] = br#"{"version":1,"entries":[{"model":"BEAM","file":"beam.obj"}]}"#;

#[test]
fn vehicle_effects_require_a_bounded_png_grid() {
    let png = art::tests::png(4, 2, [255; 4]);
    let invalid = |grid, data: &[u8]| {
        let manifest = json!({"schema":1,"name":"Flash","vehicle_destroyed":grid});
        error(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("fx.png", data),
        ])
    };
    for grid in [
        json!(null),
        json!(["fx.png", 1, 1]),
        json!({"file":"fx.png","columns":1,"rows":1,"repeat":true}),
        json!({"file":"fx.png","columns":1,"rows":0}),
        json!({"file":"fx.png","columns":13,"rows":5}),
        json!({"file":"fx.png","columns":1,"rows":1,"offset":[0,-513]}),
        json!({"file":"fx.png","columns":3,"rows":2}),
    ] {
        assert!(invalid(grid, &png).contains("vehicle_destroyed"));
    }
    let grid = json!({"file":"fx.png","columns":1,"rows":1});
    assert!(invalid(grid.clone(), b"fake").contains("header"));
    let wide = art::tests::png(513, 4, [255; 4]);
    assert!(invalid(grid, &wide).contains("512 pixels"));
}

#[test]
fn last_vehicle_effect_wins_independently_of_the_art_pack() {
    let mut list = ModLibrary::single(packed("Day", "Dawn", SIMPLE));
    for (name, y) in [("Flash", -12), ("Pop", -24)] {
        let m = json!({"schema":1,"name":name,"vehicle_destroyed":{
            "file":"FX.png","columns":2,"rows":2,"offset":[0,y]
        }});
        let png = art::tests::png(4, 2, [255; 4]);
        let files = zip(&[("mod.json", m.to_string().as_bytes()), ("fx.png", &png)]);
        list.add(Arc::new(ModPackage::parse(&files).unwrap()))
            .unwrap();
    }
    for (name, y) in [("Pop", -24), ("Flash", -12)] {
        let set = list.resolve().unwrap().unwrap();
        assert_eq!(set.art_provider(), Some("Day"));
        assert_eq!(
            set.overrides,
            [format!("{name} replaces the vehicle destruction effect.")]
        );
        let sheet = set.effects.vehicle_destroyed.as_ref().unwrap();
        assert_eq!((sheet.offset, sheet.logical_size), ((0, y), (2, 1)));
        assert_eq!((sheet.cell(3), sheet.cell(4)), (Some(3), None));
        list.entries.reverse();
    }
}

#[test]
fn one_snapshot_preserves_order_and_ignores_undeclared_members() {
    let manifest = json!({
        "schema":1, "name":"Signal Reach", "ai":"ai/first.lua",
        "scripts":[{"file":"game.lua","events":["start"]}],
        "rules":["base/patch.jsonc", "extra/patch.jsonc"],
        "generators":[{"name":"Two","file":"b.lua"},{"name":"One","file":"a.lua"}],
        "maps":[{"name":"Pearl","file":"c.map"}],
        "art":"Glasnost-art/pack.json"
    });
    let second = br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":5200}}}}"#;
    let map = tiny().text();
    let bytes = zip(&[
        ("Mod.json", manifest.to_string().as_bytes()),
        ("Extra/Patch.jsonc", second),
        ("base/patch.jsonc", RULE),
        ("AI/", b""),
        ("ai/FIRST.lua", SIMPLE),
        ("game.lua", b"memory.started = true"),
        ("GLASNOST-ART/PACK.json", ART),
        ("glasnost-art/Beam.OBJ", b"v 0 0 0"),
        ("a.lua", b"map.require_version(1)"),
        ("b.lua", b"return 1"),
        ("C.MAP", map.as_bytes()),
        ("rules.ini", b"ignored"),
        ("README", b"notes"),
    ]);
    let m = ModPackage::parse(&bytes).unwrap();
    assert_eq!(m.name(), "Signal Reach");
    assert_eq!(m.programs.scripts.len(), 1);
    assert_eq!(
        m.contents().summary(None),
        "Rules / Gameplay Lua / Lua AI / Maps / Generators / Art"
    );
    let mut standalone = RuleFiles::default();
    for file in [RULE, second] {
        standalone
            .push("a", String::from_utf8(file.to_vec()).unwrap())
            .unwrap();
    }
    assert_eq!(
        m.rules.lobby_hash("a".into()),
        standalone.lobby_hash("a".into())
    );
    assert_eq!(m.programs.generators[0].name, "Mod Two");
    assert_eq!(m.programs.generators[1].source, "map.require_version(1)");
    assert!(m.programs.ai.is_some() && m.art.is_some());
    assert_eq!(m.maps[0].entry.starts, 2);
    assert_eq!(m.maps[0].entry.label, "Mod Pearl");
    assert_eq!(m.maps[0].bytes, map.as_bytes());
    assert!(m.maps[0].info.preview.is_some());
    assert!(!format!("{m:?}").contains("function"));
}

#[test]
fn archive_names_types_and_checksums_are_checked_before_use() {
    for name in [
        "../bad", "x/../bad", "/bad", "a//b", " a", ".hidden", "a\\b", "C:/bad", "a/.", "b\t",
        "here:now",
    ] {
        assert!(error(&[(name, b"")]).contains("relative"), "{name}");
    }
    for (a, b) in [("a", "A"), ("a", "A/t"), ("a/t", "A"), ("a/", "A")] {
        assert!(error(&[(a, b""), (b, b"")]).contains("folder"));
    }
    let mut link = ZipWriter::new(Cursor::new(Vec::new()));
    link.add_symlink("x", "something", SimpleFileOptions::default())
        .unwrap();
    let why = ModPackage::parse(&link.finish().unwrap().into_inner()).unwrap_err();
    assert!(
        why.contains("ZIP entry 1") && why.contains("regular"),
        "{why}"
    );
    let conflict = error(&[("a", b""), ("a/t", b"")]);
    assert!(
        conflict.contains("ZIP entry 2") && conflict.contains("folder"),
        "{conflict}"
    );
    let mut valid = zip(&[
        ("mod.json", AI),
        ("ai/first.lua", SIMPLE),
        ("readme", b"notes"),
    ]);
    assert!(ModPackage::parse(&valid).is_ok());
    let mut wrong = valid.clone();
    wrong[30] = b'x';
    assert!(ModPackage::parse(&wrong).is_err());
    let i = valid.windows(5).position(|w| w == b"notes").unwrap();
    valid[i] = b'N';
    assert!(ModPackage::parse(&valid).unwrap_err().contains("checksum"));
    valid.truncate(i);
    assert!(ModPackage::parse(&valid).is_err());
}

#[test]
fn archive_budgets_are_independent() {
    assert!(
        ModPackage::parse(&vec![0; MAX_BYTES + 1])
            .unwrap_err()
            .contains("64 MiB")
    );
    assert!(error(&[("mod.json", &vec![b' '; 65537])]).contains("64 KiB"));
    let names = (0..513).map(|i| i.to_string()).collect::<Vec<_>>();
    let files = names
        .iter()
        .map(|n| (n.as_str(), b"".as_slice()))
        .collect::<Vec<_>>();
    assert!(error(&files).contains("512"));
    let large = vec![0; 16 * 1024 * 1024 + 1];
    assert!(error(&[("a", &large)]).contains("16 MiB"));
    let part = &large[1..];
    assert!(
        error(&[
            ("a", part),
            ("b", part),
            ("c", part),
            ("d", part),
            ("e", b"e")
        ])
        .contains("64 MiB")
    );
}

#[test]
fn disallow_encryption_unsupported_methods_and_false_sizes_even_on_unused_files() {
    // Vary the first member's local and central headers together. This keeps
    // them consistent while exercising the archive policy and actual reads.
    let bytes = zip(&[
        ("Notes", &vec![b'a'; 2048]),
        ("mod.json", AI),
        ("AI/first.lua", SIMPLE),
    ]);
    assert!(ModPackage::parse(&bytes).is_ok());
    let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    for (local_offset, central_offset, field) in [
        (6, 8, 1_u16.to_le_bytes().to_vec()),
        (8, 10, 12_u16.to_le_bytes().to_vec()),
        (22, 24, 10_u32.to_le_bytes().to_vec()),
        (22, 24, 4096_u32.to_le_bytes().to_vec()),
        (18, 20, u32::MAX.to_le_bytes().to_vec()),
    ] {
        let mut bad = bytes.clone();
        for at in [local_offset, central + central_offset] {
            bad[at..at + field.len()].copy_from_slice(&field);
        }
        let why = ModPackage::parse(&bad).unwrap_err();
        assert!(
            why.contains("ZIP entry 1") || why.contains("notes"),
            "offset {local_offset}: {why}"
        );
    }
    // The first stream and checksum are intact, but its advertised range
    // includes the first byte of the next file's local header.
    let mut overlap = bytes;
    let size = u32::from_le_bytes(overlap[18..22].try_into().unwrap()) + 1;
    for at in [18, central + 20] {
        overlap[at..at + 4].copy_from_slice(&size.to_le_bytes());
    }
    let why = ModPackage::parse(&overlap).unwrap_err();
    assert!(
        why.contains("ZIP entry 2") && why.contains("Overlapping"),
        "{why}"
    );
}

#[test]
fn undeclared_missing_ambiguous_and_invalid_components_are_errors() {
    for manifest in [
        r#"[1,"Example",[], "a.lua"]"#,
        r#"{"schema":1,"name":"A","generators":[["Design","a.lua"]]}"#,
        r#"{"schema":1,"name":"A","generators":[{"name":"C","name":"D","file":"a.lua"}]}"#,
        r#"{"schema":2,"name":"Example","ai":"a.lua"}"#,
        r#"{"schema":1,"name":"Example","name":"Other","ai":"a.lua"}"#,
        r#"{"schema":1,"name":"Example","ai":"a.lua","url":"remote"}"#,
        r#"{"schema":1,"name":"Example","ai":null,"rules":["a.jsonc"]}"#,
        r#"{"schema":1,"name":"Example","rules":[]}"#,
        r#"{"schema":1,"name":" test ","ai":"a.lua"}"#,
        r#"{"schema":1,"name":"A","ai":"../a.lua"}"#,
        r#"{"schema":1,"name":"A","ai":"a.jsonc"}"#,
        r#"{"schema":1,"name":"A","rules":["a.jsonc","A.jsonc"]}"#,
        r#"{"schema":1,"name":"A","generators":[{"name":"A","file":"a.lua"},{"name":"a","file":"b.lua"}]}"#,
        r#"{"schema":1,"name":"A","generators":[{"name":"A","file":"a.lua","extra":0}]}"#,
    ] {
        error(&[
            ("mod.json", manifest.as_bytes()),
            ("a.lua", SIMPLE),
            ("b.lua", SIMPLE),
            ("a.jsonc", RULE),
        ]);
    }
    let bad = br#"{"schema":1,"name":"Test","ai":"test.lua","upload":"/private/path"}"#;
    let message = error(&[("mod.json", bad)]);
    assert!(message.contains("unknown field") && !message.contains("private"));
    assert!(error(&[("sub/mod.json", AI)]).contains("root"));
    assert!(error(&[("mod.json", AI)]).contains("ai/first.lua"));
    for data in [b"@".as_slice(), b"\xff", &vec![b'a'; 65537]] {
        assert!(error(&[("mod.json", AI), ("AI/first.lua", data)]).contains("AI:"));
    }
    let generator = br#"{"schema":1,"name":"Test","generators":[{"name":"Tide","file":"m.lua"}]}"#;
    assert!(error(&[("mod.json", generator), ("m.lua", b"@")]).starts_with("Tide:"));
    let rules = br#"{"schema":1,"name":"Test","rules":["a/test.jsonc","b/test.jsonc"]}"#;
    assert!(
        error(&[
            ("mod.json", rules),
            ("a/test.jsonc", RULE),
            ("b/test.jsonc", b"{}")
        ])
        .contains("Rules 2 test.jsonc")
    );
    let art = br#"{"schema":1,"name":"Test","art":"glasnost-art/pack.json"}"#;
    for (target, file) in [("model", "beam.bin"), ("icon", "beam.obj")] {
        let pack = json!({"version":1,"entries":[{(target):"BEAM","file":file}]});
        assert!(
            error(&[
                ("mod.json", art),
                ("glasnost-art/pack.json", pack.to_string().as_bytes()),
                (&format!("glasnost-art/{file}"), b""),
            ])
            .contains("pack.json entry 1: expected")
        );
    }
    for pack in [
        b"{}".as_slice(),
        br#"{"version":1,"entries":[]}"#,
        ART,
        br#"{"version":1,"entries":[{"bad":1}]}"#,
    ] {
        error(&[
            ("mod.json", art),
            ("glasnost-art/pack.json", pack),
            ("beam.obj", b""),
        ]);
    }
    assert!(
        error(&[
            ("mod.json", art),
            ("glasnost-art/pack.json", ART),
            ("glasnost-art/beam.obj", &vec![0; 8 * 1024 * 1024 + 1])
        ])
        .contains("art file limit")
    );
    for pack in [
        br#"[1,[{"model":"BEAM","file":"beam.obj"}]]"#.as_slice(),
        br#"{"version":1,"entries":[["BEAM","beam.obj"]]}"#,
    ] {
        assert!(
            error(&[
                ("mod.json", art),
                ("glasnost-art/pack.json", pack),
                ("glasnost-art/beam.obj", b"v 0 0 0")
            ])
            .contains("expected")
        );
    }
}

#[test]
fn malformed_record_diagnostics_keep_the_reason_after_a_long_key() {
    let manifest = br#"{"schema":1,"name":"Dawn","rules":["setup.jsonc"]}"#;
    for id in ["North Ridge ".repeat(17), "北: 東 ".repeat(24)] {
        let invalid = json!({"schema":1,"mode":"patch","sim":{"infantry":{(id):42}}});
        let why = error(&[
            ("mod.json", manifest),
            ("setup.jsonc", invalid.to_string().as_bytes()),
        ]);
        assert!(
            why.len() <= 200
                && why.contains("Rules 1 setup.jsonc")
                && why.contains("expected a record"),
            "{why}"
        );
    }
}

#[test]
fn packaged_art_declarations_are_checked_even_without_a_game_folder() {
    let art = br#"{"schema":1,"name":"Test","art":"glasnost-art/pack.json"}"#;
    for entry in [
        json!({"model":"Other","file":"a.obj","size":0}),
        json!({"model":"Other","file":"a.obj","yaw":400}),
        json!({"model":"Other","file":"a.obj","kind":"invalid"}),
        json!({"icon":"Other","file":"a.png","kind":"invalid"}),
        json!({"icon":"","file":"a.png"}),
        json!({"sprite":"Other.shp","file":"a.png","columns":0}),
        json!({"sprite":"Other.shp","file":"a.png","rows":0}),
        json!({"sprite":"Other.shp","file":"a.png","offset":[20,-513]}),
        json!({"sprite":"Other.shp","file":"a.png","columns":1073741824,"rows":4}),
        json!({"sprite":"Other.shp","file":"a.png","first":65535}),
    ] {
        let pack = json!({"version":1,"entries":[entry]});
        let why = error(&[
            ("mod.json", art),
            ("glasnost-art/pack.json", pack.to_string().as_bytes()),
            ("glasnost-art/a.obj", b"v 0 0 0"),
            ("glasnost-art/a.png", b""),
        ]);
        assert!(why.contains("pack.json entry 1"), "{entry}: {why}");
    }
}

// spec: S-0009 claims 1, 2, 15, 23–25, S-0012. A complete skirmish layout.
pub(crate) fn tiny() -> MapText {
    let cells = Footprint::new(12, 12, [0, 0, 12, 12]).visiting_order(false);
    let records = cells
        .iter()
        .map(|p| Record {
            x: p.x as u16,
            y: p.y as u16,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        })
        .collect::<Vec<_>>();
    MapText {
        ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,12,12\nLocalSize=0,0,12,12\nTheater=TEMPERATE\n[Waypoints]\n0=9010\n1=14015\n\
            [Header]\nNumberStartingPoints=2\nStartX=0\nStartY=0\nWidth=24\nHeight=24\nWaypoint1=13,7\nWaypoint2=13,17\n\
            [Preview]\nSize=0,0,2,2\n".into(),
        terrain: Some(record_bytes(&records)),
        preview: Some(vec![111; 12]),
        ..Default::default()
    }
}

#[test]
fn map_numbers_must_survive_the_importers_tuple_reader() {
    // spec: S-0003 claims 9 and 10, S-0009 claims 25 and 30. A space
    // before a comma or truncation can make the game use fallback values.
    let map = tiny().text();
    let load = |text: String| layout::Budget::default().map("Dawn", text.into_bytes());
    let valid = load(map.replace(",12,12", ", 12, 12")).unwrap();
    assert_eq!(valid.info.facts.size, (12, 12));
    assert!(valid.info.preview.is_some());
    for (from, to) in [
        ("Size=0,0,12,12", "Size=0 ,0,12,12"),
        ("LocalSize=0,0,12,12", "LocalSize=0,0,12 ,12"),
        ("Size=0,0,2,2", "Size=0,0,2 ,2"),
        ("Waypoint2=13,17", "Waypoint2=13 ,17"),
    ] {
        assert!(load(map.replacen(from, to, 1)).is_err(), "{to}");
    }
    let long = format!("Size=0,0,{}12,12", " ".repeat(64));
    assert!(load(map.replacen("Size=0,0,12,12", &long, 1)).is_err());
}

#[test]
fn layouts_exclude_rules_ambiguous_entries_and_unusable_starts() {
    // spec: S-0001, S-0002 (readable, distinct sections and keys),
    // S-0009 claims 1–7, 11–15 and 23–25 (terrain, overlays and starts),
    // S-0012 claims 1–5, 9 and 10 (numbered, complete map blocks).
    let mut valid = tiny();
    valid.overlay = Some(vec![255; 512 * 512]);
    valid.overlay_data = Some(vec![0; 512 * 512]);
    let check = |s: String| {
        layout::Budget::default()
            .map("Dawn", s.into_bytes())
            .is_ok()
    };
    assert!(check(valid.text().replace('\n', "\r\n")));
    let original = valid.text();
    for (a, b) in [
        ("NewINIFormat=4", "NewINIFormat=1"),
        ("1=14015", "01=14015"),
        ("1=14015", "1=9010"),
        ("1=14015", "2=14015"),
        ("0=9010", "0=9001"),
        ("0=9010", "0=9010\n0=9011"),
        ("0=9010", "0=9010\n[Waypoints]"),
        ("0=9010", "0=9010\nBad"),
        ("LocalSize=0", "LocalSize=9"),
        ("TEMPERATE", "nowhere"),
        ("Waypoints]", "Waypoints]junk"),
        ("12,12", "180,12"),
        ("12,12", "012x,12"),
        ("13,17", "30,30"),
        ("13,17", "13,7"),
        ("13,17", "13,\0"),
        ("2,2\n[Iso", "2048,2048\n[Iso"),
        ("PreviewPack]\n1=", "PreviewPack]\n2="),
        ("PreviewPack]\n1=", "PreviewPack]\n1=?"),
        ("2,2\n[Iso", "2,2\n[Basic]\nExtra=no\n[Iso"),
        ("[Waypoints]", "[General]\nSpeed=1\n[Waypoints]"),
        ("[Map]", "[Triggers]\nA=1\n[Map]"),
    ] {
        assert!(!check(original.replacen(a, b, 1)), "{a} -> {b}");
    }
    let mut high = valid.clone();
    let start = high
        .terrain
        .as_mut()
        .unwrap()
        .as_chunks_mut::<ISO_TILE_LEN>()
        .0
        .iter_mut()
        .find(|r| r[..4] == [10, 0, 9, 0])
        .unwrap();
    start[9] = 22;
    assert!(!check(high.text()));
    for target in 0..4 {
        let mut m = valid.clone();
        let data = [
            &mut m.terrain,
            &mut m.overlay,
            &mut m.overlay_data,
            &mut m.preview,
        ][target]
            .as_mut()
            .unwrap();
        data.push(0);
        assert!(!check(m.text()), "{target}");
    }
    valid.terrain.as_mut().unwrap()[..ISO_TILE_LEN].fill(0);
    assert!(!check(valid.text()));
}

#[test]
fn gameplay_only_packages_compile_declared_scripts_without_running_them() {
    let manifest = br#"{"schema":1,"name":"Rain","scripts":[
        {"file":"first.lua","events":["start","entered","captured","damaged","destroyed"],"units":true},
        {"file":"second.lua","every":1}]}"#;
    let m = ModPackage::parse(&zip(&[
        ("mod.json", manifest),
        ("FIRST.LUA", b"missing()"),
        ("second.lua", b"while true do end"),
        ("ignored.lua", b"@"),
    ]))
    .unwrap();
    assert_eq!(m.contents().summary(None), "Gameplay Lua");
    assert_eq!(m.programs.scripts.len(), 2);
    assert!(m.programs.ai.is_none());
    for (source, reason) in [
        (b"\nlocal x = 1/2".as_slice(), "Lua line 2"),
        (&[0xff], "UTF-8"),
        (&vec![b' '; 65537], "65536"),
    ] {
        let why = error(&[
            ("mod.json", manifest),
            ("first.lua", SIMPLE),
            ("second.lua", source),
        ]);
        assert!(
            why.contains("Script 2") && why.contains("second.lua") && why.contains(reason),
            "{why}"
        );
    }
}

#[test]
fn gameplay_options_are_typed_and_members_cannot_be_shared() {
    for scripts in [
        r#"null"#,
        r#"[]"#,
        r#"["a.lua"]"#,
        r#"[["a.lua",["start"]]]"#,
        r#"[{"file":"a.lua"}]"#,
        r#"[{"file":"a.lua","events":[]}]"#,
        r#"[{"file":"a.lua","events":["timer"]}]"#,
        r#"[{"file":"a.lua","events":["start","start"]}]"#,
        r#"[{"file":"a.lua","every":0}]"#,
        r#"[{"file":"a.lua","every":1000001}]"#,
        r#"[{"file":"a.lua","every":1.5}]"#,
        r#"[{"file":"a.lua","every":null,"events":["entered"]}]"#,
        r#"[{"file":"a.lua","every":12,"events":null}]"#,
        r#"[{"file":"a.lua","every":1,"units":1}]"#,
        r#"[{"file":"a.lua","every":1,"every":2}]"#,
        r#"[{"file":"a.lua","every":1,"extra":false}]"#,
        r#"[{"file":"../a.lua","every":1}]"#,
        r#"[{"file":"a.jsonc","every":1}]"#,
        r#"[{"file":"a.lua","every":1},{"file":"A.lua","every":2}]"#,
    ] {
        let manifest = format!(r#"{{"schema":1,"name":"Rain","scripts":{scripts}}}"#);
        error(&[
            ("mod.json", manifest.as_bytes()),
            ("a.lua", SIMPLE),
            ("a.jsonc", SIMPLE),
        ]);
    }
    let script = json!({"file":"A.lua","every":3});
    let too_many = json!({"schema":1,"name":"Rain","scripts":vec![script.clone(); 5]});
    assert!(error(&[("mod.json", too_many.to_string().as_bytes())]).contains("at most 4"));
    for mut manifest in [
        json!({"ai":"a.lua"}),
        json!({"generators":[{"name":"Sky","file":"a.lua"}]}),
    ] {
        manifest["schema"] = json!(1);
        manifest["name"] = json!("Rain");
        manifest["scripts"] = json!([script]);
        assert!(
            error(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("a.lua", SIMPLE)
            ])
            .contains("already used")
        );
    }
}

fn packed(name: &str, title: &str, script: &[u8]) -> Arc<ModPackage> {
    let manifest = json!({
        "schema":1, "name":name, "ai":"ai.lua",
        "scripts":[{"file":"game.lua","events":["start"]}],
        "rules":["patch.jsonc"],
        "generators":[{"name":title,"file":"g.lua"}],
        "maps":[{"name":title,"file":"map.map"}],
        "art":"glasnost-art/pack.json"
    });
    let bytes = zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        ("patch.jsonc", RULE),
        ("ai.lua", script),
        ("game.lua", script),
        ("g.lua", b"return 1"),
        ("map.map", tiny().text().as_bytes()),
        ("glasnost-art/pack.json", ART),
        ("glasnost-art/beam.obj", b"v 0 0 0"),
    ]);
    Arc::new(ModPackage::parse(&bytes).unwrap())
}

#[test]
fn the_menu_badge_combines_only_the_enabled_rows() {
    let ai = ModPackage::parse(&zip(&[("mod.json", AI), ("ai/first.lua", SIMPLE)])).unwrap();
    let rules = br#"{"schema":1,"name":"Dusk","rules":["setup.jsonc"]}"#;
    let patch = ModPackage::parse(&zip(&[("mod.json", rules), ("setup.jsonc", RULE)])).unwrap();
    let mut list = ModLibrary::single(Arc::new(ai));
    list.add(Arc::new(patch)).unwrap();
    assert_eq!(list.resolve().unwrap().unwrap().summary, "Rules / Lua AI");
    list.entries[0].enabled = false;
    assert_eq!(list.resolve().unwrap().unwrap().summary, "Rules");
}

#[test]
fn matching_gameplay_programs_warn_but_still_run_in_order() {
    let standalone = include_bytes!("../../../../../site/mods/Second-Wind.zip");
    let addon = include_bytes!("../../../../../site/mods/Second-Wind-Ability.zip");
    let mut list = ModLibrary::single(Arc::new(ModPackage::parse(standalone).unwrap()));
    list.add(Arc::new(ModPackage::parse(addon).unwrap()))
        .unwrap();
    for _ in 0..2 {
        let set = list.resolve().unwrap().unwrap();
        assert_eq!(set.scripts.len(), 2);
        assert_eq!(set.overrides.len(), 1);
        let message = &set.overrides[0];
        for expected in [
            "Duplicate gameplay",
            &format!("#1 ({})", set.packages[0].name()),
            &format!("#2 ({})", set.packages[1].name()),
            "Both run",
        ] {
            assert!(message.contains(expected), "{message}");
        }
        list.entries[0].enabled = false;
        let single = list.resolve().unwrap().unwrap();
        assert_eq!(single.scripts.len(), 1);
        assert!(single.overrides.is_empty());
        list.entries[0].enabled = true;
        list.entries.reverse();
    }
}

#[test]
fn documented_gameplay_patterns_parse_via_production_manifest_validator() {
    let guide = include_str!("../../../../../docs/dev/lua-gameplay.md");
    let schema_val: serde_json::Value =
        serde_json::from_str(include_str!("../../../../../data/schema/mod.schema.json"))
            .expect("data/schema/mod.schema.json must be valid JSON");
    let item = &schema_val["properties"]["scripts"]["items"];
    let script_props = item["properties"]
        .as_object()
        .expect("mod.schema.json must define scripts.items.properties");
    for prop in [
        "file",
        "api_version",
        "events",
        "every",
        "units",
        "buildings",
        "houses",
        "override_victory",
        "hud",
    ] {
        assert!(
            script_props.contains_key(prop),
            "mod.schema.json missing script property {prop}"
        );
    }
    let schema_events: std::collections::BTreeSet<&str> = script_props["events"]["items"]["enum"]
        .as_array()
        .expect("mod.schema.json must define scripts.items.properties.events.items.enum")
        .iter()
        .map(|v| v.as_str().expect("event enum entry must be string"))
        .collect();
    for ev in [
        "start",
        "entered",
        "captured",
        "damaged",
        "destroyed",
        "building_constructed",
        "building_sold",
        "building_captured",
        "building_damaged",
        "building_destroyed",
        "production_queued",
        "production_completed",
        "production_cancelled",
        "weapon_fired",
        "superweapon_launched",
        "house_defeated",
        "victory",
        "mod_action",
    ] {
        assert!(
            schema_events.contains(ev),
            "mod.schema.json missing gameplay event {ev}"
        );
    }
    assert_eq!(
        script_props["events"]["maxItems"],
        json!(schema_events.len())
    );
    // The guard must require an explicit version. Omission permits v2 inference.
    assert_eq!(
        item["if"],
        json!({"required":["api_version"],"properties":{"api_version":{"const":1}}})
    );
    let v1 = &item["then"]["properties"];
    let legacy = ["start", "entered", "captured", "damaged", "destroyed"];
    assert_eq!(v1["events"]["items"]["enum"], json!(legacy));
    let parse = |entry: serde_json::Value| {
        let manifest = json!({"schema":1,"name":"Profiles","scripts":[entry]});
        ModPackage::parse(&zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("profile.lua", b"memory.ready = true"),
        ]))
    };
    for &event in &schema_events {
        let entry = json!({"file":"profile.lua","api_version":1,"events":[event]});
        assert_eq!(parse(entry).is_ok(), legacy.contains(&event), "{event}");
    }
    for flag in ["buildings", "houses", "override_victory", "hud"] {
        assert_eq!(v1[flag]["const"], json!(false), "{flag}");
        let mut entry = json!({"file":"profile.lua","events":["start"],(flag):true});
        assert_eq!(
            parse(entry.clone()).unwrap().programs.scripts[0].api_version(),
            2
        );
        entry["api_version"] = json!(1);
        assert!(parse(entry.clone()).unwrap_err().contains("api_version 1"));
        entry[flag] = json!(false);
        assert_eq!(parse(entry).unwrap().programs.scripts[0].api_version(), 1);
    }

    let mut parsed = 0usize;
    let mut in_lua = false;
    let mut buf = String::new();
    for line in guide.lines() {
        if !in_lua && line.trim() == "```lua" {
            in_lua = true;
            buf.clear();
        } else if in_lua && line.trim() == "```" {
            in_lua = false;
            let Some(first) = buf.lines().next() else {
                continue;
            };
            let Some(raw_manifest) = first.strip_prefix("-- manifest:") else {
                continue;
            };
            let entry: serde_json::Value = serde_json::from_str(raw_manifest.trim())
                .unwrap_or_else(|e| panic!("invalid JSON manifest in docs: {e}: {raw_manifest}"));
            // Verify every documented manifest key & event is permitted by mod.schema.json.
            for (k, _) in entry
                .as_object()
                .expect("documented manifest entry must be JSON object")
            {
                assert!(
                    script_props.contains_key(k),
                    "documented manifest key {k} not allowed by mod.schema.json"
                );
            }
            if let Some(evs) = entry.get("events").and_then(|v| v.as_array()) {
                for ev in evs {
                    let s = ev.as_str().expect("event must be string");
                    assert!(
                        schema_events.contains(s),
                        "documented manifest event {s} not allowed by mod.schema.json"
                    );
                }
            }
            let file = entry["file"]
                .as_str()
                .expect("documented manifest must include string file")
                .to_owned();
            let manifest = json!({
                "schema": 1,
                "name": format!("doc-pattern-{parsed}"),
                "scripts": [entry],
            });
            let bytes = zip(&[
                ("mod.json", manifest.to_string().as_bytes()),
                (&file, buf.as_bytes()),
            ]);
            let pkg = ModPackage::parse(&bytes)
                .unwrap_or_else(|e| panic!("production ModPackage::parse failed for {file}: {e}"));
            assert_eq!(
                pkg.programs.scripts.len(),
                1,
                "{file} must parse 1 gameplay script"
            );
            assert_eq!(
                pkg.programs.scripts[0].api_version(),
                2,
                "{file} must resolve to API v2 via its published manifest"
            );
            parsed += 1;
        } else if in_lua {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    assert_eq!(
        parsed, 6,
        "expected all 6 documented game-mode patterns to parse via production ModPackage::parse"
    );
}

#[test]
fn duplicate_notices_compare_the_entire_program_and_use_global_script_numbers() {
    let make = |name: &str, events: &[&str], every: u32, units: bool, source: &[u8]| {
        let file = format!("{name}.lua");
        let manifest = json!({"schema":1,"name":name,
            "scripts":[{"file":file,"events":events,"every":every,"units":units}]});
        let bytes = zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            (&file, source),
        ]);
        Arc::new(ModPackage::parse(&bytes).unwrap())
    };
    let events = &["start", "damaged"];
    let mut list = ModLibrary::single(make("First", events, 3, true, SIMPLE));
    for different in [
        make("Timer", events, 4, true, SIMPLE),
        make("Roster", events, 3, false, SIMPLE),
        make("Events", &["damaged"], 3, true, SIMPLE),
        make("Source", events, 3, true, b"return"),
    ] {
        list.add(different).unwrap();
        assert!(list.resolve().unwrap().unwrap().overrides.is_empty());
        list.entries.pop();
    }
    list.add(make("Middle", events, 3, true, b"return"))
        .unwrap();
    list.add(make("Later", &["damaged", "start"], 3, true, SIMPLE))
        .unwrap();
    list.add(make("Last", events, 3, true, SIMPLE)).unwrap();
    let set = list.resolve().unwrap().unwrap();
    assert_eq!(set.scripts.len(), 4);
    assert_eq!(set.overrides.len(), 2);
    assert!(set.overrides[0].contains("#3 (Later)"));
    assert!(set.overrides[1].contains("#4 (Last)"));
    assert!(set.overrides.iter().all(|s| s.contains("#1 (First)")));
}

#[test]
fn same_paths_stay_private_and_each_last_provider_wins_in_its_own_category() {
    let a = packed("Day", "Dawn", b"memory.n = 1");
    let b = packed("Night", "dAWn", b"memory.n = 2");
    let c = packed("Evening", "Dusk", b"memory.n = 3");
    let mut list = ModLibrary::single(a.clone());
    list.add(c.clone()).unwrap();
    list.add(b.clone()).unwrap();
    for winner in [&b, &a] {
        let set = list.resolve().unwrap().unwrap();
        assert_eq!(set.name(), "3 mods");
        assert_eq!(
            set.ai.as_ref().unwrap().digest(),
            winner.programs.ai.as_ref().unwrap().digest()
        );
        assert_eq!(set.art_provider(), Some(winner.name()));
        assert_eq!(set.art.len(), 3);
        assert!(Arc::ptr_eq(
            &set.art.last().unwrap().1,
            winner.art.as_ref().unwrap()
        ));
        assert_eq!(set.maps.len(), 2);
        assert!(Arc::ptr_eq(&set.maps[0], &c.maps[0]));
        assert!(Arc::ptr_eq(&set.maps[1], &winner.maps[0]));
        assert_eq!(set.generators.len(), 2);
        assert!(Arc::ptr_eq(
            &set.generators[1],
            &winner.programs.generators[0]
        ));
        assert!(
            set.overrides
                .iter()
                .any(|line| line.starts_with(winner.name()) && line.contains("map "))
        );
        assert!(
            set.overrides
                .iter()
                .any(|line| line.starts_with(winner.name()) && line.contains("design "))
        );
        assert_eq!(set.scripts.len(), 3);
        list.entries.reverse();
    }
    list.entries[2].enabled = false;
    assert_eq!(
        list.resolve().unwrap().unwrap().art_provider(),
        Some("Evening")
    );
    // Day contains the file. The next ZIP must still declare its own copy.
    let missing = zip(&[("mod.json", br#"{"schema":1,"name":"Other","ai":"ai.lua"}"#)]);
    let result = pollster::block_on(Box::pin(list.import(
        missing.into(),
        None,
        &mut Work::default(),
    )));
    assert!(result.unwrap_err().contains("ai.lua"));
    assert_eq!(list.entries.len(), 3);
}

#[test]
fn hard_library_limits_include_disabled_entries_and_active_limits_can_be_edited() {
    let mut list = ModLibrary::default();
    for i in 0..LOCAL_MAX_MODS {
        list.add(packed(&format!("Set {i}"), "Dawn", SIMPLE))
            .unwrap();
    }
    assert_eq!(list.entries.len(), LOCAL_MAX_MODS);
    // 32 installed mods exceed the 8-enabled-mod active cap.
    assert!(list.resolve().err().unwrap().contains("at most 8"));
    // Enabling 9 mods still fails active cap (using script-free packages so the 8-mod cap fires).
    let mut active_cap = ModLibrary::default();
    for i in 0..10 {
        let m = json!({"schema": 1, "name": format!("Rule {i}"), "rules": ["r.jsonc"]});
        let p = Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", m.to_string().as_bytes()),
                ("r.jsonc", RULE),
            ]))
            .unwrap(),
        );
        active_cap.add(p).unwrap();
    }
    assert!(active_cap.resolve().err().unwrap().contains("at most 8"));
    active_cap.entries[8].enabled = false;
    active_cap.entries[9].enabled = false;
    assert_eq!(active_cap.resolve().unwrap().unwrap().packages.len(), 8);

    // Disabling down to 4 script mods satisfies both 8-mod and 4-script active caps.
    for row in &mut list.entries[4..] {
        row.enabled = false;
    }
    assert_eq!(list.resolve().unwrap().unwrap().scripts.len(), 4);
    // Local library is full at 32 mods even when 28 are disabled.
    assert!(list.remaining().unwrap_err().contains("32 mods"));
    list.entries.remove(LOCAL_MAX_MODS - 1);
    assert!(
        list.add(packed("sEt 6", "Dusk", SIMPLE))
            .unwrap_err()
            .contains("Replace")
    );
    for row in &mut list.entries {
        row.enabled = false;
    }
    assert!(list.resolve().unwrap().is_none());
}

#[test]
fn active_compose_enforces_64_mib_expanded_cap_while_local_library_holds_more() {
    // Three 24 MiB expanded ZIPs (72 MiB combined > 64 MiB active cap) fit in
    // the 256 MiB local library so profiles can switch between them, while
    // enabling all three at once fails ModSet::compose with the 64 MiB cap.
    let pad = vec![b'z'; 12 * 1024 * 1024];
    let make_padded = |name: &str| {
        let manifest = json!({"schema": 1, "name": name, "rules": ["r.jsonc"]}).to_string();
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", manifest.as_bytes()),
                ("r.jsonc", RULE),
                ("pad1.bin", &pad),
                ("pad2.bin", &pad),
            ]))
            .unwrap(),
        )
    };
    let mut lib = ModLibrary::default();
    lib.add(make_padded("Heavy A")).unwrap();
    lib.add(make_padded("Heavy B")).unwrap();
    lib.add(make_padded("Heavy C")).unwrap();
    let err = lib.resolve().err().unwrap();
    assert!(err.contains("64 MiB"), "{err}");
    lib.entries[2].enabled = false;
    assert_eq!(lib.resolve().unwrap().unwrap().packages.len(), 2);

    // Save/apply/delete profiles and ignore removed entries cleanly.
    let p1 = lib.save_profile(None).unwrap();
    assert_eq!(p1, "Profile 1");
    lib.entries.reverse();
    lib.entries[0].enabled = true;
    lib.entries[1].enabled = false;
    lib.entries[2].enabled = false;
    let p2 = lib.save_profile(Some("Solo C")).unwrap();
    assert_eq!(p2, "Solo C");
    assert_eq!(lib.profiles().len(), 2);

    // Switch back to Profile 1 -> restores order [Heavy A (on), Heavy B (on), Heavy C (off)].
    lib.apply_profile(0).unwrap();
    assert_eq!(lib.active_profile(), Some("Profile 1"));
    assert_eq!(lib.entries[0].package.name(), "Heavy A");
    assert!(lib.entries[0].enabled);
    assert_eq!(lib.entries[1].package.name(), "Heavy B");
    assert!(lib.entries[1].enabled);
    assert!(!lib.entries[2].enabled);

    // Removing Heavy A and re-applying Profile 1 ignores the missing mod gracefully.
    lib.entries.remove(0);
    lib.apply_profile(0).unwrap();
    assert_eq!(lib.entries.len(), 2);
    assert_eq!(lib.entries[0].package.name(), "Heavy B");
    assert!(lib.entries[0].enabled);
    assert!(!lib.entries[1].enabled);

    // Deleting the active profile clears active_profile.
    assert_eq!(lib.delete_profile(0).unwrap(), "Profile 1");
    assert!(lib.active_profile().is_none());
    assert_eq!(lib.profiles().len(), 1);
}

#[test]
fn actual_import_charges_every_extra_entry_before_inflating_the_next_archive() {
    let make = |name: &str, extra: usize| {
        let manifest = json!({"schema":1,"name":name,"ai":"bot.lua"}).to_string();
        let names = (0..extra).map(|i| format!("dir{i}/")).collect::<Vec<_>>();
        let mut files = vec![("mod.json", manifest.as_bytes()), ("bot.lua", SIMPLE)];
        files.extend(names.iter().map(|n| (n.as_str(), &b""[..])));
        zip(&files)
    };
    // Active / verified room import enforces the strict 512-entry cap before inflating.
    let mut room = ModLibrary::default();
    let import_verified = |lib: &mut ModLibrary, name: &str, count: usize| {
        let bytes = make(name, count);
        let info = ModInfo {
            name: name.into(),
            zip: FileInfo::of(&bytes),
            scripts: Scripts {
                ai: true,
                gameplay: 0,
                generators: false,
            },
        };
        pollster::block_on(Box::pin(lib.import(
            bytes.into(),
            Some(&info),
            &mut Work::default(),
        )))
    };
    import_verified(&mut room, "A", 254).unwrap();
    assert!(
        import_verified(&mut room, "B", 255)
            .unwrap_err()
            .contains("512")
    );
    import_verified(&mut room, "B", 254).unwrap();
    assert!(
        import_verified(&mut room, "C", 0)
            .unwrap_err()
            .contains("512")
    );
    assert_eq!(room.entries.len(), 2);

    // Local library allows up to 2048 entries across installed mods, while
    // ModSet::compose still caps enabled mods at 512 entries.
    let mut local = ModLibrary::default();
    for (i, name) in ["L1", "L2", "L3", "L4"].into_iter().enumerate() {
        let extra = if i < 4 { 510 } else { 0 };
        pollster::block_on(Box::pin(local.import(
            make(name, extra).into(),
            None,
            &mut Work::default(),
        )))
        .unwrap();
    }
    assert!(
        pollster::block_on(Box::pin(local.import(
            make("L5", 0).into(),
            None,
            &mut Work::default(),
        )))
        .unwrap_err()
        .contains("2048")
    );
    assert!(local.resolve().err().unwrap().contains("512"));
    for e in &mut local.entries[1..] {
        e.enabled = false;
    }
    assert!(local.resolve().is_ok());
}

#[test]
fn rule_read_failures_identify_the_package_and_layer_without_a_directory() {
    let manifest = br#"{"schema":1,"name":"Dawn","rules":["patches/setup.jsonc"]}"#;
    for (why, reason) in [
        (error(&[("mod.json", manifest)]), "Missing"),
        (
            error(&[("mod.json", manifest), ("patches/setup.jsonc", b"\xff")]),
            "UTF-8",
        ),
    ] {
        assert!(why.contains("Dawn - Rules 1 setup.jsonc"), "{why}");
        assert!(why.contains(reason) && !why.contains("patches/"), "{why}");
    }
}

#[test]
fn the_aggregate_rules_budget_is_enforced_for_active_mods_and_rooms() {
    let make = |name: &str, n: usize| {
        let paths = (0..n).map(|i| format!("p{i}.jsonc")).collect::<Vec<_>>();
        let manifest = json!({"schema":1,"name":name,"rules":paths}).to_string();
        let mut files = vec![("mod.json", manifest.as_bytes())];
        files.extend(paths.iter().map(|p| (p.as_str(), RULE)));
        zip(&files)
    };
    // Verified room import rejects > 32 combined rules up front.
    let mut room = ModLibrary::single(Arc::new(ModPackage::parse(&make("A", 20)).unwrap()));
    let b13 = make("B", 13);
    let info13 = ModInfo {
        name: "B".into(),
        zip: FileInfo::of(&b13),
        scripts: Scripts::default(),
    };
    let why = pollster::block_on(Box::pin(room.import(
        b13.clone().into(),
        Some(&info13),
        &mut Work::default(),
    )))
    .unwrap_err();
    assert!(why.contains("B - Rules 13 p12.jsonc"), "{why}");
    assert!(why.contains("32 rules"), "{why}");

    // Local library can hold disabled + enabled mods exceeding 32 rules combined,
    // while enabling > 32 rules fails ModSet::compose.
    let mut list = ModLibrary::single(Arc::new(ModPackage::parse(&make("A", 20)).unwrap()));
    list.entries[0].enabled = false;
    pollster::block_on(Box::pin(list.import(
        b13.into(),
        None,
        &mut Work::default(),
    )))
    .unwrap();
    assert!(list.resolve().is_ok());
    list.entries[0].enabled = true;
    assert!(list.resolve().err().unwrap().contains("32 rules"));
}

#[test]
fn overridden_maps_and_designs_count_towards_the_active_limits() {
    for maps in [true, false] {
        let make = |name: &str, n: usize| {
            let category = if maps { "maps" } else { "generators" };
            let ext = if maps { "map" } else { "lua" };
            let source = if maps {
                tiny().text()
            } else {
                "return 1".into()
            };
            let paths = (0..n).map(|i| format!("f{i}.{ext}")).collect::<Vec<_>>();
            let entries: Vec<_> = paths
                .iter()
                .enumerate()
                .map(|(i, path)| json!({"name":format!("M{i}"),"file":path}))
                .collect();
            let manifest = json!({"schema":1,"name":name,(category):entries}).to_string();
            let mut files = vec![("mod.json", manifest.as_bytes())];
            files.extend(paths.iter().map(|path| (path.as_str(), source.as_bytes())));
            Arc::new(ModPackage::parse(&zip(&files)).unwrap())
        };
        let mut list = ModLibrary::single(make("A", 8));
        list.add(make("B", 8)).unwrap();
        assert_eq!(list.resolve().unwrap().unwrap().overrides.len(), 8);
        list.add(make("C", 1)).unwrap();
        assert!(list.resolve().err().unwrap().contains("16"));
        list.entries[2].enabled = false;
        assert!(list.resolve().is_ok());
    }
}

#[test]
fn an_unannounced_script_is_rejected_before_it_can_compile() {
    let bad = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Extra","scripts":[{"file":"bad.lua","every":1}]}"#,
        ),
        ("bad.lua", b"local x = 1/2"),
    ]);
    assert!(ModPackage::parse(&bad).unwrap_err().contains("Lua line"));
    let advertised = ModInfo {
        name: "Extra".to_string(),
        zip: FileInfo::of(&bad),
        scripts: Scripts::default(),
    };
    let mut list = ModLibrary::default();
    for i in 0..4 {
        list.add(packed(&format!("Set {i}"), "Dawn", SIMPLE))
            .unwrap();
    }
    let outcome = pollster::block_on(Box::pin(list.import(
        bad.into(),
        Some(&advertised),
        &mut Work::default(),
    )));
    assert!(
        outcome
            .unwrap_err()
            .contains("does not match its description")
    );
    assert_eq!(list.resolve().unwrap().unwrap().scripts.len(), 4);
}

#[test]
fn hd_vehicle_destroyed_scale_divisibility_and_aggregate_budget() {
    let make_fx_png = |w: u32, h: u32| -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 80, 20, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    };

    // Valid scale 2 effect sheet.
    let ok_png = make_fx_png(16, 8);
    let ok_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"HdFx","vehicle_destroyed":{"file":"fx.png","columns":2,"rows":1,"scale":2}}"#,
        ),
        ("fx.png", &ok_png),
    ]);
    let pkg = ModPackage::parse(&ok_zip).unwrap();
    let sheet = pkg.vehicle_destroyed.as_ref().unwrap();
    assert_eq!(sheet.scale, 2);
    assert_eq!(sheet.physical_size, (8, 8));
    assert_eq!(sheet.logical_size, (4, 4));

    // Per-cell divisibility check rejects 6x2 with 2 columns at scale 2.
    let bad_png = make_fx_png(6, 2);
    let bad_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"BadFx","vehicle_destroyed":{"file":"fx.png","columns":2,"rows":1,"scale":2}}"#,
        ),
        ("fx.png", &bad_png),
    ]);
    assert!(ModPackage::parse(&bad_zip).is_err());

    // Aggregate retained HD effect pixel budget (16M px) across multiple mods.
    // Two 4096x2048 = 8,388,608 px each at scale 4 fit (16M total); a third exceeds the cap.
    let big_png = make_fx_png(4096, 2048);
    let make_big = |name: &str| {
        let manifest = format!(
            r#"{{"schema":1,"name":"{name}","vehicle_destroyed":{{"file":"fx.png","columns":4,"rows":2,"scale":4}}}}"#
        );
        zip(&[("mod.json", manifest.as_bytes()), ("fx.png", &big_png)])
    };
    let mut lib = ModLibrary::default();
    pollster::block_on(Box::pin(lib.import(
        make_big("BigA").into(),
        None,
        &mut Work::default(),
    )))
    .unwrap();
    pollster::block_on(Box::pin(lib.import(
        make_big("BigB").into(),
        None,
        &mut Work::default(),
    )))
    .unwrap();
    // Third 8M-pixel sheet can be installed locally (within 64M local budget),
    // but enabling all three together exceeds the 16M active pixel budget.
    pollster::block_on(Box::pin(lib.import(
        make_big("BigC").into(),
        None,
        &mut Work::default(),
    )))
    .unwrap();
    assert!(
        lib.resolve().err().unwrap().contains("16M pixel budget"),
        "three enabled 8M-pixel HD effect sheets must hit the 16M active cap"
    );
    lib.entries[2].enabled = false;
    assert!(lib.resolve().is_ok());

    // Verified room import rejects a third 8M-pixel sheet immediately against 16M.
    let mut room = ModLibrary::default();
    for name in ["RoomA", "RoomB"] {
        let bytes = make_big(name);
        let info = ModInfo {
            name: name.into(),
            zip: FileInfo::of(&bytes),
            scripts: Scripts::default(),
        };
        pollster::block_on(Box::pin(room.import(
            bytes.into(),
            Some(&info),
            &mut Work::default(),
        )))
        .unwrap();
    }
    let third_bytes = make_big("RoomC");
    let third_info = ModInfo {
        name: "RoomC".into(),
        zip: FileInfo::of(&third_bytes),
        scripts: Scripts::default(),
    };
    let third = pollster::block_on(Box::pin(room.import(
        third_bytes.into(),
        Some(&third_info),
        &mut Work::default(),
    )));
    assert!(
        third.unwrap_err().contains("16M pixel budget"),
        "third 8M-pixel HD effect sheet in a room must hit the 16M cap"
    );

    // Combined 16M active pixel cap covers 1x effect sheets as well: when 16M is
    // already active, enabling another 1x effect sheet fails resolve(); when
    // headroom remains, it resolves cleanly.
    let mut add_lib = ModLibrary::default();
    add_lib
        .add(Arc::new(ModPackage::parse(&make_big("PreA")).unwrap()))
        .unwrap();
    add_lib
        .add(Arc::new(ModPackage::parse(&make_big("PreB")).unwrap()))
        .unwrap();
    let legacy_png = make_fx_png(16, 16);
    let legacy_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"LegacyFx","vehicle_destroyed":{"file":"fx.png","columns":1,"rows":1}}"#,
        ),
        ("fx.png", &legacy_png),
    ]);
    let legacy_pkg = Arc::new(ModPackage::parse(&legacy_zip).unwrap());
    add_lib.add(legacy_pkg.clone()).unwrap();
    assert!(
        add_lib
            .resolve()
            .err()
            .unwrap()
            .contains("16M pixel budget"),
        "1x effect sheet must be charged against the combined 16M active pixel budget"
    );
    add_lib.entries[2].enabled = false;
    assert!(add_lib.resolve().is_ok());

    let mut mixed_lib = ModLibrary::single(Arc::new(ModPackage::parse(&make_big("PreD")).unwrap()));
    mixed_lib.add(legacy_pkg).unwrap();
    assert!(mixed_lib.resolve().is_ok());
    assert_eq!(mixed_lib.entries.len(), 2);
}

#[test]
fn manifest_metadata_compatibility_and_relations_validation() {
    let parse_manifest = |mut m: serde_json::Value| {
        m["schema"] = json!(1);
        m["rules"] = json!(["r.jsonc"]);
        ModPackage::parse(&zip(&[
            ("mod.json", m.to_string().as_bytes()),
            ("r.jsonc", RULE),
        ]))
    };

    // Valid full metadata manifest.
    let full = parse_manifest(json!({
        "name": "Signal Pack",
        "id": "signal.pack_1-beta",
        "version": "1.2.0-beta.1+42",
        "author": "Jane Doe",
        "description": "Balances scouts and adds new opening funds.",
        "target_game": "free",
        "requires": ["core-lib", "shared.rules"],
        "conflicts": ["old-mod"],
        "load_after": ["base-tune", "core-lib"]
    }))
    .unwrap();
    assert_eq!(full.id(), Some("signal.pack_1-beta"));
    assert_eq!(full.effective_id(), "signal.pack_1-beta");
    assert_eq!(full.version(), Some("1.2.0-beta.1+42"));
    assert_eq!(full.author(), Some("Jane Doe"));
    assert_eq!(
        full.description(),
        Some("Balances scouts and adds new opening funds.")
    );
    assert_eq!(full.target_game(), TargetGame::Free);
    assert_eq!(full.requires(), ["core-lib", "shared.rules"]);
    assert_eq!(full.conflicts(), ["old-mod"]);
    assert_eq!(full.load_after(), ["base-tune", "core-lib"]);
    assert!(!full.metadata().is_empty());

    // Omitted metadata defaults cleanly and derives fallback ID from name.
    let minimal = parse_manifest(json!({"name": "Frost's Ember (v2.0)"})).unwrap();
    assert_eq!(minimal.id(), None);
    assert_eq!(minimal.effective_id(), "frost-s-ember-v2-0");
    assert_eq!(minimal.version(), None);
    assert_eq!(minimal.author(), None);
    assert_eq!(minimal.description(), None);
    assert_eq!(minimal.target_game(), TargetGame::Any);
    assert!(minimal.requires().is_empty());
    assert!(minimal.conflicts().is_empty());
    assert!(minimal.load_after().is_empty());
    assert!(minimal.metadata().is_empty());

    // Explicit target_game values.
    assert_eq!(
        parse_manifest(json!({"name": "AnyMod", "target_game": "any"}))
            .unwrap()
            .target_game(),
        TargetGame::Any
    );
    assert_eq!(
        parse_manifest(json!({"name": "YrMod", "target_game": "yr"}))
            .unwrap()
            .target_game(),
        TargetGame::Yr
    );

    // Explicit null rejection for every optional field.
    for field in [
        "id",
        "version",
        "author",
        "description",
        "target_game",
        "requires",
        "conflicts",
        "load_after",
    ] {
        let mut m = json!({"name": "NullTest"});
        m[field] = json!(null);
        assert!(parse_manifest(m).is_err(), "{field}: null must be rejected");
    }

    // Invalid `id` values.
    for bad_id in [
        "",
        "-leading",
        ".leading",
        "_leading",
        "Upper",
        "has space",
        "bad/slash",
        &"a".repeat(49),
    ] {
        assert!(
            parse_manifest(json!({"name": "BadId", "id": bad_id})).is_err(),
            "id={bad_id:?}"
        );
    }

    // Invalid `version` values.
    for bad_ver in [
        "",
        ".1.0",
        "-1.0",
        "1.0 beta",
        "1.0\n",
        "1.0 ",
        " 1.0",
        &"1".repeat(33),
    ] {
        assert!(
            parse_manifest(json!({"name": "BadVer", "version": bad_ver})).is_err(),
            "version={bad_ver:?}"
        );
    }

    // Invalid `author` and `description` values (empty, untrimmed, control chars, non-ASCII, too long).
    for bad_author in [
        "",
        " ",
        " Alice",
        "Alice ",
        "A\nb",
        "A\tb",
        "Élan",
        &"a".repeat(49),
    ] {
        assert!(
            parse_manifest(json!({"name": "BadAuthor", "author": bad_author})).is_err(),
            "author={bad_author:?}"
        );
    }
    for bad_desc in [
        "",
        "  ",
        " Leading",
        "Trailing ",
        "Line 1\nLine 2",
        "Non-ASCII — dash",
        &"d".repeat(161),
    ] {
        assert!(
            parse_manifest(json!({"name": "BadDesc", "description": bad_desc})).is_err(),
            "description={bad_desc:?}"
        );
    }

    // Invalid `target_game`.
    assert!(parse_manifest(json!({"name": "BadTarget", "target_game": "ra2"})).is_err());

    // Self-reference rejection (both explicit id and derived fallback id).
    for field in ["requires", "conflicts", "load_after"] {
        assert!(
            parse_manifest(json!({"name": "My Mod", field: ["my-mod"]}))
                .unwrap_err()
                .contains("reference itself"),
            "fallback self-ref in {field}"
        );
        assert!(
            parse_manifest(json!({"name": "Other Name", "id": "custom-id", field: ["custom-id"]}))
                .unwrap_err()
                .contains("reference itself"),
            "explicit self-ref in {field}"
        );
    }

    // Duplicate entries and >8 relation limit.
    let nine: Vec<String> = (0..9).map(|i| format!("dep-{i}")).collect();
    for field in ["requires", "conflicts", "load_after"] {
        assert!(
            parse_manifest(json!({"name": "Dup", field: ["dep-a", "dep-a"]}))
                .unwrap_err()
                .contains("duplicate"),
            "duplicate in {field}"
        );
        assert!(
            parse_manifest(json!({"name": "TooMany", field: nine}))
                .unwrap_err()
                .contains("at most 8"),
            "budget in {field}"
        );
        assert!(
            parse_manifest(json!({"name": "BadSlug", field: ["NotValid"]})).is_err(),
            "invalid slug in {field}"
        );
    }

    // Overlap between `conflicts` and `requires` or `load_after`.
    assert!(
        parse_manifest(json!({"name": "Overlap1", "requires": ["a"], "conflicts": ["a"]}))
            .unwrap_err()
            .contains("cannot also be in requires")
    );
    assert!(
        parse_manifest(json!({"name": "Overlap2", "load_after": ["a"], "conflicts": ["a"]}))
            .unwrap_err()
            .contains("cannot also be in load_after")
    );
}

#[test]
fn library_dependencies_conflicts_ordering_targets_and_stable_sort() {
    let make = |mut m: serde_json::Value| -> Arc<ModPackage> {
        m["schema"] = json!(1);
        m["rules"] = json!(["r.jsonc"]);
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", m.to_string().as_bytes()),
                ("r.jsonc", RULE),
            ]))
            .unwrap(),
        )
    };

    // Duplicate explicit `id` is rejected in ModLibrary::add even if names differ.
    let mut dup_lib = ModLibrary::default();
    dup_lib
        .add(make(json!({"name": "Core One", "id": "core"})))
        .unwrap();
    assert!(
        dup_lib
            .add(make(json!({"name": "Core Two", "id": "core"})))
            .unwrap_err()
            .contains("Mod id 'core' is already in the list")
    );

    // `requires`: missing, disabled, out-of-order, satisfied (via explicit id and fallback id).
    let core = make(json!({"name": "Core Base"})); // fallback id: "core-base"
    let addon = make(json!({"name": "Addon", "requires": ["core-base"]}));

    let mut lib = ModLibrary::single(addon.clone());
    assert!(
        lib.resolve()
            .err()
            .unwrap()
            .contains("requires 'core-base'")
    );

    lib.add(core.clone()).unwrap();
    // Currently [Addon, Core Base] -> out of order.
    assert_eq!(
        lib.resolve().err().unwrap(),
        "Addon must load after 'Core Base' (core-base)."
    );

    // Disabled dependency reports clearly.
    lib.entries[1].enabled = false;
    let disabled_err = lib.resolve().err().unwrap();
    assert!(
        disabled_err.contains("Addon requires 'core-base'") && disabled_err.contains("off"),
        "{disabled_err}"
    );
    lib.entries[1].enabled = true;

    // Auto-sort fixes order cleanly and returns true, then false when already sorted.
    assert!(lib.sort_by_dependencies().unwrap());
    assert_eq!(
        lib.entries
            .iter()
            .map(|e| e.package.name())
            .collect::<Vec<_>>(),
        ["Core Base", "Addon"]
    );
    assert!(!lib.sort_by_dependencies().unwrap());
    assert!(lib.resolve().unwrap().is_some());

    // `conflicts` detected in both directions.
    let alpha = make(json!({"name": "Alpha", "id": "alpha"}));
    let beta = make(json!({"name": "Beta", "conflicts": ["alpha"]}));
    for pair in [[alpha.clone(), beta.clone()], [beta.clone(), alpha.clone()]] {
        let mut c_lib = ModLibrary::default();
        for p in pair {
            c_lib.add(p).unwrap();
        }
        let err = c_lib.resolve().err().unwrap();
        assert!(err.contains("Beta conflicts with 'Alpha'"), "{err}");
    }

    // `load_after`: satisfied, violated, and ignored when target is disabled/absent.
    let early = make(json!({"name": "Early", "id": "early"}));
    let late = make(json!({"name": "Late", "load_after": ["early"]}));
    let mut order_lib = ModLibrary::single(late.clone());
    assert!(order_lib.resolve().unwrap().is_some()); // ignored when absent
    order_lib.add(early.clone()).unwrap();
    assert_eq!(
        order_lib.resolve().err().unwrap(),
        "Late must load after 'Early'."
    );
    order_lib.entries[1].enabled = false;
    assert!(order_lib.resolve().unwrap().is_some()); // ignored when disabled
    order_lib.entries[1].enabled = true;
    assert!(order_lib.sort_by_dependencies().unwrap());
    assert!(order_lib.resolve().unwrap().is_some());

    // Stable topological sort preserves relative order of unrelated mods and keeps disabled rows in place.
    let u1 = make(json!({"name": "Unrelated 1"}));
    let u2 = make(json!({"name": "Unrelated 2"}));
    let off = make(json!({"name": "Disabled Mid"}));
    let a = make(json!({"name": "A", "id": "a"}));
    let b = make(json!({"name": "B", "id": "b", "requires": ["a"]}));
    let c = make(json!({"name": "C", "id": "c", "load_after": ["b"]}));
    let mut stable = ModLibrary::default();
    for p in [c, u1, off, b, u2, a] {
        stable.add(p).unwrap();
    }
    stable.entries[2].enabled = false;
    assert!(stable.sort_by_dependencies().unwrap());
    assert_eq!(
        stable
            .entries
            .iter()
            .map(|e| (e.package.name(), e.enabled))
            .collect::<Vec<_>>(),
        [
            ("Unrelated 1", true),
            ("Unrelated 2", true),
            ("Disabled Mid", false),
            ("A", true),
            ("B", true),
            ("C", true),
        ]
    );
    assert!(stable.resolve().unwrap().is_some());

    // Cycle detection in both `resolve()` and `sort_by_dependencies()`.
    // Downstream dependents of a cycle and upstream prerequisites are excluded
    // from the reported cycle members.
    let upstream = make(json!({"name": "Upstream", "id": "upstream"}));
    let cyc_a = make(json!({"name": "Cycle A", "id": "cyc-a", "requires": ["upstream", "cyc-b"]}));
    let cyc_b = make(json!({"name": "Cycle B", "id": "cyc-b", "load_after": ["cyc-a"]}));
    let downstream_1 = make(json!({"name": "Downstream 1", "id": "down-1", "requires": ["cyc-a"]}));
    let downstream_2 =
        make(json!({"name": "Downstream 2", "id": "down-2", "load_after": ["down-1"]}));
    let mut cyc = ModLibrary::default();
    for p in [upstream, cyc_a, cyc_b, downstream_1, downstream_2] {
        cyc.add(p).unwrap();
    }
    let cyc_err = cyc.resolve().err().unwrap();
    assert_eq!(cyc_err, "Circular dependency between: Cycle A, Cycle B.");
    assert_eq!(cyc.sort_by_dependencies().unwrap_err(), cyc_err);
    assert!(!cyc.can_sort_by_dependencies());

    // Explicit `id` vs derived fallback `id` collisions are rejected in both insertion orders.
    let fallback_foo = make(json!({"name": "Foo Bar"})); // fallback id: "foo-bar"
    let explicit_foo = make(json!({"name": "Custom Name", "id": "foo-bar"}));
    for pair in [
        [fallback_foo.clone(), explicit_foo.clone()],
        [explicit_foo.clone(), fallback_foo.clone()],
    ] {
        let mut coll = ModLibrary::default();
        coll.add(pair[0].clone()).unwrap();
        let err = coll.add(pair[1].clone()).unwrap_err();
        assert!(
            err.contains("Mod id 'foo-bar' is already in the list"),
            "{err}"
        );
    }

    // Multiple mods with colliding derived fallback IDs ("Foo Bar" and "Foo-Bar")
    // are both checked by `requires`, `load_after`, and `conflicts`.
    let foo_space = make(json!({"name": "Foo Bar"})); // fallback id: "foo-bar"
    let foo_dash = make(json!({"name": "Foo-Bar"})); // fallback id: "foo-bar"

    // `load_after` must load after BOTH matching fallback providers.
    let after_foo = make(json!({"name": "After Foo", "load_after": ["foo-bar"]}));
    let mut dup_fb = ModLibrary::default();
    dup_fb.add(foo_space.clone()).unwrap();
    dup_fb.add(after_foo).unwrap();
    dup_fb.add(foo_dash.clone()).unwrap();
    assert_eq!(
        dup_fb.resolve().err().unwrap(),
        "After Foo must load after 'Foo-Bar'."
    );
    assert!(dup_fb.sort_by_dependencies().unwrap());
    assert_eq!(
        dup_fb
            .entries
            .iter()
            .map(|e| e.package.name())
            .collect::<Vec<_>>(),
        ["Foo Bar", "Foo-Bar", "After Foo"]
    );
    assert!(dup_fb.resolve().unwrap().is_some());

    // `requires` must also load after BOTH matching fallback providers.
    let req_foo = make(json!({"name": "Req Foo", "requires": ["foo-bar"]}));
    let mut dup_req = ModLibrary::default();
    dup_req.add(foo_space.clone()).unwrap();
    dup_req.add(req_foo).unwrap();
    dup_req.add(foo_dash.clone()).unwrap();
    assert_eq!(
        dup_req.resolve().err().unwrap(),
        "Req Foo must load after 'Foo-Bar'."
    );
    assert!(dup_req.sort_by_dependencies().unwrap());
    assert_eq!(
        dup_req
            .entries
            .iter()
            .map(|e| e.package.name())
            .collect::<Vec<_>>(),
        ["Foo Bar", "Foo-Bar", "Req Foo"]
    );
    assert!(dup_req.resolve().unwrap().is_some());

    // `conflicts` matches every enabled fallback provider even if the first is disabled.
    let conf_foo = make(json!({"name": "Conf Foo", "conflicts": ["foo-bar"]}));
    let mut dup_conf = ModLibrary::default();
    dup_conf.add(foo_space).unwrap();
    dup_conf.add(foo_dash).unwrap();
    dup_conf.add(conf_foo).unwrap();
    assert_eq!(
        dup_conf.resolve().err().unwrap(),
        "Conf Foo conflicts with 'Foo Bar'."
    );
    dup_conf.entries[0].enabled = false;
    assert_eq!(
        dup_conf.resolve().err().unwrap(),
        "Conf Foo conflicts with 'Foo-Bar'."
    );
    dup_conf.entries[1].enabled = false;
    assert!(dup_conf.resolve().unwrap().is_some());

    // Out-of-order diagnostic includes display name and slug when they differ.
    let custom_core = make(json!({"name": "My Core Pack", "id": "core-id"}));
    let custom_addon = make(json!({"name": "My Addon", "requires": ["core-id"]}));
    let mut custom_order = ModLibrary::single(custom_addon);
    custom_order.add(custom_core).unwrap();
    assert_eq!(
        custom_order.resolve().err().unwrap(),
        "My Addon must load after 'My Core Pack' (core-id)."
    );

    // `target_game` compatibility checks: Free Pack vs Yuri's Revenge vs Any.
    let free_mod = make(json!({"name": "Free Mod", "target_game": "free"}));
    let yr_mod = make(json!({"name": "YR Mod", "target_game": "yr"}));
    let any_mod = make(json!({"name": "Any Mod", "target_game": "any"}));

    let free_lib = ModLibrary::single(free_mod);
    assert!(free_lib.resolve_for(Some(Pack::Free)).unwrap().is_some());
    assert!(
        free_lib
            .resolve_for(Some(Pack::Yuri))
            .err()
            .unwrap()
            .contains("Free Mod targets Free Pack, not Yuri's Revenge")
    );

    let yr_lib = ModLibrary::single(yr_mod);
    assert!(yr_lib.resolve_for(Some(Pack::Yuri)).unwrap().is_some());
    assert!(
        yr_lib
            .resolve_for(Some(Pack::Free))
            .err()
            .unwrap()
            .contains("YR Mod targets Yuri's Revenge, not Free Pack")
    );

    let any_lib = ModLibrary::single(any_mod);
    assert!(any_lib.resolve_for(Some(Pack::Free)).unwrap().is_some());
    assert!(any_lib.resolve_for(Some(Pack::Yuri)).unwrap().is_some());
}

#[test]
fn layered_art_packs_record_layering_override_and_provider_summary() {
    let a = packed("Alpha", "Dawn", SIMPLE);
    let b = packed("Beta", "Dusk", SIMPLE);
    let mut lib = ModLibrary::single(a.clone());
    lib.add(b.clone()).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    assert_eq!(set.art.len(), 2);
    assert_eq!(set.art_provider(), Some("Beta"));
    assert_eq!(set.art_provider_summary().as_deref(), Some("Alpha, Beta"));
    assert!(
        set.overrides
            .iter()
            .any(|line| line == "Beta layers art over earlier mods."),
        "{:?}",
        set.overrides
    );
}

#[test]
fn effects_validation_layering_cap_and_hd_budget() {
    let png_a = art::tests::png(8, 4, [255, 0, 0, 255]);
    let png_b = art::tests::png(16, 8, [0, 255, 0, 255]);
    let png_c = art::tests::png(8, 4, [0, 0, 255, 255]);

    // Reject unknown `on`, missing `anim` target, duplicate trigger within one mod,
    // and declaring both `vehicle_destroyed` and default `on: destroyed`.
    for bad in [
        json!({"schema":1,"name":"Bad","effects":[{"on":"spawned","target":"X","file":"a.png","columns":1,"rows":1}]}),
        json!({"schema":1,"name":"Bad","effects":[{"on":"anim","file":"a.png","columns":1,"rows":1}]}),
        json!({"schema":1,"name":"Bad","effects":[
            {"on":"anim","target":"EXP1","file":"a.png","columns":1,"rows":1},
            {"on":"anim","target":"exp1","file":"a.png","columns":1,"rows":1}
        ]}),
        json!({"schema":1,"name":"Bad",
            "vehicle_destroyed":{"file":"a.png","columns":1,"rows":1},
            "effects":[{"on":"destroyed","file":"a.png","columns":1,"rows":1}]
        }),
    ] {
        assert!(
            ModPackage::parse(&zip(&[
                ("mod.json", bad.to_string().as_bytes()),
                ("a.png", &png_a),
            ]))
            .is_err(),
            "should reject {bad}"
        );
    }

    // Mod A declares MESKIFF destroyed + ART-EXP1 anim + default destroyed.
    // Mod B overrides ART-EXP1 anim (HD scale 2) + adds CARX destroyed.
    let mod_a = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "FxA",
                    "effects": [
                        {"on": "destroyed", "file": "a.png", "columns": 2, "rows": 1},
                        {"on": "destroyed", "target": "meskiff", "file": "a.png", "columns": 2, "rows": 1, "offset": [0, -4]},
                        {"on": "anim", "target": "art-exp1", "file": "a.png", "columns": 2, "rows": 1}
                    ]
                })
                .to_string()
                .as_bytes(),
            ),
            ("a.png", &png_a),
        ]))
        .unwrap(),
    );
    let mod_b = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "FxB",
                    "effects": [
                        {"on": "destroyed", "target": "CARX", "file": "c.png", "columns": 2, "rows": 1},
                        {"on": "anim", "target": "ART-EXP1", "file": "b.png", "columns": 2, "rows": 1, "scale": 2}
                    ]
                })
                .to_string()
                .as_bytes(),
            ),
            ("b.png", &png_b),
            ("c.png", &png_c),
        ]))
        .unwrap(),
    );
    let mut lib = ModLibrary::single(mod_a);
    lib.add(mod_b).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    assert!(set.effects.vehicle_destroyed.is_some());
    assert!(set.effects.destroyed_by_type.contains_key("MESKIFF"));
    assert!(set.effects.destroyed_by_type.contains_key("CARX"));
    assert_eq!(set.effects.anims["ART-EXP1"].scale, 2);
    assert!(
        set.overrides
            .iter()
            .any(|o| o == "FxB replaces animation effect ART-EXP1."),
        "{:?}",
        set.overrides
    );
    // Every resolved sheet has a unique Sheet.id so Frames never collide.
    let ids: std::collections::BTreeSet<usize> = set
        .effects
        .vehicle_destroyed
        .iter()
        .chain(set.effects.destroyed_by_type.values())
        .chain(set.effects.anims.values())
        .map(|s| s.id)
        .collect();
    assert_eq!(ids.len(), 4);

    // Aggregate 32-effect cap across enabled mods.
    let make_many = |name: &str, count: usize| {
        let entries: Vec<_> = (0..count)
            .map(|i| {
                json!({
                    "on": "anim",
                    "target": format!("{name}_A{i}"),
                    "file": "a.png",
                    "columns": 2,
                    "rows": 1
                })
            })
            .collect();
        Arc::new(
            ModPackage::parse(&zip(&[
                (
                    "mod.json",
                    json!({"schema": 1, "name": name, "effects": entries})
                        .to_string()
                        .as_bytes(),
                ),
                ("a.png", &png_a),
            ]))
            .unwrap(),
        )
    };
    let mut cap_lib = ModLibrary::single(make_many("ManyA", 20));
    cap_lib.add(make_many("ManyB", 13)).unwrap();
    assert!(
        cap_lib
            .resolve()
            .err()
            .unwrap()
            .contains("above 32 mod effects")
    );

    // Aggregate 16M HD pixel budget applies across `effects` sheets as well.
    let big_png = art::tests::png(4096, 2048, [255, 80, 20, 255]);
    let make_big_fx = |name: &str| {
        zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": name,
                    "effects": [{
                        "on": "anim",
                        "target": "BIG_BOOM",
                        "file": "fx.png",
                        "columns": 4,
                        "rows": 2,
                        "scale": 4
                    }]
                })
                .to_string()
                .as_bytes(),
            ),
            ("fx.png", &big_png),
        ])
    };
    let mut hd_lib = ModLibrary::default();
    hd_lib
        .add(Arc::new(ModPackage::parse(&make_big_fx("BigFx1")).unwrap()))
        .unwrap();
    hd_lib
        .add(Arc::new(ModPackage::parse(&make_big_fx("BigFx2")).unwrap()))
        .unwrap();
    hd_lib
        .add(Arc::new(ModPackage::parse(&make_big_fx("BigFx3")).unwrap()))
        .unwrap();
    assert!(hd_lib.resolve().err().unwrap().contains("16M pixel budget"));
    hd_lib.entries[2].enabled = false;
    assert!(hd_lib.resolve().is_ok());
}

#[test]
fn effect_image_deduplication_mixed_scale_and_1x_aggregate_budget() {
    let png_1m = art::tests::png(1024, 1024, [200, 100, 50, 255]);

    // (a) 32 `effects` entries sharing one 1M-pixel PNG decode once, share `Arc::ptr_eq`,
    // and count its pixels only once against the 16M budget.
    let shared_entries: Vec<_> = (0..32)
        .map(|i| {
            json!({
                "on": "anim",
                "target": format!("SHARED_{i}"),
                "file": "shared.png",
                "columns": 2,
                "rows": 2
            })
        })
        .collect();
    let shared_pkg = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({"schema": 1, "name": "Shared32", "effects": shared_entries})
                    .to_string()
                    .as_bytes(),
            ),
            ("shared.png", &png_1m),
        ]))
        .unwrap(),
    );
    assert_eq!(shared_pkg.effects.len(), 32);
    assert_eq!(shared_pkg.unique_effect_pixels(), 1024 * 1024);
    let first_img = shared_pkg.effects[0].1.image();
    assert!(
        shared_pkg
            .effects
            .iter()
            .all(|(_, sheet)| Arc::ptr_eq(first_img, sheet.image())),
        "all 32 effect entries referencing one PNG must share the decoded Arc<RgbaImage>"
    );

    // Mixed scale on the same PNG validates per-entry dimensions and per-scale pixel caps.
    let png_8x8 = art::tests::png(8, 8, [10, 20, 30, 255]);
    let mixed_ok = ModPackage::parse(&zip(&[
        (
            "mod.json",
            json!({
                "schema": 1,
                "name": "MixedOk",
                "effects": [
                    {"on": "anim", "target": "A1", "file": "fx.png", "columns": 2, "rows": 1, "scale": 1},
                    {"on": "anim", "target": "A2", "file": "fx.png", "columns": 2, "rows": 1, "scale": 2}
                ]
            })
            .to_string()
            .as_bytes(),
        ),
        ("fx.png", &png_8x8),
    ]))
    .unwrap();
    assert!(Arc::ptr_eq(
        mixed_ok.effects[0].1.image(),
        mixed_ok.effects[1].1.image()
    ));

    // Scale 2 on a shared 6x4 (2-col => 3x4 cell) PNG must be rejected even after scale 1 succeeds.
    let png_6x4 = art::tests::png(6, 4, [10, 20, 30, 255]);
    assert!(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "MixedBadDiv",
                    "effects": [
                        {"on": "anim", "target": "A1", "file": "fx.png", "columns": 2, "rows": 1, "scale": 1},
                        {"on": "anim", "target": "A2", "file": "fx.png", "columns": 2, "rows": 1, "scale": 2}
                    ]
                })
                .to_string()
                .as_bytes(),
            ),
            ("fx.png", &png_6x4),
        ]))
        .is_err()
    );

    // Scale 1 on a shared 2048x1024 (2M px) PNG must be rejected even after scale 2 succeeds.
    let png_2m = art::tests::png(2048, 1024, [10, 20, 30, 255]);
    assert!(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "MixedBadCap",
                    "effects": [
                        {"on": "anim", "target": "A1", "file": "fx.png", "columns": 4, "rows": 2, "scale": 2},
                        {"on": "anim", "target": "A2", "file": "fx.png", "columns": 4, "rows": 2, "scale": 1}
                    ]
                })
                .to_string()
                .as_bytes(),
            ),
            ("fx.png", &png_2m),
        ]))
        .is_err()
    );

    // (b) Distinct 1x PNGs exceeding the 16M aggregate pixel cap are rejected in ModPackage::load,
    // ModLibrary::add, and ModLibrary::import.
    let build_distinct_1x = |name: &str, count: usize| {
        let entries: Vec<_> = (0..count)
            .map(|i| {
                json!({
                    "on": "anim",
                    "target": format!("{name}_FX{i}"),
                    "file": format!("fx{i}.png"),
                    "columns": 2,
                    "rows": 2
                })
            })
            .collect();
        let manifest = json!({"schema": 1, "name": name, "effects": entries}).to_string();
        let names: Vec<String> = (0..count).map(|i| format!("fx{i}.png")).collect();
        let mut files: Vec<(&str, &[u8])> = Vec::with_capacity(count + 1);
        files.push(("mod.json", manifest.as_bytes()));
        for file_name in &names {
            files.push((file_name.as_str(), &png_1m));
        }
        zip(&files)
    };

    // 16 distinct 1M-px 1x PNGs fit cleanly; 17 exceed the 16M cap in ModPackage::load.
    let ok_16 = ModPackage::parse(&build_distinct_1x("Exact16", 16)).unwrap();
    assert_eq!(ok_16.unique_effect_pixels(), 16 * 1024 * 1024);
    assert!(
        ModPackage::parse(&build_distinct_1x("Over17", 17))
            .unwrap_err()
            .contains("16M pixel budget")
    );

    // Two mods of 9 distinct 1M-px 1x PNGs each (18M > 16M) can both be
    // installed locally, but enabling both fails resolve() against the 16M cap.
    let zip_9a = build_distinct_1x("NineA", 9);
    let zip_9b = build_distinct_1x("NineB", 9);
    let mut add_lib = ModLibrary::default();
    add_lib
        .add(Arc::new(ModPackage::parse(&zip_9a).unwrap()))
        .unwrap();
    add_lib
        .add(Arc::new(ModPackage::parse(&zip_9b).unwrap()))
        .unwrap();
    assert!(
        add_lib
            .resolve()
            .err()
            .unwrap()
            .contains("16M pixel budget")
    );
    add_lib.entries[1].enabled = false;
    assert!(add_lib.resolve().is_ok());

    // In a verified room import, the second package is rejected before accepting.
    let mut import_lib = ModLibrary::default();
    let info_a = ModInfo {
        name: "NineA".into(),
        zip: FileInfo::of(&zip_9a),
        scripts: Scripts::default(),
    };
    let info_b = ModInfo {
        name: "NineB".into(),
        zip: FileInfo::of(&zip_9b),
        scripts: Scripts::default(),
    };
    pollster::block_on(Box::pin(import_lib.import(
        zip_9a.into(),
        Some(&info_a),
        &mut Work::default(),
    )))
    .unwrap();
    assert!(
        pollster::block_on(Box::pin(import_lib.import(
            zip_9b.into(),
            Some(&info_b),
            &mut Work::default(),
        )))
        .unwrap_err()
        .contains("16M pixel budget")
    );
}

#[test]
fn strings_manifest_and_json_validation() {
    let valid = json!({
        "schema": 1,
        "labels": {"NAME:E1": "Rifle Trooper"},
        "units": {"LANTERN": "Relay Rover", "vehicle:DUAL": "Dual Tank"},
        "countries": {"Frost": "Northern Frost"}
    })
    .to_string();
    let pkg = ModPackage::parse(&zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Labels","strings":"strings.json"}"#,
        ),
        ("strings.json", valid.as_bytes()),
    ]))
    .unwrap();
    let contents = pkg.contents();
    assert!(contents.strings);
    assert_eq!(contents.summary(None), "Strings");
    assert!(pkg.strings.is_some());

    // Explicit null on strings must be rejected.
    assert!(
        error(&[(
            "mod.json",
            br#"{"schema":1,"name":"NullStrings","strings":null}"#,
        )])
        .contains("wrong field type")
    );
    // Missing declared file and non-.json extension must be rejected.
    assert!(
        error(&[(
            "mod.json",
            br#"{"schema":1,"name":"MissingStrings","strings":"strings.json"}"#,
        )])
        .contains("Strings")
    );
    assert!(
        error(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"WrongExt","strings":"strings.txt"}"#,
            ),
            ("strings.txt", valid.as_bytes()),
        ])
        .contains(".json")
    );
    // Invalid strings.json content is rejected with a Strings diagnostic.
    assert!(
        error(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"BadStrings","strings":"strings.json"}"#,
            ),
            (
                "strings.json",
                br#"{"schema":1,"labels":{"Name:A":"1","name:a":"2"}}"#,
            ),
        ])
        .contains("duplicate key")
    );
}

#[test]
fn strings_layer_in_load_order_and_enforce_combined_cap() {
    let make = |name: &str, data: serde_json::Value| {
        Arc::new(
            ModPackage::parse(&zip(&[
                (
                    "mod.json",
                    json!({"schema": 1, "name": name, "strings": "strings.json"})
                        .to_string()
                        .as_bytes(),
                ),
                ("strings.json", data.to_string().as_bytes()),
            ]))
            .unwrap(),
        )
    };
    let a = make(
        "First",
        json!({
            "schema": 1,
            "labels": {"NAME:E1": "First Trooper", "ONLY_A": "From A"},
            "units": {"vehicle:DUAL": "First Dual"},
            "countries": {"Frost": "First Frost"}
        }),
    );
    let b = make(
        "Second",
        json!({
            "schema": 1,
            "labels": {"NAME:E1": "Second Trooper"},
            "units": {"VEHICLE:DUAL": "Second Dual"},
            "countries": {"frost": "Second Frost", "Ember": "Southern Ember"}
        }),
    );
    let mut lib = ModLibrary::single(a.clone());
    lib.add(b.clone()).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    let s = set.strings.as_ref().unwrap();
    let u = |t: &str| t.encode_utf16().collect::<Vec<u16>>();
    assert_eq!(s.labels.get(&b"name:e1"[..]), Some(&u("Second Trooper")));
    assert_eq!(s.labels.get(&b"only_a"[..]), Some(&u("From A")));
    assert_eq!(
        s.qualified_units.get(&("vehicle", b"dual".to_vec())),
        Some(&u("Second Dual"))
    );
    assert_eq!(s.find_country("Frost"), Some("Second Frost"));
    assert_eq!(s.find_country("Ember"), Some("Southern Ember"));
    assert!(
        set.overrides
            .iter()
            .any(|msg| msg == "Second layers custom strings over earlier mods."),
        "{:?}",
        set.overrides
    );

    // Reordering flips the winner cleanly.
    let mut rev = ModLibrary::single(b);
    rev.add(a).unwrap();
    let set_rev = rev.resolve().unwrap().unwrap();
    let sr = set_rev.strings.as_ref().unwrap();
    assert_eq!(sr.labels.get(&b"name:e1"[..]), Some(&u("First Trooper")));
    assert_eq!(sr.find_country("Frost"), Some("First Frost"));

    // Combined entries > MAX_COMBINED_ENTRIES (4,096) are rejected.
    let bulk = |prefix: &str, count: usize| {
        let mut map = serde_json::Map::new();
        for i in 0..count {
            map.insert(format!("{prefix}{i}"), json!("v"));
        }
        json!({"schema": 1, "labels": map})
    };
    let mut cap_lib = ModLibrary::single(make("CapA", bulk("A", 2048)));
    cap_lib.add(make("CapB", bulk("B", 2048))).unwrap();
    assert!(cap_lib.resolve().is_ok());
    cap_lib.add(make("CapC", bulk("C", 1))).unwrap();
    assert!(
        cap_lib
            .resolve()
            .expect_err("should exceed combined custom string cap")
            .contains("4096 custom strings")
    );
}

#[test]
fn audio_manifest_validates_formats_deduplicates_and_rejects_invalid() {
    use glasnost_fmt::adpcm::IMA_MAX_INDEX;
    use glasnost_fmt::aud::{AudCompression, AudWriter};
    use glasnost_fmt::pcm::Pcm;
    use glasnost_fmt::wav::{WavInfo, ima_wav};

    let pcm1 = Pcm::synthetic_tone(22050, 1, 400, 40, 6000, 1);
    let pcm2 = Pcm::synthetic_tone(11025, 1, 300, 50, 5000, 2);
    let wav1 = pcm1.to_wav();
    let (ima_wav_bytes, _) = ima_wav(&pcm1, 256);
    let aud_ima = AudWriter {
        compression: AudCompression::Ima,
        pcm: pcm2.clone(),
        chunk_frames: 256,
    }
    .write();
    let aud_ww = AudWriter {
        compression: AudCompression::Westwood,
        pcm: pcm2,
        chunk_frames: 256,
    }
    .write();

    let audio_json = json!({
        "schema": 1,
        "sounds": {
            "ZapFire": {
                "files": ["audio/zap1.wav", "audio/zap2.aud"],
                "volume": 85,
                "min_volume": 15,
                "priority": "high",
                "range": 12,
                "limit": 4,
                "loop": false,
                "random": true,
                "local": true,
                "global": false,
                "shroud": true
            },
            "SharedCue": {
                "files": ["AUDIO/ZAP1.WAV", "audio/ww.aud"]
            }
        },
        "speech": {
            "EVA_TestReady": {
                "file": "audio/ima.wav",
                "sides": ["allied", "soviet"],
                "priority": "important"
            }
        },
        "music": [
            {
                "id": "MOD_THEME_1",
                "name": "Iron Horizon",
                "file": "audio/zap1.wav",
                "normal": true,
                "repeat": false,
                "side": "allied"
            },
            {
                "id": "MOD_THEME_2",
                "file": "audio/ima.wav",
                "side": 1
            }
        ]
    });
    let mod_json = json!({
        "schema": 1,
        "name": "Sound Pack",
        "audio": "audio/audio.json"
    });
    let pkg = ModPackage::parse(&zip(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        ("audio/audio.json", audio_json.to_string().as_bytes()),
        ("audio/zap1.wav", &wav1),
        ("audio/zap2.aud", &aud_ima),
        ("audio/ww.aud", &aud_ww),
        ("audio/ima.wav", &ima_wav_bytes),
    ]))
    .unwrap();
    assert_eq!(pkg.contents().summary(None), "Audio");
    let audio = pkg.audio.as_ref().unwrap();
    assert_eq!(audio.sounds.len(), 2);
    assert_eq!(audio.speech.len(), 1);
    assert_eq!(audio.music.len(), 2);

    // Identical path across sounds and music is deduplicated to one Arc<Vec<u8>>.
    let zap_blob = &audio.sounds["ZAPFIRE"].files[0];
    let shared_blob = &audio.sounds["SHAREDCUE"].files[0];
    let music_blob = &audio.music[0].bytes;
    assert!(Arc::ptr_eq(zap_blob, shared_blob));
    assert!(Arc::ptr_eq(zap_blob, music_blob));
    assert_eq!(
        audio.unique_bytes(),
        wav1.len() + aud_ima.len() + aud_ww.len() + ima_wav_bytes.len()
    );

    // Explicit `null` in mod.json is rejected.
    assert!(
        error(&[("mod.json", br#"{"schema":1,"name":"Bad","audio":null}"#)]).contains("mod.json")
    );

    // Reject invalid audio.json payloads (nulls, duplicates, unknown fields, bad ranges).
    let bad_manifest = |raw: &str| {
        error(&[
            ("mod.json", mod_json.to_string().as_bytes()),
            ("audio/audio.json", raw.as_bytes()),
            ("audio/zap1.wav", &wav1),
            ("audio/zap2.aud", &aud_ima),
        ])
    };
    for raw in [
        r#"[]"#,
        r#"{"schema":2,"sounds":{"A":{"files":["audio/zap1.wav"]}}}"#,
        r#"{"schema":1}"#,
        r#"{"schema":1,"extra":true,"sounds":{"A":{"files":["audio/zap1.wav"]}}}"#,
        r#"{"schema":1,"sounds":null}"#,
        r#"{"schema":1,"speech":null}"#,
        r#"{"schema":1,"music":null}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["audio/zap1.wav"],"volume":null}}}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["audio/zap1.wav"]},"a":{"files":["audio/zap1.wav"]}}}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["audio/zap1.wav"]}},"sounds":{"B":{"files":["audio/zap1.wav"]}}}"#,
        r#"{"schema":1,"sounds":{"A":{"files":[]}}}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["audio/zap1.wav"],"volume":101}}}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["audio/zap1.wav"],"priority":"urgent"}}}"#,
        r#"{"schema":1,"sounds":{"A":["audio/zap1.wav"]}}"#,
        r#"{"schema":1,"speech":{"S":{"file":"audio/zap1.wav","sides":[]}}}"#,
        r#"{"schema":1,"speech":{"S":{"file":"audio/zap1.wav","sides":["allied","allied"]}}}"#,
        r#"{"schema":1,"speech":{"S":{"file":"audio/zap1.wav","sides":null}}}"#,
        r#"{"schema":1,"speech":{"S":{"file":"audio/zap1.wav"},"s":{"file":"audio/zap1.wav"}}}"#,
        r#"{"schema":1,"music":[{"id":"T1","file":"audio/zap1.wav","side":null}]}"#,
        r#"{"schema":1,"music":[{"id":"T1","file":"audio/zap1.wav"},{"id":"t1","file":"audio/zap1.wav"}]}"#,
        r#"{"schema":1,"music":[{"id":"T1","file":"audio/zap2.aud"}]}"#,
        r#"{"schema":1,"music":[{"id":"T1","file":"audio/zap1.wav","side":"mars"}]}"#,
    ] {
        let why = bad_manifest(raw);
        assert!(
            why.contains("Audio:"),
            "expected Audio error for {raw}: {why}"
        );
    }

    // Reject corrupt WAV, empty WAV, corrupt IMA block step index, and corrupt AUD.
    let empty_wav = Pcm {
        sample_rate: 22050,
        channels: 1,
        samples: Vec::new(),
    }
    .to_wav();
    let info = WavInfo::parse(&ima_wav_bytes).unwrap();
    let mut bad_ima = ima_wav_bytes.clone();
    bad_ima[info.data_offset + 2] = IMA_MAX_INDEX + 1;
    let one_sfx = json!({"schema": 1, "sounds": {"S": {"files": ["audio/bad.wav"]}}});
    for bad_bytes in [b"not a wav".as_slice(), &empty_wav, &bad_ima] {
        let why = error(&[
            ("mod.json", mod_json.to_string().as_bytes()),
            ("audio/audio.json", one_sfx.to_string().as_bytes()),
            ("audio/bad.wav", bad_bytes),
        ]);
        assert!(why.contains("invalid or unsupported WAV"), "{why}");
    }
    let one_aud = json!({"schema": 1, "sounds": {"S": {"files": ["audio/bad.aud"]}}});
    let why = error(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        ("audio/audio.json", one_aud.to_string().as_bytes()),
        ("audio/bad.aud", b"corrupt aud bytes"),
    ]);
    assert!(why.contains("invalid or unsupported AUD"), "{why}");

    // Reject per-mod sound cap (> 128).
    let mut too_many = serde_json::Map::new();
    for i in 0..129 {
        too_many.insert(format!("S{i}"), json!({"files": ["audio/zap1.wav"]}));
    }
    let why = error(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        (
            "audio/audio.json",
            json!({"schema": 1, "sounds": too_many})
                .to_string()
                .as_bytes(),
        ),
        ("audio/zap1.wav", &wav1),
    ]);
    assert!(why.contains("128"), "{why}");
}

#[test]
fn audio_layers_in_load_order_and_enforces_combined_caps() {
    use glasnost_audio::speech::LinePriority;
    use glasnost_fmt::pcm::Pcm;

    let wav_a = Pcm::synthetic_tone(11025, 1, 200, 40, 5000, 11).to_wav();
    let wav_b = Pcm::synthetic_tone(11025, 1, 200, 40, 5000, 22).to_wav();

    let make = |name: &str, audio_json: serde_json::Value, wav: &[u8]| {
        Arc::new(
            ModPackage::parse(&zip(&[
                (
                    "mod.json",
                    json!({"schema": 1, "name": name, "audio": "audio.json"})
                        .to_string()
                        .as_bytes(),
                ),
                ("audio.json", audio_json.to_string().as_bytes()),
                ("s.wav", wav),
            ]))
            .unwrap(),
        )
    };

    let mod_a = make(
        "First",
        json!({
            "schema": 1,
            "sounds": {
                "SharedSfx": {"files": ["s.wav"], "volume": 70},
                "OnlyA": {"files": ["s.wav"]}
            },
            "speech": {
                "EVA_Ready": {"file": "s.wav", "priority": "normal"}
            },
            "music": [
                {"id": "LOADING", "file": "s.wav", "normal": false},
                {"id": "TRACK_A", "file": "s.wav"}
            ]
        }),
        &wav_a,
    );
    let mod_b = make(
        "Second",
        json!({
            "schema": 1,
            "sounds": {
                "sharedsfx": {"files": ["s.wav"], "volume": 95}
            },
            "speech": {
                "eva_ready": {"file": "s.wav", "sides": ["allied"], "priority": "critical"}
            },
            "music": [
                {"id": "loading", "file": "s.wav", "normal": false, "repeat": true},
                {"id": "TRACK_B", "file": "s.wav"}
            ]
        }),
        &wav_b,
    );

    let mut lib = ModLibrary::single(mod_a.clone());
    lib.add(mod_b.clone()).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    assert!(
        set.overrides
            .iter()
            .any(|m| m == "Second layers custom audio over earlier mods."),
        "{:?}",
        set.overrides
    );
    let audio = set.audio.as_ref().unwrap();
    assert_eq!(audio.sounds["SHAREDSFX"].volume, 95);
    assert_eq!(*audio.sounds["SHAREDSFX"].files[0], wav_b);
    assert!(audio.sounds.contains_key("ONLYA"));
    // Partial-side speech layering: Allied came from B, Soviet & Yuri stayed from A.
    let eva = &audio.speech["EVA_READY"];
    assert_eq!(*eva.samples[0].as_ref().unwrap().as_slice(), wav_b);
    assert_eq!(*eva.samples[1].as_ref().unwrap().as_slice(), wav_a);
    assert_eq!(*eva.samples[2].as_ref().unwrap().as_slice(), wav_a);
    assert_eq!(eva.priority, Some(LinePriority::Critical));
    // Music: LOADING overridden in place (index 0), TRACK_A kept (1), TRACK_B appended (2).
    assert_eq!(audio.music.len(), 3);
    assert!(audio.music[0].id.eq_ignore_ascii_case("LOADING"));
    assert_eq!(*audio.music[0].bytes, wav_b);
    assert!(audio.music[0].repeat);
    assert_eq!(audio.music[1].id, "TRACK_A");
    assert_eq!(audio.music[2].id, "TRACK_B");

    // Combined sound cap (> 256) is rejected cleanly.
    let bulk_sounds = |prefix: &str, count: usize| {
        let mut map = serde_json::Map::new();
        for i in 0..count {
            map.insert(format!("{prefix}{i}"), json!({"files": ["s.wav"]}));
        }
        json!({"schema": 1, "sounds": map})
    };
    let mut cap_lib = ModLibrary::single(make("CapA", bulk_sounds("A", 128), &wav_a));
    cap_lib
        .add(make("CapB", bulk_sounds("B", 128), &wav_a))
        .unwrap();
    assert!(cap_lib.resolve().is_ok());
    cap_lib
        .add(make("CapC", bulk_sounds("C", 1), &wav_a))
        .unwrap();
    assert!(
        cap_lib
            .resolve()
            .expect_err("should exceed combined custom sound cap")
            .contains("256 custom sounds")
    );
}

#[test]
fn audio_clip_rejects_westwood_and_ima_decompression_bombs_and_cleans_manifest_errors() {
    use glasnost_fmt::aud::{AudCompression, CHUNK_ID};
    use glasnost_fmt::pcm::Pcm;
    use glasnost_fmt::wav::WavInfo;

    // Tiny Westwood AUD (~141 KiB raw) claiming 17_920_000 bytes (> 16 MiB) of
    // decoded 16-bit PCM: must be rejected cleanly before decoding.
    let chunk_out: u16 = 64_000;
    let chunk_in: u16 = 1_000;
    let chunks: u32 = 140;
    let output_size = u32::from(chunk_out) * chunks;
    let compressed_size = (8 + u32::from(chunk_in)) * chunks;
    let mut ww_bomb = Vec::with_capacity(12 + compressed_size as usize);
    ww_bomb.extend_from_slice(&22050u16.to_le_bytes());
    ww_bomb.extend_from_slice(&compressed_size.to_le_bytes());
    ww_bomb.extend_from_slice(&output_size.to_le_bytes());
    ww_bomb.push(0); // mono 8-bit
    ww_bomb.push(AudCompression::Westwood.code());
    for _ in 0..chunks {
        ww_bomb.extend_from_slice(&chunk_in.to_le_bytes());
        ww_bomb.extend_from_slice(&chunk_out.to_le_bytes());
        ww_bomb.extend_from_slice(&CHUNK_ID.to_le_bytes());
        ww_bomb.resize(ww_bomb.len() + usize::from(chunk_in), 0x00);
    }
    assert!(ww_bomb.len() < 200 * 1024);

    let mod_json = json!({"schema": 1, "name": "Bomb Mod", "audio": "audio.json"});
    let why = error(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        (
            "audio.json",
            json!({"schema": 1, "sounds": {"Boom": {"files": ["bomb.aud"]}}})
                .to_string()
                .as_bytes(),
        ),
        ("bomb.aud", &ww_bomb),
    ]);
    assert!(why.contains("invalid or unsupported AUD"), "{why}");

    // Valid mono IMA WAV (~4.35 MiB raw, <= 8 MiB) whose decoded 16-bit PCM is
    // ~17.3 MiB (> 16 MiB clip cap): rejected for sounds/speech or shared
    // music+sounds, but accepted for streamed music-only tracks.
    let block_align: usize = 512;
    let block_frames: usize = (block_align - 4) * 2 + 1; // 1017 frames/block
    let num_blocks: usize = 8_500;
    let total_frames = (block_frames * num_blocks) as u32;
    let data_len = (block_align * num_blocks) as u32;
    assert!((data_len as usize) < mod_audio::MAX_FILE_BYTES);
    assert!((total_frames as usize) * 2 > mod_audio::MAX_DECODED_CLIP_BYTES);
    let mut big_ima = Vec::with_capacity(60 + data_len as usize);
    let riff_size = 4 + (8 + 20) + (8 + 4) + (8 + data_len);
    big_ima.extend_from_slice(b"RIFF");
    big_ima.extend_from_slice(&riff_size.to_le_bytes());
    big_ima.extend_from_slice(b"WAVE");
    big_ima.extend_from_slice(b"fmt ");
    big_ima.extend_from_slice(&20u32.to_le_bytes());
    big_ima.extend_from_slice(&0x11u16.to_le_bytes()); // IMA ADPCM
    big_ima.extend_from_slice(&1u16.to_le_bytes()); // mono
    big_ima.extend_from_slice(&22050u32.to_le_bytes());
    big_ima.extend_from_slice(&11100u32.to_le_bytes()); // avg bytes/sec
    big_ima.extend_from_slice(&(block_align as u16).to_le_bytes());
    big_ima.extend_from_slice(&4u16.to_le_bytes()); // bits/sample
    big_ima.extend_from_slice(&2u16.to_le_bytes()); // cbSize
    big_ima.extend_from_slice(&(block_frames as u16).to_le_bytes());
    big_ima.extend_from_slice(b"fact");
    big_ima.extend_from_slice(&4u32.to_le_bytes());
    big_ima.extend_from_slice(&total_frames.to_le_bytes());
    big_ima.extend_from_slice(b"data");
    big_ima.extend_from_slice(&data_len.to_le_bytes());
    big_ima.resize(big_ima.len() + data_len as usize, 0);
    assert_eq!(
        WavInfo::parse(&big_ima).unwrap().frames(big_ima.len()),
        u64::from(total_frames)
    );

    // Rejected as SFX clip.
    let why_sfx = error(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        (
            "audio.json",
            json!({"schema": 1, "sounds": {"Big": {"files": ["big.wav"]}}})
                .to_string()
                .as_bytes(),
        ),
        ("big.wav", &big_ima),
    ]);
    assert!(why_sfx.contains("invalid or unsupported WAV"), "{why_sfx}");

    // Rejected when shared by both music and sounds.
    let why_shared = error(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        (
            "audio.json",
            json!({
                "schema": 1,
                "sounds": {"Big": {"files": ["big.wav"]}},
                "music": [{"id": "THEME_BIG", "file": "big.wav"}]
            })
            .to_string()
            .as_bytes(),
        ),
        ("big.wav", &big_ima),
    ]);
    assert!(
        why_shared.contains("invalid or unsupported WAV"),
        "{why_shared}"
    );

    // Accepted when streamed as music only.
    let music_pkg = ModPackage::parse(&zip(&[
        ("mod.json", mod_json.to_string().as_bytes()),
        (
            "audio.json",
            json!({"schema": 1, "music": [{"id": "THEME_BIG", "file": "big.wav"}]})
                .to_string()
                .as_bytes(),
        ),
        ("big.wav", &big_ima),
    ]))
    .expect("streamed IMA WAV music > 16 MiB PCM remains valid under 8 MiB raw cap");
    assert_eq!(music_pkg.audio.as_ref().unwrap().music.len(), 1);

    // Clean manifest JSON error classification: never echoes untrusted JSON
    // fragments or duplicates serde's `at line X column Y`.
    let tiny_wav = Pcm::synthetic_tone(11025, 1, 200, 40, 5000, 3).to_wav();
    for raw in [
        r#"{"schema":"untrusted_secret_token","sounds":{"A":{"files":["s.wav"]}}}"#,
        r#"{"schema":1,"sounds":"untrusted_secret_token"}"#,
        r#"{"schema":1,"sounds":{"A":{"files":["s.wav"]}}} untrusted_secret_token"#,
    ] {
        let why = error(&[
            ("mod.json", mod_json.to_string().as_bytes()),
            ("audio.json", raw.as_bytes()),
            ("s.wav", &tiny_wav),
        ]);
        assert!(why.contains("Audio: line "), "{why}");
        assert!(
            !why.contains("untrusted_secret_token"),
            "must not echo untrusted JSON: {why}"
        );
        assert!(
            !why.contains("at line "),
            "must not duplicate serde line/column: {why}"
        );
    }
}

#[test]
fn mod_library_enforces_cross_mod_32_mib_audio_budget() {
    use glasnost_fmt::pcm::Pcm;

    // 6 MiB plain 16-bit PCM WAV (3M silent samples -> compresses to a few KiB in ZIP).
    let wav_6m = Pcm {
        sample_rate: 22050,
        channels: 1,
        samples: vec![0; 3 * 1024 * 1024],
    }
    .to_wav();
    assert!(wav_6m.len() > 6 * 1024 * 1024);
    assert!(wav_6m.len() < mod_audio::MAX_FILE_BYTES);

    let make_zip = |name: &str, prefix: &str| {
        let f0 = format!("{prefix}0.wav");
        let f1 = format!("{prefix}1.wav");
        let f2 = format!("{prefix}2.wav");
        let mod_json = json!({"schema": 1, "name": name, "audio": "audio.json"});
        let audio_json = json!({
            "schema": 1,
            "sounds": {
                "S0": {"files": [f0]},
                "S1": {"files": [f1]},
                "S2": {"files": [f2]}
            }
        });
        zip(&[
            ("mod.json", mod_json.to_string().as_bytes()),
            ("audio.json", audio_json.to_string().as_bytes()),
            (&format!("{prefix}0.wav"), &wav_6m),
            (&format!("{prefix}1.wav"), &wav_6m),
            (&format!("{prefix}2.wav"), &wav_6m),
        ])
    };

    // Each mod carries ~18 MiB of unique audio (valid standalone); combined
    // ~36 MiB exceeds the 32 MiB cross-mod audio budget while staying under the
    // 64 MiB combined ZIP expansion cap.
    let zip_a = make_zip("AudioHeavyA", "a");
    let zip_b = make_zip("AudioHeavyB", "b");
    let pkg_a = Arc::new(ModPackage::parse(&zip_a).unwrap());
    let pkg_b = Arc::new(ModPackage::parse(&zip_b).unwrap());
    assert!(pkg_a.unique_audio_bytes() > 18 * 1024 * 1024);
    assert!(pkg_b.unique_audio_bytes() > 18 * 1024 * 1024);

    // Both audio packs can live in the local library so profiles can switch
    // between them, while enabling both at once fails ModSet::compose against
    // the 32 MiB active audio cap.
    let mut lib = ModLibrary::single(pkg_a);
    lib.add(pkg_b).unwrap();
    let err_resolve = lib.resolve().err().unwrap();
    assert!(err_resolve.contains("32 MiB"), "{err_resolve}");
    lib.entries[1].enabled = false;
    assert!(lib.resolve().is_ok());

    // Verified room import rejects the second package up front against 32 MiB.
    let mut room = ModLibrary::default();
    let info_a = ModInfo {
        name: "AudioHeavyA".into(),
        zip: FileInfo::of(&zip_a),
        scripts: Scripts::default(),
    };
    let info_b = ModInfo {
        name: "AudioHeavyB".into(),
        zip: FileInfo::of(&zip_b),
        scripts: Scripts::default(),
    };
    pollster::block_on(room.import(
        bytes::Bytes::from(zip_a),
        Some(&info_a),
        &mut Work::default(),
    ))
    .unwrap();
    let err_import = pollster::block_on(room.import(
        bytes::Bytes::from(zip_b),
        Some(&info_b),
        &mut Work::default(),
    ))
    .unwrap_err();
    assert!(err_import.contains("32 MiB"), "{err_import}");
    assert_eq!(room.entries.len(), 1);
}

#[test]
fn named_ais_parse_validate_reject_duplicates_layer_and_cap_at_sixteen() {
    // 1. Valid manifest with multiple named `ais` (and no legacy `ai`).
    let pkg = ModPackage::parse(&zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Strategists","ais":[
                {"name":"Rusher","file":"rusher.lua"},
                {"name":"Turtle","file":"turtle.lua"}
            ]}"#,
        ),
        ("rusher.lua", b"memory.style = 'rush'"),
        ("turtle.lua", b"memory.style = 'turtle'"),
    ]))
    .unwrap();
    assert!(pkg.programs.ai.is_none());
    assert_eq!(pkg.programs.ais.len(), 2);
    assert_eq!(pkg.programs.ais[0].name, "Rusher");
    assert_eq!(pkg.programs.ais[1].name, "Turtle");
    assert!(pkg.contents().ai);
    assert!(pkg.info().scripts.ai);

    // Verified offer matches `scripts.ai = true` and rejects `scripts.ai = false`.
    let info = pkg.info();
    let mut bad_info = info.clone();
    bad_info.scripts.ai = false;
    let mut lib = ModLibrary::default();
    assert!(
        pollster::block_on(lib.import(pkg.archive.clone(), Some(&bad_info), &mut Work::default()))
            .is_err()
    );
    pollster::block_on(lib.import(pkg.archive.clone(), Some(&info), &mut Work::default())).unwrap();

    // 2. Empty `ais` alone is rejected by manifest emptiness check.
    let why = error(&[("mod.json", br#"{"schema":1,"name":"Empty","ais":[]}"#)]);
    assert!(why.contains("declare"), "{why}");

    // 3. Duplicate case-folded AI names inside one manifest are rejected.
    let why = error(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"DupName","ais":[
                {"name":"Rusher","file":"a.lua"},
                {"name":"rusher","file":"b.lua"}
            ]}"#,
        ),
        ("a.lua", b"return"),
        ("b.lua", b"return"),
    ]);
    assert!(why.contains("Duplicate ai name"), "{why}");

    // 4. Duplicate file use: same file in `ai` and `ais`, within `ais`, or in `ais` and `scripts`.
    for (manifest, files) in [
        (
            br#"{"schema":1,"name":"OverlapAi","ai":"bot.lua","ais":[{"name":"A","file":"BOT.LUA"}]}"#.as_slice(),
            vec![("bot.lua", b"return".as_slice())],
        ),
        (
            br#"{"schema":1,"name":"OverlapAis","ais":[{"name":"A","file":"a.lua"},{"name":"B","file":"a.lua"}]}"#.as_slice(),
            vec![("a.lua", b"return".as_slice())],
        ),
        (
            br#"{"schema":1,"name":"OverlapScript","ais":[{"name":"A","file":"a.lua"}],"scripts":[{"file":"a.lua","every":1}]}"#.as_slice(),
            vec![("a.lua", b"return".as_slice())],
        ),
    ] {
        let mut entries = vec![("mod.json", manifest)];
        entries.extend(files);
        let why = error(&entries);
        assert!(why.contains("Missing or already used"), "{why}");
    }

    // 5. Invalid Lua syntax in a named AI is rejected.
    let why = error(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Broken","ais":[{"name":"Bad","file":"bad.lua"}]}"#,
        ),
        ("bad.lua", b"if then"),
    ]);
    assert!(why.contains("AI Bad:"), "{why}");

    // 6. Multi-mod layering: distinct names coexist; same case-folded name overrides earlier.
    let mod_a = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Mod A","ai":"legacy.lua","ais":[
                    {"name":"Rusher","file":"r1.lua"},
                    {"name":"Boomer","file":"b1.lua"}
                ]}"#,
            ),
            ("legacy.lua", b"memory.v = 0"),
            ("r1.lua", b"memory.v = 1"),
            ("b1.lua", b"memory.v = 2"),
        ]))
        .unwrap(),
    );
    let mod_b = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Mod B","ais":[
                    {"name":"rusher","file":"r2.lua"},
                    {"name":"Turtle","file":"t2.lua"}
                ]}"#,
            ),
            ("r2.lua", b"memory.v = 10"),
            ("t2.lua", b"memory.v = 20"),
        ]))
        .unwrap(),
    );
    let mut lib = ModLibrary::single(mod_a);
    lib.add(mod_b).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    assert!(set.ai.is_some());
    assert_eq!(set.ai_names(), vec!["Boomer", "rusher", "Turtle"]);
    assert!(
        set.overrides
            .iter()
            .any(|o| o.contains("Mod B replaces AI rusher")),
        "{:?}",
        set.overrides
    );
    assert_eq!(
        set.ais[1].program.digest(),
        glasnost_ai::lua::Program::compile("memory.v = 10")
            .unwrap()
            .digest()
    );

    // 7. 16-AI cap: 17 in a single mod rejected; 16 across two mods accepted; 17 across two mods rejected.
    let make_many = |mod_name: &str, prefix: &str, count: usize| {
        let mut entries = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for i in 0..count {
            let file = format!("{prefix}{i}.lua");
            entries.push(json!({"name": format!("{prefix}{i}"), "file": file}));
            files.push((file, format!("memory.i = {i}").into_bytes()));
        }
        let manifest = json!({"schema": 1, "name": mod_name, "ais": entries}).to_string();
        let mut zip_entries: Vec<(&str, &[u8])> = vec![("mod.json", manifest.as_bytes())];
        for (f, b) in &files {
            zip_entries.push((f.as_str(), b.as_slice()));
        }
        zip(&zip_entries)
    };
    let why = ModPackage::parse(&make_many("TooMany", "Bot", 17)).unwrap_err();
    assert!(why.contains("16 ais"), "{why}");

    let eight_a = Arc::new(ModPackage::parse(&make_many("PackA", "Alpha", 8)).unwrap());
    let eight_b = Arc::new(ModPackage::parse(&make_many("PackB", "Beta", 8)).unwrap());
    let nine_c = Arc::new(ModPackage::parse(&make_many("PackC", "Gamma", 9)).unwrap());
    let mut lib16 = ModLibrary::single(eight_a.clone());
    lib16.add(eight_b).unwrap();
    let set16 = lib16.resolve().unwrap().unwrap();
    assert_eq!(set16.ais.len(), 16);

    let mut lib17 = ModLibrary::single(eight_a);
    lib17.add(nine_c).unwrap();
    let why = lib17.resolve().expect_err("17 AIs must be rejected");
    assert!(why.contains("above 16 AIs"), "{why}");
}

#[test]
fn richer_map_layouts_validate_objects_tags_caps_and_elevated_starts() {
    let check = |m: &MapText| layout::Budget::default().map("Rich", m.text().into_bytes());
    let with_extra = |extra: &str| {
        let mut m = tiny();
        m.ini.push_str(extra);
        m
    };

    // Valid [Terrain], [Structures], [Units], [Infantry] (both minimal and full forms).
    let full = with_extra(
        "[Terrain]\n\
         11011=TREE01\n\
         12012=ROCK-2\n\
         [Structures]\n\
         0=Neutral,CVPUMP,256,11,11,64,None,0,0,1,0,0,None,None,None,0,0\n\
         1=Neutral,CVINFI,128,12,11,0\n\
         2=Neutral,CVWORX,256,13,11,128,\n\
         [Units]\n\
         0=Neutral,CVCAR,256,11,12,64,Sleep,None,0,-1,0,-1,0,0\n\
         1=Neutral,CVLORRY,200,12,12,0,Area Guard\n\
         2=Neutral,CVCAR,256,13,12,192,Guard,\n\
         [Infantry]\n\
         0=Neutral,CVMAN,256,11,13,2,Sleep,64,None,0,-1,0,0,0\n\
         1=Neutral,CVWOMAN,128,12,13,0,Guard,32\n\
         2=Neutral,CVWORK,256,13,13,4,Hunt,255,\n",
    );
    if let Err(e) = check(&full) {
        panic!("valid rich layout failed: {e}");
    }

    // Reject trigger/tag smuggling, empty-field collapse tricks, bad values, and out-of-bounds cells.
    for (label, extra) in [
        ("terrain <none>", "[Terrain]\n11011=<none>\n"),
        ("terrain none", "[Terrain]\n11011=None\n"),
        ("terrain oob", "[Terrain]\n1001=TREE01\n"),
        ("terrain bad key", "[Terrain]\n011011=TREE01\n"),
        (
            "terrain long type",
            "[Terrain]\n11011=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n",
        ),
        (
            "structure tag",
            "[Structures]\n0=Neutral,CVPUMP,256,11,11,64,MYTAG\n",
        ),
        (
            "structure collapsed tag",
            "[Structures]\n0=Neutral,CVPUMP,256,11,11,64,,0,0,1\n",
        ),
        (
            "structure oob",
            "[Structures]\n0=Neutral,CVPUMP,256,1,1,64\n",
        ),
        (
            "structure health 0",
            "[Structures]\n0=Neutral,CVPUMP,0,11,11,64\n",
        ),
        (
            "structure health 257",
            "[Structures]\n0=Neutral,CVPUMP,257,11,11,64\n",
        ),
        (
            "structure facing 256",
            "[Structures]\n0=Neutral,CVPUMP,256,11,11,256\n",
        ),
        (
            "structure bad bool",
            "[Structures]\n0=Neutral,CVPUMP,256,11,11,64,None,2\n",
        ),
        (
            "structure upgrades 4",
            "[Structures]\n0=Neutral,CVPUMP,256,11,11,64,None,0,0,1,4\n",
        ),
        (
            "unit tag",
            "[Units]\n0=Neutral,CVCAR,256,11,12,64,Guard,TAG1\n",
        ),
        (
            "unit collapsed tag",
            "[Units]\n0=Neutral,CVCAR,256,11,12,64,Guard,,0\n",
        ),
        (
            "unit bad behaviour",
            "[Units]\n0=Neutral,CVCAR,256,11,12,64,Dance\n",
        ),
        (
            "unit bad bridge",
            "[Units]\n0=Neutral,CVCAR,256,11,12,64,Guard,None,0,-1,2\n",
        ),
        ("unit oob", "[Units]\n0=Neutral,CVCAR,256,0,0,64,Guard\n"),
        (
            "infantry tag",
            "[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Sleep,64,EVIL\n",
        ),
        (
            "infantry collapsed tag",
            "[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Sleep,64,,0\n",
        ),
        (
            "infantry subcell 5",
            "[Infantry]\n0=Neutral,CVMAN,256,11,13,5,Sleep,64\n",
        ),
        (
            "infantry bad behaviour",
            "[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Bogus,64\n",
        ),
        (
            "infantry bad bridge",
            "[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Sleep,64,None,0,-1,9\n",
        ),
        (
            "infantry oob",
            "[Infantry]\n0=Neutral,CVMAN,256,0,0,2,Sleep,64\n",
        ),
    ] {
        assert!(check(&with_extra(extra)).is_err(), "{label} should fail");
    }

    // Reject object entries longer than 127 chars.
    let pad = "A".repeat(120);
    for (label, extra) in [
        (
            "structure > 127 chars",
            format!("[Structures]\n0=Neutral,CVPUMP,256,11,11,64,None,0,0,1,0,0,{pad}\n"),
        ),
        (
            "unit > 127 chars",
            format!("[Units]\n0=Neutral,CVCAR,256,11,12,64,Guard,None,{pad}\n"),
        ),
        (
            "infantry > 127 chars",
            format!("[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Sleep,64,None,{pad}\n"),
        ),
    ] {
        assert!(check(&with_extra(&extra)).is_err(), "{label} should fail");
    }

    // Object sections require NewINIFormat >= 4.
    for section in [
        "[Terrain]\n11011=TREE01\n",
        "[Structures]\n0=Neutral,CVPUMP,256,11,11,64\n",
        "[Units]\n0=Neutral,CVCAR,256,11,12,64,Guard\n",
        "[Infantry]\n0=Neutral,CVMAN,256,11,13,2,Sleep,64\n",
    ] {
        let mut legacy = with_extra(section);
        legacy.ini = legacy.ini.replacen("NewINIFormat=4", "NewINIFormat=2", 1);
        assert!(
            check(&legacy).is_err(),
            "{section} should need NewINIFormat=4"
        );
    }

    // Cap enforcement for [Structures], [Units], [Infantry] (256) and [Terrain] (1024).
    let mut s256 = String::from("[Structures]\n");
    for i in 0..256 {
        s256.push_str(&format!("{i}=Neutral,CVPUMP,256,11,11,64,None\n"));
    }
    assert!(check(&with_extra(&s256)).is_ok());
    s256.push_str("256=Neutral,CVPUMP,256,11,11,64,None\n");
    assert!(check(&with_extra(&s256)).is_err());

    let mut u256 = String::from("[Units]\n");
    for i in 0..256 {
        u256.push_str(&format!("{i}=Neutral,CVCAR,256,11,12,64,Guard,None\n"));
    }
    assert!(check(&with_extra(&u256)).is_ok());
    u256.push_str("256=Neutral,CVCAR,256,11,12,64,Guard,None\n");
    assert!(check(&with_extra(&u256)).is_err());

    let mut inf256 = String::from("[Infantry]\n");
    for i in 0..256 {
        inf256.push_str(&format!("{i}=Neutral,CVMAN,256,11,13,0,Guard,64,None\n"));
    }
    assert!(check(&with_extra(&inf256)).is_ok());
    inf256.push_str("256=Neutral,CVMAN,256,11,13,0,Guard,64,None\n");
    assert!(check(&with_extra(&inf256)).is_err());

    // Terrain cap: 1024 legal cells on a 32x32 map ok, 1025 rejected.
    let fp32 = Footprint::new(32, 32, [0, 0, 32, 32]);
    let cells32 = fp32.visiting_order(false);
    let recs32: Vec<Record> = cells32
        .iter()
        .map(|p| Record {
            x: p.x as u16,
            y: p.y as u16,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        })
        .collect();
    let mut base32 = MapText {
        ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,32,32\nLocalSize=0,0,32,32\nTheater=TEMPERATE\n[Waypoints]\n0=20020\n1=40040\n".into(),
        terrain: Some(record_bytes(&recs32)),
        ..Default::default()
    };
    let mut t_ini = String::from("[Terrain]\n");
    for c in cells32.iter().take(1024) {
        t_ini.push_str(&format!("{}=TREE01\n", c.x + 1000 * c.y));
    }
    base32.ini.push_str(&t_ini);
    assert!(check(&base32).is_ok());
    let extra_cell = cells32[1024];
    base32
        .ini
        .push_str(&format!("{}=TREE01\n", extra_cell.x + 1000 * extra_cell.y));
    assert!(check(&base32).is_err());

    // Elevation-aware start waypoint validation:
    // On 12x12 with LocalSize=1,1,10,8: cell (17,16) is legal, unusable at level 0, usable at level 2.
    let mut elevated = tiny();
    elevated.ini = elevated
        .ini
        .replacen("LocalSize=0,0,12,12", "LocalSize=1,1,10,8", 1)
        .replacen("1=14015", "1=16017", 1);
    assert!(check(&elevated).is_err(), "unusable at level 0 must fail");
    {
        let start = elevated
            .terrain
            .as_mut()
            .unwrap()
            .as_chunks_mut::<ISO_TILE_LEN>()
            .0
            .iter_mut()
            .find(|r| r[..4] == [17, 0, 16, 0])
            .unwrap();
        start[9] = 2;
    }
    if let Err(e) = check(&elevated) {
        panic!("legal start usable at elevation 2 must pass: {e}");
    }
    // Out-of-range elevation (15 or negative -1 == 255) rejected.
    for bad_level in [15u8, 255u8] {
        let mut bad = elevated.clone();
        bad.terrain.as_mut().unwrap()[9] = bad_level;
        assert!(check(&bad).is_err(), "level {bad_level} should fail");
    }
}

#[test]
fn client_only_vfx_tileset_isolation_partition_and_trial_layering() {
    let vfx_json = json!({
        "schema": 1,
        "beams": {"ray": {"duration_ms": 150, "color": [255, 100, 0, 255]}},
        "hooks": [{"on": "weapon", "target": "LASER", "beams": ["ray"]}]
    })
    .to_string();
    let tilesets_json = json!({
        "schema": 1,
        "biomes": [{"id": "ash", "name": "Ash", "auto_apply_theaters": ["temperate"]}]
    })
    .to_string();

    // Gameplay fields cannot be combined with client_only, vfx, or tilesets.
    for bad_manifest in [
        json!({"schema": 1, "name": "Bad1", "client_only": true, "rules": ["r.jsonc"]}),
        json!({"schema": 1, "name": "Bad2", "vfx": "vfx.json", "rules": ["r.jsonc"]}),
        json!({"schema": 1, "name": "Bad3", "tilesets": "tilesets.json", "ai": "a.lua"}),
        json!({"schema": 1, "name": "Bad4", "client_only": null, "rules": ["r.jsonc"]}),
    ] {
        let err = error(&[
            ("mod.json", bad_manifest.to_string().as_bytes()),
            ("r.jsonc", RULE),
            ("a.lua", SIMPLE),
            ("vfx.json", vfx_json.as_bytes()),
            ("tilesets.json", tilesets_json.as_bytes()),
        ]);
        assert!(!err.is_empty());
    }

    // VFX-only and tileset-only packages succeed, are marked local cosmetic only, and set the Art badge.
    let vfx_bytes = zip(&[
        (
            "mod.json",
            json!({"schema": 1, "name": "Cosmetic VFX", "id": "cos-vfx", "vfx": "vfx.json"})
                .to_string()
                .as_bytes(),
        ),
        ("vfx.json", vfx_json.as_bytes()),
    ]);
    let vfx_pkg = Arc::new(ModPackage::parse(&vfx_bytes).unwrap());
    assert!(vfx_pkg.is_local_cosmetic_only());
    assert!(!vfx_pkg.is_shared_eligible());
    assert!(vfx_pkg.contents().art);

    let tiles_bytes = zip(&[
        (
            "mod.json",
            json!({
                "schema": 1,
                "name": "Cosmetic Tiles",
                "id": "cos-tiles",
                "tilesets": "tilesets.json"
            })
            .to_string()
            .as_bytes(),
        ),
        ("tilesets.json", tilesets_json.as_bytes()),
    ]);
    let tiles_pkg = Arc::new(ModPackage::parse(&tiles_bytes).unwrap());
    assert!(tiles_pkg.is_local_cosmetic_only());
    assert!(tiles_pkg.contents().art);

    // Verified room import MUST reject client-only cosmetic packages with the exact mismatch message.
    let forged_info = vfx_pkg.info();
    let mut recv_lib = ModLibrary::default();
    let recv_err = pollster::block_on(Box::pin(recv_lib.import(
        Bytes::from(vfx_bytes.clone()),
        Some(&forged_info),
        &mut Work::default(),
    )))
    .unwrap_err();
    assert_eq!(recv_err, "The received mod does not match its description.");

    // all_local_cosmetic_only checks ALL rows including disabled entries.
    let mut cos_lib = ModLibrary::default();
    cos_lib.add(vfx_pkg.clone()).unwrap();
    cos_lib.add(tiles_pkg.clone()).unwrap();
    assert!(cos_lib.all_local_cosmetic_only());
    let shared_bytes = zip(&[
        (
            "mod.json",
            json!({"schema": 1, "name": "Shared Base", "id": "base", "rules": ["r.jsonc"]})
                .to_string()
                .as_bytes(),
        ),
        ("r.jsonc", RULE),
    ]);
    let shared_pkg = Arc::new(ModPackage::parse(&shared_bytes).unwrap());
    assert!(shared_pkg.is_shared_eligible());
    cos_lib.add(shared_pkg.clone()).unwrap();
    cos_lib.entries.last_mut().unwrap().enabled = false;
    assert!(!cos_lib.all_local_cosmetic_only());

    // Partition-first dependency rules:
    // - Shared requiring a local cosmetic is rejected.
    let bad_req_bytes = zip(&[
        (
            "mod.json",
            json!({
                "schema": 1,
                "name": "Bad Req",
                "requires": ["cos-vfx"],
                "rules": ["r.jsonc"]
            })
            .to_string()
            .as_bytes(),
        ),
        ("r.jsonc", RULE),
    ]);
    let mut bad_req_lib = ModLibrary::default();
    bad_req_lib.add(vfx_pkg.clone()).unwrap();
    bad_req_lib
        .add(Arc::new(ModPackage::parse(&bad_req_bytes).unwrap()))
        .unwrap();
    assert!(
        bad_req_lib
            .resolve()
            .unwrap_err()
            .contains("client-only cosmetic")
    );

    // - Optional shared load_after targeting a local cosmetic is ignored and never reorders shared mods.
    let shared_a = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "Shared A",
                    "id": "shared-a",
                    "load_after": ["cos-vfx"],
                    "rules": ["r.jsonc"]
                })
                .to_string()
                .as_bytes(),
            ),
            ("r.jsonc", RULE),
        ]))
        .unwrap(),
    );
    let mut part_lib = ModLibrary::default();
    part_lib.add(vfx_pkg.clone()).unwrap();
    part_lib.add(shared_a.clone()).unwrap();
    assert!(part_lib.resolve().unwrap().is_some());
    assert!(part_lib.sort_by_dependencies().unwrap());
    assert_eq!(part_lib.entries[0].package.name(), "Shared A");
    assert_eq!(part_lib.entries[1].package.name(), "Cosmetic VFX");
    let full_set = part_lib.resolve().unwrap().unwrap();
    let shared_only = full_set.compose_shared().unwrap().unwrap();
    assert_eq!(shared_only.packages.len(), 1);
    assert_eq!(shared_only.packages[0].name(), "Shared A");

    // Incremental trial-charging rolls back ONLY overflowing optional cosmetics (MAX_MODS = 8)
    // and wrong-target / missing-requires candidates while keeping the required match intact.
    let mut eight_lib = ModLibrary::default();
    for i in 0..8 {
        let bytes = zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": format!("Shared {i}"),
                    "id": format!("shared-{i}"),
                    "rules": ["r.jsonc"]
                })
                .to_string()
                .as_bytes(),
            ),
            ("r.jsonc", RULE),
        ]);
        eight_lib
            .add(Arc::new(ModPackage::parse(&bytes).unwrap()))
            .unwrap();
    }
    let eight_set = eight_lib.resolve().unwrap().unwrap();
    let (pres, warns) = layer_presentation_content(
        Some(&eight_set),
        std::slice::from_ref(&vfx_pkg),
        Pack::Free,
        crate::settings::VfxQuality::High,
        false,
    );
    assert!(pres.vfx.is_none());
    assert_eq!(warns.len(), 1);
    assert!(warns[0].contains("active mod limit"), "{}", warns[0]);

    // Wrong target_game rolls back candidate A and cascade-skips dependent cosmetic B.
    let yr_cos = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "YR Cosmetic",
                    "id": "yr-cos",
                    "target_game": "yr",
                    "vfx": "vfx.json"
                })
                .to_string()
                .as_bytes(),
            ),
            ("vfx.json", vfx_json.as_bytes()),
        ]))
        .unwrap(),
    );
    let dep_cos = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "Dep Cosmetic",
                    "id": "dep-cos",
                    "requires": ["yr-cos"],
                    "tilesets": "tilesets.json"
                })
                .to_string()
                .as_bytes(),
            ),
            ("tilesets.json", tilesets_json.as_bytes()),
        ]))
        .unwrap(),
    );
    let (pres2, warns2) = layer_presentation_content(
        Some(&shared_only),
        &[yr_cos, dep_cos, tiles_pkg.clone()],
        Pack::Free,
        crate::settings::VfxQuality::Medium,
        false,
    );
    assert!(pres2.vfx.is_none());
    assert!(pres2.tilesets.is_some());
    assert_eq!(warns2.len(), 2);
    assert!(warns2[0].contains("Yuri's Revenge"), "{}", warns2[0]);
    assert!(warns2[1].contains("requires 'yr-cos'"), "{}", warns2[1]);
}

mod split_declarations {
    use std::fs;

    use super::{AI, SIMPLE, archive, json, pack_split::pack_split_cosmetics};

    // Always include a valid discovery candidate. Silently ignoring an invalid
    // declaration would otherwise appear to have packed a working sidecar.
    fn source() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join("AI")).unwrap();
        fs::write(root.join("mod.json"), AI).unwrap();
        fs::write(root.join("AI/first.lua"), SIMPLE).unwrap();
        fs::create_dir(root.join("visuals")).unwrap();
        fs::write(
            root.join("visuals/vfx.json"),
            br#"{"schema":1,"beams":{"ray":{"duration_ms":150,"color":[255,100,0,255]}}}"#,
        )
        .unwrap();
        tmp
    }

    fn rejected(tmp: &tempfile::TempDir, name: &str, reason: &str) {
        let root = tmp.path();
        let out = root.join("base.zip");
        let error = pack_split_cosmetics(root, &out).unwrap_err();
        assert!(error.contains(&format!("visuals/{name}")), "{error}");
        assert!(error.contains(reason), "{error}");
        assert!(!out.exists());
        assert!(!root.join("base-visuals.zip").exists());
    }

    #[test]
    fn only_a_missing_manifest_enables_discovery() {
        let tmp = source();
        let root = tmp.path();
        let auto = pack_split_cosmetics(root, &root.join("auto.zip")).unwrap();
        assert_eq!(auto["visuals"]["files"], json!(["mod.json", "vfx.json"]));
        fs::copy(root.join("visuals/vfx.json"), root.join("visuals/ray.json")).unwrap();
        fs::write(root.join("visuals/Manifest.JSON"), br#"{"vfx":"ray.json"}"#).unwrap();
        let explicit = pack_split_cosmetics(root, &root.join("explicit.zip")).unwrap();
        assert_eq!(
            explicit["visuals"]["files"],
            json!(["mod.json", "ray.json"])
        );
    }

    #[test]
    fn conflicting_manifest_names_prevent_both_outputs() {
        let tmp = source();
        let dir = tmp.path().join("visuals");
        fs::write(dir.join("manifest.json"), "{}").unwrap();
        if dir.join("Manifest.JSON").exists() {
            return; // A case-insensitive filesystem cannot represent this pair.
        }
        fs::write(dir.join("Manifest.JSON"), "{}").unwrap();
        rejected(&tmp, "manifest.json", "Ambiguous");
    }

    #[cfg(unix)]
    #[test]
    fn linked_manifest_prevents_both_outputs() {
        let tmp = source();
        std::os::unix::fs::symlink("missing.json", tmp.path().join("visuals/manifest.json"))
            .unwrap();
        rejected(&tmp, "manifest.json", "regular");
    }

    #[test]
    fn non_regular_declarations_prevent_both_outputs() {
        for name in ["manifest.json", "tilesets.json", "glasnost-art/pack.json"] {
            let tmp = source();
            fs::create_dir_all(tmp.path().join("visuals").join(name)).unwrap();
            rejected(&tmp, name, "regular");
        }
    }

    #[test]
    fn failed_manifest_read_prevents_both_outputs() {
        let tmp = source();
        fs::File::create(tmp.path().join("visuals/manifest.json"))
            .unwrap()
            .set_len(archive::MAX_MANIFEST + 1)
            .unwrap();
        rejected(&tmp, "manifest.json", "exceeds the remaining limit");
    }
}

#[test]
fn gameplay_v2_manifest_options_and_events_parse_and_validate() {
    let manifest = json!({
        "schema": 1,
        "name": "KingOfTheHill",
        "scripts": [{
            "file": "koth.lua",
            "events": [
                "start",
                "building_constructed",
                "building_sold",
                "building_captured",
                "building_damaged",
                "building_destroyed",
                "production_queued",
                "production_completed",
                "production_cancelled",
                "weapon_fired",
                "superweapon_launched",
                "house_defeated",
                "victory"
            ],
            "every": 15,
            "units": true,
            "buildings": true,
            "houses": true,
            "override_victory": true
        }]
    });
    let pkg = ModPackage::parse(&zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        ("koth.lua", b"memory.ready = true"),
    ]))
    .unwrap();
    assert_eq!(pkg.programs.scripts.len(), 1);
    assert!(pkg.programs.scripts[0].override_victory());
    assert!(pkg.is_shared_eligible());
    let mut local = manifest;
    local["client_only"] = json!(true);
    let why = error(&[
        ("mod.json", local.to_string().as_bytes()),
        ("koth.lua", b"memory.ready = true"),
    ]);
    assert!(why.contains("cannot be combined with gameplay"), "{why}");

    // Invalid types or unknown event names are rejected clearly.
    for bad_scripts in [
        json!([{"file":"k.lua","every":1,"buildings":1}]),
        json!([{"file":"k.lua","every":1,"houses":"yes"}]),
        json!([{"file":"k.lua","every":1,"override_victory":0}]),
        json!([{"file":"k.lua","every":1,"hud":1}]),
        json!([{"file":"k.lua","every":1,"hud":null}]),
        json!([{"file":"k.lua","events":["not_an_event"]}]),
        json!([{"file":"k.lua","events":["victory","victory"]}]),
    ] {
        let m = json!({"schema":1,"name":"Bad","scripts":bad_scripts});
        error(&[("mod.json", m.to_string().as_bytes()), ("k.lua", SIMPLE)]);
    }
}

#[test]
fn gameplay_hud_manifest_option_infers_v2_and_blocks_v1_and_client_only() {
    let manifest = json!({
        "schema": 1,
        "name": "HudTracker",
        "scripts": [{
            "file": "hud.lua",
            "events": ["start"],
            "hud": true
        }]
    });
    let pkg = ModPackage::parse(&zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        ("hud.lua", b"game.hud.clear()"),
    ]))
    .unwrap();
    assert_eq!(pkg.programs.scripts.len(), 1);
    assert!(pkg.programs.scripts[0].hud());
    assert_eq!(pkg.programs.scripts[0].api_version(), 2);
    assert!(pkg.is_shared_eligible());

    // Default (omitted) hud is false and preserves v1 profile.
    let plain = json!({
        "schema": 1,
        "name": "PlainV1",
        "scripts": [{
            "file": "plain.lua",
            "events": ["start"]
        }]
    });
    let plain_pkg = ModPackage::parse(&zip(&[
        ("mod.json", plain.to_string().as_bytes()),
        ("plain.lua", b"memory.n = 1"),
    ]))
    .unwrap();
    assert!(!plain_pkg.programs.scripts[0].hud());
    assert_eq!(plain_pkg.programs.scripts[0].api_version(), 1);

    // Explicit api_version: 1 with hud: true is rejected.
    let v1_hud = json!({
        "schema": 1,
        "name": "BadV1Hud",
        "scripts": [{
            "file": "hud.lua",
            "api_version": 1,
            "events": ["start"],
            "hud": true
        }]
    });
    let why = error(&[
        ("mod.json", v1_hud.to_string().as_bytes()),
        ("hud.lua", b"memory.n = 1"),
    ]);
    assert!(why.contains("api_version 1"), "{why}");

    // client_only: true with HUD scripts is rejected.
    let mut local = manifest;
    local["client_only"] = json!(true);
    let why = error(&[
        ("mod.json", local.to_string().as_bytes()),
        ("hud.lua", b"game.hud.clear()"),
    ]);
    assert!(why.contains("cannot be combined with gameplay"), "{why}");
}

mod campaigns;
pub(crate) mod libraries;
