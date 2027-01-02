//! Synthetic ZIPs and directories exercising the shared #629 authoring,
//! local library and verified room import paths.

use std::{fs, sync::Arc};

use glasnost_sim::mod_options::{Domain, MAX_CHOICES, MAX_OPTIONS, MAX_PER_MOD, Value};
use serde_json::{Value as Json, json};

use crate::game::{
    client::mod_check::Selection,
    mod_package::{ModInput, ModLibrary, ModPackage, Work, load_mod_set, pack, tests::zip},
};

fn examples() -> Json {
    json!([
        {"key":"waves","label":"Enable waves","description":"Send periodic waves","type":"bool","default":true},
        {"key":"tickets","label":"Tickets","type":"int","min":-10,"max":100,"step":5,"default":40},
        {"key":"weather","label":"Weather","type":"enum","choices":[{"id":"dry","label":"Dry"},{"id":"wet","label":"Rain"}],"default":"dry"}
    ])
}

fn flags(prefix: &str, count: usize) -> Json {
    Json::Array(
        (0..count)
            .map(|i| {
                json!({
                    "key":format!("{prefix}{i}"), "label":"Flag", "type":"bool", "default":false
                })
            })
            .collect(),
    )
}

fn parse(manifest: Json) -> Result<ModPackage, String> {
    ModPackage::parse(&zip(&[("mod.json", manifest.to_string().as_bytes())]))
}

fn package(name: &str, options: Json) -> Arc<ModPackage> {
    Arc::new(parse(json!({"schema":1,"name":name,"options":options})).unwrap())
}

fn rejects(options: Json) {
    // Include another valid payload so silently dropping options cannot pass.
    let bad = json!({"schema":1,"name":"Broken","options":options,"ai":"bot.lua"});
    let bytes = zip(&[
        ("mod.json", bad.to_string().as_bytes()),
        ("bot.lua", b"return"),
    ]);
    assert!(ModPackage::parse(&bytes).is_err(), "{bad}");
}

#[test]
fn published_schema_tracks_the_manifest_limits_and_option_only_payload() {
    let schema: Json = serde_json::from_str(include_str!(
        "../../../../../../data/schema/mod.schema.json"
    ))
    .unwrap();
    assert_eq!(schema["properties"]["options"]["maxItems"], MAX_PER_MOD);
    let option = &schema["$defs"]["option"];
    assert_eq!(option["properties"]["choices"]["maxItems"], MAX_CHOICES);
    assert_eq!(
        option["properties"]["type"]["enum"],
        json!(["bool", "int", "enum"])
    );
    assert!(schema["anyOf"].as_array().unwrap().iter().any(|branch| {
        branch["required"] == json!(["options"]) && branch["properties"]["options"]["minItems"] == 1
    }));
}

#[test]
fn options_belong_to_shared_gameplay_even_with_a_local_cosmetic_alias() {
    let owner = package("Wave Pack", examples());
    assert!(owner.has_gameplay() && owner.is_shared_eligible());
    for (field, value) in [
        ("client_only", json!(true)),
        ("vfx", json!("effects.json")),
        ("tilesets", json!("tiles.json")),
    ] {
        let why = parse(json!({"schema":1,"name":"Mixed","options":examples(),(field):value}))
            .unwrap_err();
        assert!(why.contains("cannot be combined with gameplay"), "{why}");
    }
    let local = ModPackage::parse(&zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Wave-Pack","client_only":true,"options":[],"vfx":"vfx.json"}"#,
        ),
        (
            "vfx.json",
            br#"{"schema":1,"beams":{"ray":{"duration_ms":150,"color":[255,100,0,255]}}}"#,
        ),
    ]))
    .unwrap();
    assert!(local.is_local_cosmetic_only());
    assert_eq!(owner.effective_id(), local.effective_id());
    let mut library = ModLibrary::single(owner);
    library.add(Arc::new(local)).unwrap();
    let mixed = library.resolve().unwrap().unwrap();
    assert_eq!(mixed.packages.len(), 2);
    let shared = mixed.compose_shared().unwrap().unwrap();
    assert_eq!(shared.packages.len(), 1);
    assert_eq!(mixed.option_defaults(), shared.option_defaults());
    assert!(shared.shares_option_owners(&mixed));
}

#[test]
fn option_only_zip_discloses_controls_and_reconstructs_from_verified_bytes() {
    let owner = package("Wave's End (II)", examples());
    assert_eq!(owner.contents().summary(None), "Options");
    assert_eq!(owner.info().scripts.gameplay, 0);
    assert_eq!(owner.effective_id(), "wave-s-end-ii");
    let mut room = ModLibrary::default();
    pollster::block_on(room.import(
        owner.archive.clone(),
        Some(&owner.info()),
        &mut Work::default(),
    ))
    .unwrap();
    let set = room.resolve().unwrap().unwrap();
    assert_eq!(set.options(), owner.options());
    let [waves, tickets, weather] = set.options() else {
        panic!("missing declarations")
    };
    assert_eq!(waves.constraint.key, "waves");
    assert_eq!(waves.description.as_deref(), Some("Send periodic waves"));
    assert_eq!(waves.default, Value::Bool(true));
    assert!(waves.choice_labels.is_empty());
    assert_eq!(
        tickets.constraint.domain,
        Domain::Int {
            min: -10,
            max: 100,
            step: 5
        }
    );
    assert_eq!(weather.choice_labels, ["Dry", "Rain"]);
    assert_eq!(
        weather.constraint.domain,
        Domain::Enum(vec!["dry".into(), "wet".into()])
    );
    let values = set.option_defaults();
    set.option_constraints().validate(&values).unwrap();
    let [first, second, third] = values.as_slice() else {
        panic!("missing defaults")
    };
    assert_eq!(first.mod_id, owner.effective_id());
    assert_eq!(first.key, "tickets");
    assert_eq!(first.value, Value::Int(40));
    assert_eq!(second.value, Value::Bool(true));
    assert_eq!(third.value, Value::Enum("dry".into()));
}

#[test]
fn options_require_payload_and_unambiguous_owner_only_when_nonempty() {
    assert!(parse(json!({"schema":1,"name":"Empty","options":[]})).is_err());
    rejects(json!(null));
    rejects(json!({}));
    assert!(parse(json!({"schema":1,"name":"...","options":examples()})).is_err());
    let named = parse(json!({"schema":1,"name":"...","id":"9.mods-v2_a","version":"Build+ABC","options":examples()})).unwrap();
    assert_eq!(named.version(), Some("Build+ABC"));
    assert!(
        named
            .options()
            .iter()
            .all(|o| o.constraint.mod_id == "9.mods-v2_a")
    );
    for field in ["client_only", "tilesets", "vfx", "raw_options"] {
        assert!(
            parse(json!({"schema":1,"name":"Visual","options":examples(),(field):true})).is_err()
        );
    }
    let mut library = ModLibrary::default();
    for name in ["Old Mod", "Old-Mod", "..."] {
        let manifest = json!({"schema":1,"name":name,"options":[],"ai":"bot.lua"});
        let bytes = zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("bot.lua", b"return"),
        ]);
        library
            .add(Arc::new(ModPackage::parse(&bytes).unwrap()))
            .unwrap();
    }
    let set = library.resolve().unwrap().unwrap();
    assert!(set.option_defaults().is_empty() && set.option_constraints().is_empty());
    assert!(!set.summary.contains("Options"));
    library.add(package("Old.Mod", examples())).unwrap();
    for _ in 0..2 {
        let why = library.resolve().unwrap_err();
        assert!(why.contains("old-mod") && why.contains("Old.Mod"), "{why}");
        library.entries.reverse();
    }
    library.entries[0].enabled = false;
    library.entries[1].enabled = false;
    assert_eq!(library.resolve().unwrap().unwrap().options().len(), 3);
}

#[test]
fn original_objects_reject_repeated_fields_bad_shapes_and_wrong_variants() {
    for raw in [
        r#""options":[],"options":[]"#,
        r#""options":[["x","X","bool",true]]"#,
        r#""options":[{"key":"x","key":"y","label":"X","type":"bool","default":true}]"#,
        r#""options":[{"key":"x","label":"X","type":"bool","type":"bool","default":true}]"#,
        r#""options":[{"key":"x","label":"X","type":"bool","default":true,"def\u0061ult":false}]"#,
        r#""options":[{"key":"x","label":"X","type":"int","min":0,"min":1,"max":3,"step":1,"default":2}]"#,
        r#""options":[{"key":"x","label":"X","type":"enum","choices":[{"id":"a","label":"A","label":"B"},{"id":"b","label":"B"}],"default":"a"}]"#,
    ] {
        let manifest = format!(r#"{{"schema":1,"name":"Repeat","ai":"bot.lua",{raw}}}"#);
        let bytes = zip(&[("mod.json", manifest.as_bytes()), ("bot.lua", b"return")]);
        assert!(ModPackage::parse(&bytes).is_err(), "{raw}");
    }
    for (i, fields) in [
        (0usize, vec!["key", "type", "label", "default"]),
        (1, vec!["min", "max", "step"]),
        (2, vec!["choices"]),
    ] {
        for field in fields {
            let mut item = examples()[i].clone();
            item[field] = Json::Null;
            rejects(json!([item]));
            item.as_object_mut().unwrap().remove(field);
            rejects(json!([item]));
        }
    }
    for (i, field, value) in [
        (0usize, "min", json!(0)),
        (0, "choices", Json::Null),
        (0, "default", json!(1)),
        (0, "type", json!("toggle")),
        (0, "description", Json::Null),
        (0, "other", json!(true)),
        (1, "choices", json!([])),
        (1, "default", json!("40")),
        (1, "max", json!(false)),
        (2, "step", json!(1)),
        (2, "default", json!("Dry")),
        (2, "default", json!(false)),
        (2, "choices", json!([])),
        (2, "choices", json!([{"id":"dry","label":"Dry"}])),
    ] {
        let mut item = examples()[i].clone();
        item[field] = value;
        rejects(json!([item]));
    }
    for bad in [
        json!(["wet", "Rain"]),
        json!({"id":"wet","label":"Rain","extra":0}),
        json!({"id":"dry","label":"Rain"}),
        json!({"id":"wet","label":"dRy"}),
        json!({"id":"wet","label":null}),
        json!({"id":"wet"}),
        json!({"label":"Rain"}),
        json!({"id":"wet","label":"Rain "}),
        json!({"id":"wet","label":"a".repeat(41)}),
    ] {
        let mut choice = examples()[2].clone();
        choice["choices"][1] = bad;
        rejects(json!([choice]));
    }
}

#[test]
fn preference_ownership_follows_local_archives_across_recomposition_only() {
    let local = ModLibrary::single(package("Weather", examples()));
    let set = local.resolve().unwrap().unwrap();
    let projected = local.resolve().unwrap().unwrap();
    assert!(projected.shares_option_owners(&set));
    let received = ModLibrary::single(package("Weather", examples()))
        .resolve()
        .unwrap()
        .unwrap();
    assert_eq!(received.option_defaults(), set.option_defaults());
    assert!(!received.shares_option_owners(&set));
}

#[test]
fn strict_integer_tokens_and_widened_lattice() {
    for token in [
        "0.0",
        "0e0",
        "-0E+1",
        "2147483648",
        "-2147483649",
        "999999999999999999999999",
    ] {
        let manifest = format!(
            r#"{{"schema":1,"name":"Numeric","options":[{{"key":"n","label":"N","min":-1,"max":1,"step":1,"default":{token},"type":"int"}}]}}"#
        );
        let why = ModPackage::parse(&zip(&[("mod.json", manifest.as_bytes())])).unwrap_err();
        assert!(
            why.contains("Numeric") && why.contains("#1 'n'") && why.contains("default"),
            "{why}"
        );
    }
    let range = |min: i32, max: i32, step: i32, default: i32| {
        json!([{
            "key":"n","label":"N","type":"int","min":min,"max":max,"step":step,"default":default
        }])
    };
    for args in [
        range(0, 0, 1, 0),
        range(1, 0, 1, 0),
        range(0, 4, 0, 0),
        range(0, 4, -1, 0),
        range(0, 1001, 1, 1),
        range(0, 5, 2, 2),
        range(-5, 5, 2, 0),
        range(-5, 5, 2, 7),
        range(i32::MIN, i32::MAX, i32::MAX, -1),
    ] {
        rejects(args);
    }
    package("Exactly", range(-500, 500, 1, 500));
    package("Wide", range(i32::MIN, i32::MAX - 1, i32::MAX, -1));
}

#[test]
fn bounded_text_and_lists() {
    for key in ["", "_first", "A", "1a", "foo.bar", "a-b", &"a".repeat(33)] {
        let mut item = examples()[0].clone();
        item["key"] = json!(key);
        rejects(json!([item]));
    }
    for id in ["", "_first", ".x", "A", "foo bar", &"a".repeat(33)] {
        let mut item = examples()[2].clone();
        item["choices"][1]["id"] = json!(id);
        rejects(json!([item]));
    }
    for (field, limit) in [("label", 40), ("description", 160)] {
        for text in [
            "",
            " a",
            "a ",
            "a\nb",
            "a\tb",
            "\u{7f}",
            "é",
            &"a".repeat(limit + 1),
        ] {
            let mut item = examples()[0].clone();
            item[field] = json!(text);
            rejects(json!([item]));
        }
    }
    let mut item = examples()[2].clone();
    item["key"] = json!("a".repeat(32));
    item["description"] = json!("!".repeat(160));
    item["label"] = json!("~".repeat(40));
    let choices = (0..MAX_CHOICES)
        .map(|n| json!({"id":format!("{n}._-"),"label":format!("Choice {n}")}))
        .collect();
    item["choices"] = Json::Array(choices);
    item["default"] = json!("0._-");
    item["choices"][1]["id"] = json!("1".repeat(32));
    package("Bounds", json!([item]));
    item["choices"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"extra","label":"Extra"}));
    rejects(json!([item]));
    rejects(flags("key", MAX_PER_MOD + 1));
    rejects(json!([examples()[0], examples()[0]]));
}

#[test]
fn canonical_order_survives_reordering_and_profile_restore_after_a_conflicting_replacement() {
    let mut library = ModLibrary::single(package("Zed", flags("z", MAX_PER_MOD)));
    library
        .add(package("Alpha", flags("a", MAX_PER_MOD)))
        .unwrap();
    let original = library.resolve().unwrap().unwrap();
    assert_eq!(original.options().len(), MAX_OPTIONS);
    assert_eq!(original.options()[0].constraint.key, "z0");
    assert_eq!(original.option_defaults().as_slice()[0].key, "a0");
    library.entries.reverse();
    let reversed = library.resolve().unwrap().unwrap();
    assert_eq!(reversed.options()[0].constraint.key, "a0");
    assert_eq!(original.option_constraints(), reversed.option_constraints());
    assert_eq!(original.option_defaults(), reversed.option_defaults());
    library.add(package("One More", flags("b", 1))).unwrap();
    assert!(library.resolve().unwrap_err().contains("32"));
    library.entries[2].enabled = false;
    library.save_profile(Some("Pair")).unwrap();
    let replacement = package("One More", flags("a", 1));
    let (mut draft, _) = library.stage_remote(replacement, true).unwrap();
    let why = draft.resolve().unwrap_err();
    assert!(
        why.contains("alpha") && why.contains("one-more") && why.contains("a0"),
        "{why}"
    );
    assert!(library.matches_set(Some(&reversed)));
    draft.apply_profile(0).unwrap();
    assert_eq!(
        draft.resolve().unwrap().unwrap().option_defaults(),
        original.option_defaults()
    );
}

#[test]
fn pack_and_mod_tool_check_share_validation_for_dir_and_zip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mod.json");
    let input = ModInput::Dir(dir.path().into());
    let write = |options: Json| {
        fs::write(
            &path,
            json!({"schema":1,"name":"Owner","options":options}).to_string(),
        )
        .unwrap()
    };
    write(examples());
    let (bytes, names) = pack::pack_bytes(dir.path()).unwrap();
    assert_eq!(names, ["mod.json"]);
    assert_eq!(ModPackage::parse(&bytes).unwrap().options().len(), 3);
    let companion = json!({"schema":1,"name":"Reader","requires":["owner"],"scripts":[{"file":"read.lua","events":["start"]}]});
    let other = dir.path().join("other.zip");
    fs::write(
        &other,
        zip(&[
            ("mod.json", companion.to_string().as_bytes()),
            ("read.lua", b"memory.waves = game.options.waves"),
        ]),
    )
    .unwrap();
    let inputs = [input, ModInput::Zip(other.clone())];
    assert_eq!(
        Selection::read_inputs(&inputs).unwrap().names(),
        ["Owner", "Reader"]
    );
    assert_eq!(load_mod_set(&inputs).unwrap().option_defaults().len(), 3);
    fs::write(&other, package("Duplicate", examples()).archive.as_ref()).unwrap();
    let why = Selection::read_inputs(&inputs).err().unwrap();
    assert!(
        why.contains("waves") && why.contains("owner") && why.contains("duplicate"),
        "{why}"
    );
    write(json!([{"key":"a","label":"A","type":"bool","default":"/private/path"}]));
    let why = pack::pack_bytes(dir.path()).unwrap_err();
    assert!(
        why.contains("default") && !why.contains("private") && why.len() <= 200,
        "{why}"
    );
    assert!(Selection::read_inputs(&inputs[..1]).is_err());
}
