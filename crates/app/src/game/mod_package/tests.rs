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
    assert_eq!(m.scripts.len(), 1);
    assert_eq!(
        m.summary,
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
    assert_eq!(m.generators[0].name, "Mod Two");
    assert_eq!(m.generators[1].source, "map.require_version(1)");
    assert!(m.ai.is_some() && m.art.is_some());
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
        json!({"model":"Other","file":"a.obj","kind":"building"}),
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
    assert_eq!(m.summary, "Gameplay Lua");
    assert_eq!(m.scripts.len(), 2);
    assert!(m.ai.is_none());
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
