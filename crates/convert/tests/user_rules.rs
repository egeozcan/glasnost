//! Player-defined rules on synthetic registrations (spec: S-0004),
//! a map override (spec: S-0006) and a single weapon (spec: S-0308).
use glasnost_convert::inputs::{InputFile, Inputs};
use glasnost_convert::user_rules::{MAX_BYTES, MAX_FILES, RuleFiles};
use glasnost_convert::{Import, convert};
use glasnost_rules::layers::Layers;
use glasnost_rules::{Resolved, jsonc};

fn base() -> Import {
    let source = |text: &str| {
        Some(InputFile {
            name: "invented.ini".into(),
            origin: "synthetic".into(),
            bytes: text.as_bytes().to_vec(),
        })
    };
    convert(
        &Inputs {
            base: source(
                "[InfantryTypes]\n0=Scout\n1=Pilot\n[Scout]\nCost=221\nSight=7\nPrimary=Beam\nVoiceMove=Hop\n[Pilot]\nCost=773\n[Beam]\nDamage=17\n",
            ),
            map: source("[Scout]\nCost=432\n"),
            ..Default::default()
        },
        &Default::default(),
    )
}

fn files(texts: &[&str]) -> Result<RuleFiles, String> {
    let mut files = RuleFiles::default();
    for (i, text) in texts.iter().enumerate() {
        files.push(&format!("private/file{i}.jsonc"), text.to_string())?;
    }
    Ok(files)
}

fn apply(texts: &[&str]) -> Result<Resolved, String> {
    files(texts)?.resolve_import(&mut base(), Layers::PLAY_FIXES, Default::default(), true)
}

const CHANGE: &str = r#"{
    // One edit wins over the map.
    "schema": 1, "mode": "patch",
    "sim": {"infantry": {"Scout": {"cost": 333, "veteran_abilities": ["faster"],},},},
    "globals": {"quirks": {"deadlock_no_yield": true}},
}"#;
const DISABLE: &str = r#"{
    "schema":1,"mode":"patch",
    "sim":{"infantry":{"Scout":{"primary":null,"veteran_abilities":[]}}},
    "globals":{"quirks":{"deadlock_no_yield":false}}
}"#;
const EXTEND: &str = r#"{
    "schema":1,"mode":"patch",
    "sim":{
        "infantry":{"Zed":{"$copy":"Scout","primary":"Aardvark"},"Ada":{"$copy":"Pilot"}},
        "weapons":{"Aardvark":{"$copy":"Beam","damage":67},"New":{"$new":true,"range":"2.75"}}
    }
}"#;
const REPLACE: &str = r#"{
    "schema":1,"mode":"replace",
    "sim":{
        "countries":{"East":{"econ":{"multiplay":true}},"West":{"econ":{"multiplay":true}}},
        "infantry":{"Only":{"$art":"Pilot","cost":89}}
    }
}"#;

#[test]
fn no_selection_is_identical_and_ordered_edits_reach_the_real_tables() {
    let import = base();
    let original = glasnost_rules::resolve_ruleset(
        Some((import.tree, import.provenance)),
        &Layers::PLAY_FIXES.sources(),
    )
    .unwrap();
    let untouched = apply(&[]).unwrap();
    assert_eq!(original.sim_rules_hash, untouched.sim_rules_hash);
    assert_eq!(original.ruleset, untouched.ruleset);
    assert_eq!(untouched.ruleset.sim.infantry["Scout"].cost, Some(432));
    assert!(!untouched.ruleset.globals.quirks.deadlock_no_yield);
    let first = apply(&[CHANGE]).unwrap();
    assert!(first.ruleset.globals.quirks.deadlock_no_yield);
    let modified = apply(&[CHANGE, DISABLE]).unwrap();
    assert_ne!(modified.sim_rules_hash, first.sim_rules_hash);
    let scout = &modified.ruleset.sim.infantry["Scout"];
    assert_eq!(scout.cost, Some(333));
    assert_eq!(scout.sight, Some(7));
    assert!(scout.veteran_abilities.is_empty());
    assert_eq!(scout.primary, None);
    assert_eq!(
        modified.ruleset.sim.infantry["Pilot"],
        original.ruleset.sim.infantry["Pilot"]
    );
    assert!(!modified.ruleset.globals.quirks.deadlock_no_yield);
    let rearm = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primary":"Beam"}}}}"#;
    let restored = apply(&[CHANGE, DISABLE, rearm]).unwrap();
    assert_eq!(
        restored.ruleset.sim.infantry["Scout"].primary.as_deref(),
        Some("Beam")
    );
    let path = ["sim", "infantry", "Scout", "primary"].map(str::to_owned);
    assert_eq!(
        restored.provenance.get(&path).last().unwrap().file,
        "file2.jsonc"
    );
}

#[test]
fn replace_discards_all_previous_values_registration_and_history() {
    let r = apply(&[CHANGE, EXTEND, REPLACE]).unwrap();
    assert_eq!(r.sim_rules_hash, apply(&[REPLACE]).unwrap().sim_rules_hash);
    assert!(r.ruleset.globals.quirks.deadlock_no_yield);
    assert_eq!(r.ruleset.registries["infantry"], ["Only"]);
    assert_eq!(r.ruleset.registries["countries"], ["East", "West"]);
    assert!(r.ruleset.sim.weapons.is_empty());
    assert!(r.ruleset.import.is_none());
    assert!(r.ruleset.ini_globals.is_empty());
    assert!(
        r.provenance
            .get(&["sim", "infantry", "Scout", "cost"].map(str::to_owned))
            .is_empty()
    );
    let after = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Only":{"sight":19}}}}"#;
    let r = apply(&[CHANGE, REPLACE, after]).unwrap();
    assert_eq!(r.ruleset.sim.infantry["Only"].cost, Some(89));
    assert_eq!(r.ruleset.sim.infantry["Only"].sight, Some(19));
}

#[test]
fn copies_append_in_source_order_and_keep_their_media_through_export() {
    let f = files(&[CHANGE, EXTEND, r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"cost":24},"Next":{"$copy":"Zed"}}}}"#]).unwrap();
    let mut import = base();
    let r = f
        .resolve_import(&mut import, Layers::REFERENCE, Default::default(), false)
        .unwrap();
    assert_eq!(
        r.ruleset.registries["infantry"],
        ["Scout", "Pilot", "Zed", "Ada", "Next"]
    );
    assert_eq!(r.ruleset.sim.infantry["Next"].cost, Some(333));
    assert_eq!(
        r.ruleset.sim.infantry["Next"].primary.as_deref(),
        Some("Aardvark")
    );
    assert_eq!(r.ruleset.sim.weapons["Beam"].damage, Some(17));
    assert_eq!(r.ruleset.sim.weapons["Aardvark"].damage, Some(67));
    assert_eq!(
        r.ruleset.sim.weapons["New"].range.as_ref().unwrap().0,
        "2.75"
    );
    let text = import.export_rules(&r);
    assert!(!text.contains("invented.ini"));
    assert!(!text.contains("$copy"));
    let again = files(&[&text]).unwrap();
    let mut other = base();
    let mut loaded = again
        .resolve_import(&mut other, Layers::PLAY_FIXES, Default::default(), false)
        .unwrap();
    assert_eq!(
        r.ruleset.registries["infantry"],
        loaded.ruleset.registries["infantry"]
    );
    assert_eq!(r.ruleset.sim.infantry, loaded.ruleset.sim.infantry);
    assert_eq!(r.ruleset.sim.weapons, loaded.ruleset.sim.weapons);
    again
        .attach_sound_names(&other, &mut loaded.ruleset)
        .unwrap();
    assert_eq!(
        loaded.ruleset.types["infantry"]["Next"].ini["VoiceMove"],
        "Hop"
    );
    assert_eq!(other.export_rules(&loaded), text);
}

#[test]
fn a_new_weapon_without_pack_media_can_be_copied_and_reloaded() {
    let change = r#"{"schema":1,"mode":"patch","sim":{
        "weapons":{"Second":{"$copy":"New","damage":22},"New":{"damage":11}},
        "infantry":{"Pilot":{"primary":"Second"}}
    }}"#;
    let f = files(&[EXTEND, change]).unwrap();
    let mut import = base();
    let r = f
        .resolve_import(&mut import, Layers::REFERENCE, Default::default(), false)
        .unwrap();
    let data = &r.ruleset.sim;
    assert_eq!(data.weapons["Second"].range, data.weapons["New"].range);
    assert_eq!(data.weapons["New"].damage, Some(11));
    assert_eq!(data.weapons["Second"].damage, Some(22));
    let text = import.export_rules(&r);
    assert!(!text.contains("\"$art\": \"New\""));
    let reload = apply(&[&text]).unwrap();
    assert_eq!(reload.ruleset.sim.weapons, data.weapons);
    assert_eq!(
        reload.ruleset.sim.infantry["Pilot"].primary.as_deref(),
        Some("Second")
    );
    let e = apply(&[DISABLE, DISABLE]).unwrap_err();
    assert!(
        e.contains("cannot remove absent") && e.contains("primary"),
        "{e}"
    );
}

#[test]
fn check_only_surviving_links_including_links_inherited_by_copies() {
    let bad = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primary":"Missing"}}}}"#;
    let repair = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primary":"Beam"}}}}"#;
    let copy = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Other":{"$copy":"Scout"}}}}"#;
    let r = apply(&[bad, repair]).unwrap();
    assert_eq!(
        r.ruleset.sim.infantry["Scout"].primary.as_deref(),
        Some("Beam")
    );
    assert!(
        apply(&[bad, DISABLE]).unwrap().ruleset.sim.infantry["Scout"]
            .primary
            .is_none()
    );
    let err = apply(&[bad, copy, repair]).unwrap_err();
    assert!(
        err.contains("Other.primary") && err.contains("Missing"),
        "{err}"
    );
}

#[test]
fn a_new_weapon_is_not_a_pack_art_source() {
    let bad =
        r#"{"schema":1,"mode":"patch","sim":{"weapons":{"Second":{"$new":true,"$art":"New"}}}}"#;
    let error = apply(&[EXTEND, bad]).expect_err("bad explicit alias");
    assert!(
        error.contains("pack type") && error.contains("New"),
        "{error}"
    );
}

// spec: S-0308 claim 1, S-0313 claim 1a. Slot 18 is usable, a 19th would be discarded.
#[test]
fn reject_numbered_weapons_beyond_the_last_slot() {
    for field in [
        "weapon_slots",
        "elite_weapon_slots",
        "weapon_flh",
        "elite_weapon_flh",
    ] {
        let patch = |len| {
            let entries = if field.ends_with("_flh") {
                format!("{:?}", vec![[1, 2, 3]; len])
            } else {
                let mut names = vec![""; len];
                names[len - 1] = "Beam";
                format!("{names:?}")
            };
            format!(
                r#"{{"schema":1,"mode":"patch","sim":{{"infantry":{{"Scout":{{"combat":{{"{field}":{entries}}}}}}}}}}}"#
            )
        };
        assert!(apply(&[&patch(18)]).is_ok());
        let err = apply(&[&patch(19)]).expect_err("the 19th weapon would do nothing");
        assert!(err.contains(field) && err.contains("18"), "{err}");
    }
}

// spec: S-0305 claim 1.
#[test]
fn each_verses_item_needs_an_armour_class() {
    let patch = |n| {
        let values = vec!["1.0"; n];
        format!(
            r#"{{"schema":1,"mode":"patch","sim":{{"warheads":{{"Spark":{{"$new":true,"verses":{values:?}}}}}}}}}"#
        )
    };
    assert!(apply(&[&patch(11)]).is_ok());
    let err = apply(&[&patch(12)]).unwrap_err();
    assert!(err.contains("verses") && err.contains("11"), "{err}");
}

// spec: S-0009 claim 12 and Constants. An overlay cell stores a byte,
// and 255 means no overlay. An existing list may still be longer.
#[test]
fn new_overlays_need_a_cell_index_but_imported_lists_round_trip() {
    let pack = |count: usize| {
        let mut ini = String::from("[OverlayTypes]\n");
        for i in 0..count {
            ini.push_str(&format!("{i}=Tile{i}\n"));
        }
        convert(
            &Inputs {
                base: Some(InputFile {
                    name: "tiles.ini".into(),
                    origin: "synthetic".into(),
                    bytes: ini.into_bytes(),
                }),
                ..Default::default()
            },
            &Default::default(),
        )
    };
    let resolve = |import: &mut Import, files_: &[&str]| {
        files(files_)
            .unwrap()
            .resolve_import(import, Layers::REFERENCE, Default::default(), true)
    };
    let patch =
        r#"{"schema":1,"mode":"patch","sim":{"overlays":{"Fence":{"$new":true,"wall":true}}}}"#;
    let last = resolve(&mut pack(254), &[patch]).unwrap();
    assert_eq!(last.ruleset.registries["overlays"][254], "Fence");
    let Err(err) = resolve(&mut pack(255), &[patch]) else {
        panic!("registered overlay 255")
    };
    assert!(err.contains("Fence") && err.contains("254"), "{err}");

    let mut long = pack(256);
    let original = resolve(&mut long, &[]).unwrap();
    let snapshot = long.export_rules(&original);
    let loaded = resolve(&mut pack(256), &[&snapshot]).unwrap();
    assert_eq!(loaded.ruleset.registries["overlays"][255], "Tile255");
    let Err(err) = resolve(&mut pack(255), &[&snapshot]) else {
        panic!("new out-of-range overlay in a replacement")
    };
    assert!(err.contains("Tile255") && err.contains("254"), "{err}");
}

// spec: S-0112 claim 10, S-0401 claim 11. Spreading uses the run of
// overlay indices. Image 2 preserves the preceding slope count.
#[test]
fn resource_image_edits_reach_the_run_used_to_spread() {
    let start = r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{
        "Ore":{"$new":true,"image":1},"Fresh":{"$new":true,"image":2}
    }}}"#;
    let change = r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{
        "Ore":{"image":3},"Other":{"$copy":"Ore","image":2},"Fresh":{"image":null}
    }}}"#;
    let initial = apply(&[start]).unwrap().ruleset.sim.tiberiums;
    assert_eq!(initial["Ore"].image_run, Some([102, 12, 8]));
    assert_eq!(initial["Fresh"].image_run, Some([27, 12, 0]));
    let mut import = base();
    let result = files(&[start, change])
        .unwrap()
        .resolve_import(&mut import, Layers::PLAY_FIXES, Default::default(), true)
        .unwrap();
    let types = &result.ruleset.sim.tiberiums;
    assert_eq!(types["Ore"].image_run, Some([127, 12, 8]));
    assert_eq!(types["Other"].image_run, Some([27, 12, 8]));
    assert_eq!(types["Fresh"].image_run, None);
    let snapshot = import.export_rules(&result);
    assert_eq!(apply(&[&snapshot]).unwrap().ruleset.sim.tiberiums, *types);
    let explicit = r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{
        "Ore":{"image":4,"image_run":[31,12,8]}
    }}}"#;
    let reset = r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Ore":{"image_run":null}}}}"#;
    assert_eq!(
        apply(&[start, explicit]).unwrap().ruleset.sim.tiberiums["Ore"].image_run,
        Some([31, 12, 8])
    );
    assert_eq!(
        apply(&[start, explicit, reset])
            .unwrap()
            .ruleset
            .sim
            .tiberiums["Ore"]
            .image_run,
        Some([147, 12, 8])
    );
}

#[test]
fn a_valid_deletion_does_not_hide_the_location_of_a_type_error() {
    let patch = r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{
        "veteran_abilities":null,
        "cost":"cheap"
    }}}}"#;
    let err = apply(&[CHANGE, patch]).unwrap_err();
    assert!(
        err.contains("file1.jsonc:3:") && err.contains("integer"),
        "{err}"
    );
}

#[test]
fn broken_projectile_and_death_weapon_links_are_errors() {
    for field in [
        r#""projectiles":{"Arc":{"$new":true,"airburst_weapon":"Typo"}}"#,
        r#""projectiles":{"Arc":{"$new":true,"shrapnel_weapon":"Typo"}}"#,
        r#""infantry":{"Scout":{"combat":{"death_weapon":"Typo"}}}"#,
        r#""general":{"death_weapon":"Typo"}"#,
        r#""superweapons":{"Device":{"$new":true,"weapon_type":"Typo"}}"#,
    ] {
        let patch = format!(r#"{{"schema":1,"mode":"patch","sim":{{{field}}}}}"#);
        let err = apply(&[&patch]).unwrap_err();
        assert!(
            err.contains("unknown weapon") && err.contains("Typo"),
            "{err}"
        );
    }
}

#[test]
fn validate_explicit_starting_forces_and_country_lists() {
    // spec: S-0004. A side can use a country added by a later file.
    let north = r#"{"schema":1,"mode":"patch","sides":[{"name":"North","members":["Frost"]}]}"#;
    let frost = r#"{"schema":1,"mode":"patch","sim":{"countries":{"Frost":{"$new":true}}}}"#;
    assert!(apply(&[north, frost]).is_ok());
    let typo = north.replace("Frost", "Frots");
    let Err(err) = apply(&[&typo, frost]) else {
        panic!("misspelled side member was accepted")
    };
    assert!(
        err.contains("file0.jsonc") && err.contains("North") && err.contains("Frots"),
        "{err}"
    );
    assert!(apply(&[&typo, frost, north]).is_ok());
    for fields in [
        r#""general":{"base_unit":["Missing"]}"#,
        r#""infantry":{"Scout":{"owner":["Missing"]}}"#,
    ] {
        let patch = format!(r#"{{"schema":1,"mode":"patch","sim":{{{fields}}}}}"#);
        let err = apply(&[&patch]).unwrap_err();
        assert!(err.contains("unknown") && err.contains("Missing"), "{err}");
    }
    let typo = r#"{"schema":1,"mode":"replace","sim":{"infantry":{"Scout":{"primary":"Beam"}}}}"#;
    // The pack's Scout uses Beam. Omitting Beam from a replacement
    // must not turn a formerly valid link into a silent dangling one.
    assert!(apply(&[typo]).unwrap_err().contains("unknown weapon"));
    let decimal = r#"{"schema":1,"mode":"patch","sim":{"weapons":{"Beam":{"range":1.5}}}}"#;
    assert!(apply(&[decimal]).unwrap_err().contains("\"1.5\""));
}

#[test]
fn check_the_active_speed_without_rejecting_an_unchanged_pack_default() {
    // spec: S-0201 claim 7. A selected speed uses the lobby's index.
    let quick = r#"{"schema":1,"mode":"patch","sim":{"general":{"lobby_game_speed":0}}}"#;
    let slow = quick.replace(":0", ":6");
    let bad = quick.replace(":0", ":7");
    for (good, expected) in [(quick, 0), (slow.as_str(), 6)] {
        let r = apply(&[&bad, good]).unwrap();
        assert_eq!(r.ruleset.sim.general.lobby_game_speed, Some(expected));
    }
    let Err(err) = apply(&[quick, &bad]) else {
        panic!("accepted an unsupported lobby speed");
    };
    assert!(
        err.contains("file1.jsonc") && err.contains("lobby_game_speed"),
        "{err}"
    );
    let mut import = convert(
        &Inputs {
            base: Some(InputFile {
                name: "invented.ini".into(),
                origin: "synthetic".into(),
                bytes: b"[MultiplayerDialogSettings]\nGameSpeed=7\n".to_vec(),
            }),
            ..Default::default()
        },
        &Default::default(),
    );
    let r =
        files(&[r#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"crates":false}}}}"#])
            .unwrap()
            .resolve_import(&mut import, Layers::REFERENCE, Default::default(), false)
            .unwrap();
    assert_eq!(r.ruleset.sim.general.lobby_game_speed, Some(7));
    let text = import.export_rules(&r);
    let reloaded = apply(&[&text]).unwrap();
    assert_eq!(reloaded.ruleset.sim.general.lobby_game_speed, Some(6));
    assert_eq!(import.export_rules(&reloaded), text);
}

#[test]
fn animation_tables_accept_only_names_the_simulation_reads() {
    let valid = r#"{"schema":1,"mode":"patch","sim":{
        "infantry":{"Scout":{"sequences":{"walk":{"count":4}}}},
        "buildings":{"Yard":{"$new":true,"econ":{"slot_names":{"ProductionAnim":["Glow","Dim"]}}}}
    }}"#;
    // This synthetic registration has no building art. Check the names
    // independently of the later map-specific media lookup.
    let import = base();
    let resolved = files(&[valid])
        .unwrap()
        .resolve_menu(
            (import.tree, import.provenance),
            Layers::PLAY_FIXES,
            Default::default(),
        )
        .unwrap();
    let sim = &resolved.ruleset.sim;
    assert_eq!(sim.infantry["Scout"].sequences["walk"].count, 4);
    let slots = sim.buildings["Yard"].econ.slot_names.as_ref().unwrap();
    assert_eq!(slots["ProductionAnim"], ["Glow", "Dim"]);
    for (name, typo) in [("walk", "wlak"), ("ProductionAnim", "ProdutionAnim")] {
        let err = files(&[&valid.replace(name, typo)]).unwrap_err();
        assert!(err.contains("file0.jsonc:") && err.contains(typo), "{err}");
    }
}

#[test]
fn reject_invalid_and_ineffective_edits_without_falling_back() {
    for (bad, expected) in [
        ("[]", "rules object"),
        (r#"{"schema":2,"mode":"patch"}"#, "schema 1"),
        (r#"{"schema":1,"mode":"guess"}"#, "mode"),
        (
            r#"{"schema":1,"mode":"patch","sim":{},"sim":{}}"#,
            "duplicate",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"cost":2.5}}}}"#,
            "decimal",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"cost":"cheap"}}}}"#,
            "integer",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primray":null}}}}"#,
            "primray",
        ),
        (
            r#"{"schema":1,"mode":"patch","sides":[{"name":"North","memebrs":null}]}"#,
            "memebrs",
        ),
        (
            r#"{"schema":1,"mode":"replace","colours":[{"name":"Sea","hsv":[2,7,9],"extra":null}]}"#,
            "extra",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primray":"Beam"}}}}"#,
            "primray",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"primary":"Typo"}}}}"#,
            "unknown weapon",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":null}}}"#,
            "individual fields",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Typo":{"cost":1}}}}"#,
            "unknown ID",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"scout":{"$copy":"Scout"}}}}"#,
            "already registered",
        ),
        (
            r#"{"schema":1,"mode":"replace","sim":{"weapons":{"Blue":{},"blue":{}}}}"#,
            "already registered",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{" Scout":{"$copy":"Scout"}}}}"#,
            "type ID",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"New":{"$copy":"Missing"}}}}"#,
            "source",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"New":{"$new":true,"$copy":"Scout"}}}}"#,
            "only once",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"New":{"$new":true,"$art":"Wrong"}}}}"#,
            "pack type",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"weapons":{"Beam":{"projectile":"Wrong"}}}}"#,
            "projectile",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"$legacy":"Pilot"}}}}"#,
            "only for replacement",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"weapons":{"Bolt":{"$new":true,"$art":"Wrong"}}}}"#,
            "pack type",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"weapons":{"Beam":{"warhead":"Wrong"}}}}"#,
            "warhead",
        ),
        (
            r#"{"schema":1,"mode":"patch","globals":{"quirks":{"invented":true}}}"#,
            "invented",
        ),
        (
            r#"{"schema":1,"mode":"patch","globals":{"quirks":{"role_one_past_end":false}}}"#,
            "import only",
        ),
        (
            r#"{"schema":1,"mode":"patch","globals":{"quirks":{"prism_modifier_reread_scale":false}}}"#,
            "import only",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Ore":{"$new":true,"image_run":[248,12,8]}}}}"#,
            "image_run",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Ore":{"$new":true,"image_run":[254,1,0]}}}}"#,
            "image_run",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Ore":{"$new":true,"image_run":[27,12,1]}}}}"#,
            "image_run",
        ),
        (
            r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Ore":{"$new":true,"image_run":[1,2147483647,0]}}}}"#,
            "image_run",
        ),
        (r#"{"schema":1,"mode":"patch","types":{}}"#, "section"),
    ] {
        let Err(err) = apply(&[bad]) else {
            panic!("accepted invalid rules {bad}");
        };
        assert!(
            err.contains("file0.jsonc") && !err.contains("private") && err.contains(expected),
            "{bad}: {err}"
        );
    }
}

#[test]
fn lobby_fingerprints_are_local_path_independent_and_cover_map_only_effects() {
    let f = files(&[CHANGE]).unwrap();
    let mut other = RuleFiles::default();
    let pretty = jsonc::write(&jsonc::parse(CHANGE).unwrap());
    other.push("different.jsonc", pretty).unwrap();
    assert_eq!(f.lobby_hash("x".into()), other.lobby_hash("x".into()));
    assert_ne!(
        f.lobby_hash("x".into()),
        files(&[DISABLE]).unwrap().lobby_hash("x".into())
    );
    assert_eq!(files(&[]).unwrap().lobby_hash("x".into()), "x");
    assert_eq!(
        files(&[CHANGE, REPLACE]).unwrap().lobby_hash("x".into()),
        files(&[REPLACE]).unwrap().lobby_hash("x".into())
    );
}

#[test]
fn selected_bytes_and_number_of_files_are_bounded() {
    let mut f = RuleFiles::default();
    assert!(f.push("big", " ".repeat(MAX_BYTES + 1)).is_err());
    let deep = format!("{}0{}", "[".repeat(33), "]".repeat(33));
    assert!(f.push("deep", deep).unwrap_err().contains("nesting"));
    let long = format!(r#"{{"sides":[{{"{}":1}}]}}"#, "x".repeat(256));
    assert!(f.push("key", long).unwrap_err().contains("255 bytes"));
    let many = format!(
        r#"{{"schema":1,"mode":"patch","sides":[{}]}}"#,
        "0,".repeat(250_001)
    );
    assert!(
        f.push("wide", many)
            .unwrap_err()
            .contains("too many JSON values")
    );
    let aliases = (0..1025)
        .map(|i| format!(r#""a{i}":{{"$copy":"Scout"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let variants = format!(r#"{{"schema":1,"mode":"patch","sim":{{"infantry":{{{aliases}}}}}}}"#);
    assert!(
        f.push("copies", variants)
            .unwrap_err()
            .contains("aliased records")
    );
    assert!(f.is_empty());
    for _ in 0..MAX_FILES {
        f.push("patch", CHANGE.into()).unwrap();
    }
    assert!(f.push("another", CHANGE.into()).is_err());
}

/// spec: S-0004, S-0005, S-0006, S-0009, S-0308. These bytes are
/// invented. Exercise the normal YR archive search, conversion of a
/// numbered loadout, and a mode and map that override the same unit.
#[test]
fn yuris_revenge_archive_is_the_read_only_base_for_all_four_operations() {
    use base64::Engine as _;
    use glasnost_convert::game::{LoadOptions, load_with_rules};
    use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::{MemSource, PickedFile, Vfs};
    use pollster::block_on;
    use sha1::{Digest, Sha1};
    use std::rc::Rc;

    const ORIGINAL: &str = "[Sides]\nDuo=East,West\n[Countries]\n0=East\n1=West\n[East]\nSide=Duo\n[West]\nSide=Duo\n[InfantryTypes]\n1=Scout\n2=Pilot\n\
        [Scout]\nCost=221\nSight=7\nPrimary=Beam\nElitePrimary=Bright\n[Beam]\nDamage=17\n\
        [Pilot]\nPrimary=ABCDEFGHIJKLMNOPQRSTUVWXY\n\
        [BuildingTypes]\n1=Plant\n[Plant]\nDock=Ba, Bc\n\
        [Warheads]\n1=Ink\n[Ink]\nAnimList=Spark , ,Ember\n\
        [Tiberiums]\n0=Ore\n1=ORE\n\
        [VehicleTypes]\n1=Cart\n[Cart]\nTurretCount=2\nWeaponCount=2\nWeapon1=ABCDEFGHIJKLMNOPQRSTUVWXY\nWeapon2=Beam\n\
        [OverlayTypes]\n0=Stripe\n1=Arrow\n\
        [ParticleSystems]\n0=Mist\n[Mist]\nLifetime=8\n";
    const MAP: &str =
        "[Map]\nTheater=TEMPERATE\nSize=0,0,9,9\nLocalSize=0,0,9,9\n[Scout]\nCost=432\n";
    // spec: S-0005 claim 21b, S-0006 claim 12. The language layer
    // participates in the normal load only with a valid digest.
    let body = "[Scout]\nStrength=312\nCost=286\nSight=5\n[Pilot]\nStrength=413\n";
    let doc = glasnost_ini::Document::parse(body.as_bytes(), Default::default(), &mut Vec::new());
    let sum = Sha1::digest(glasnost_convert::inputs::digest_text(&doc));
    let digest = base64::engine::general_purpose::STANDARD.encode(sum);
    let lang = format!("{body}[Digest]\n1={digest}\n");
    let mut members = vec![
        (id_hash("langrule.ini"), lang.as_bytes().to_vec()),
        (
            id_hash("sidec01.mix"),
            MixWriter {
                layout: WriteLayout::Plain,
                files: vec![(id_hash("demo.dat"), vec![1])],
            }
            .write(),
        ),
        (id_hash("rulesmd.ini"), ORIGINAL.as_bytes().to_vec()),
        (
            id_hash("mpmodesmd.ini"),
            b"[Battle]\n1=Mode,Tip,dawn.ini,Open\n".to_vec(),
        ),
        (
            id_hash("dawn.ini"),
            b"[Scout]\nCost=399\nSight=11\n".to_vec(),
        ),
    ];
    for name in glasnost_convert::inputs::REQUIRED_DATABASES {
        members.push((id_hash(name), b"[Invented]\nA=1\n".to_vec()));
    }
    members.sort_by_key(|e| e.0);
    let bytes = MixWriter {
        layout: WriteLayout::Plain,
        files: members,
    }
    .write();
    let mut vfs = Vfs::default();
    block_on(vfs.mount_install(vec![PickedFile {
        path: "ra2md.mix".into(),
        source: Rc::new(MemSource(bytes)),
    }]));
    block_on(vfs.mount_startup(Default::default()));
    let mut load = |selection: &RuleFiles| {
        let game = block_on(load_with_rules(
            &mut vfs,
            MAP.as_bytes().to_vec(),
            "synthetic".into(),
            Layers::PLAY_FIXES,
            LoadOptions::for_play(),
            selection,
        ));
        assert!(
            game.inputs.import.errors.is_empty(),
            "{:?}",
            game.inputs.import.errors
        );
        game.inputs.resolved.map(|r| (r, game.inputs.import))
    };
    let (original, _) = load(&RuleFiles::default()).unwrap();
    // spec: S-0003 claim 12, S-0004 claims 8 and 13. List items keep
    // their spaces, and a long weapon name can be kept as an unresolved
    // reference to a type whose stored name was cut to 24 bytes.
    // spec: S-0004 claim 10. Tiberium registration is by key.
    assert_eq!(original.ruleset.registries["tiberiums"], ["Ore", "ORE"]);
    assert_eq!(
        original.ruleset.registries["buildings"],
        ["Plant", "Ba", " Bc"]
    );
    assert!(
        original.ruleset.registries["animations"]
            .iter()
            .any(|id| id == " ")
    );
    assert_eq!(
        original.ruleset.sim.infantry["Pilot"].primary.as_deref(),
        Some("ABCDEFGHIJKLMNOPQRSTUVWXY")
    );
    assert!(
        !original
            .ruleset
            .sim
            .weapons
            .contains_key("ABCDEFGHIJKLMNOPQRSTUVWXY")
    );
    let scout = &original.ruleset.sim.infantry["Scout"];
    assert_eq!((scout.cost, scout.sight), (Some(432), Some(11)));
    assert_eq!(scout.strength, Some(312));
    let override_lang =
        r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"strength":572}}}}"#;
    let (patched, _) = load(&files(&[override_lang]).unwrap()).unwrap();
    assert_eq!(patched.ruleset.sim.infantry["Scout"].strength, Some(572));
    assert_eq!(patched.ruleset.sim.infantry["Pilot"].strength, Some(413));
    let edited = files(&[CHANGE, DISABLE, EXTEND]).unwrap();
    let (changed, import) = load(&edited).unwrap();
    let scout = &changed.ruleset.sim.infantry["Scout"];
    assert_eq!(scout.strength, Some(312));
    assert_eq!(changed.ruleset.sim.infantry["Zed"].strength, Some(312));
    assert_eq!((scout.cost, scout.sight), (Some(333), Some(11)));
    assert_eq!(scout.primary, None);
    assert_eq!(scout.elite_primary.as_deref(), Some("Bright"));
    assert_eq!(
        changed.ruleset.sim.vehicles["Cart"].combat.weapon_slots,
        Some(vec!["ABCDEFGHIJKLMNOPQRSTUVWXY".into(), "Beam".into()])
    );
    assert_eq!(
        changed.ruleset.sim.infantry["Zed"].primary.as_deref(),
        Some("Aardvark")
    );
    assert_eq!(changed.ruleset.registries["overlays"], ["Stripe", "Arrow"]);
    // spec: S-0004 claim 2, S-0006 claim 5. An omitted emitted
    // particle can give the import a registered empty name.
    assert!(
        changed.ruleset.registries["particles"]
            .iter()
            .any(String::is_empty)
    );
    // spec: S-0308 claim 1. Changing the second numbered slot must
    // preserve a legacy name in the first position, but not let it move.
    let slots = r#"{"schema":1,"mode":"patch","sim":{"vehicles":{"Cart":{
        "combat":{"weapon_slots":["ABCDEFGHIJKLMNOPQRSTUVWXY","Bright"]}}}}}"#;
    let (cart, _) = load(&files(&[slots]).unwrap()).unwrap();
    assert_eq!(
        cart.ruleset.sim.vehicles["Cart"]
            .combat
            .weapon_slots
            .as_ref()
            .unwrap()[1],
        "Bright"
    );
    let moved = slots.replace(
        "\"ABCDEFGHIJKLMNOPQRSTUVWXY\",\"Bright\"",
        "\"Bright\",\"ABCDEFGHIJKLMNOPQRSTUVWXY\"",
    );
    assert!(
        load(&files(&[&moved]).unwrap())
            .unwrap_err()
            .contains("unknown weapon")
    );
    // An art alias cannot grant a dangling gameplay link, or make
    // the same link disappear when a variant changes only its art.
    let different_art = r#"{"schema":1,"mode":"patch","sim":{"infantry":{
        "Flyer":{"$copy":"Pilot","$art":"Scout"}}}}"#;
    let (variant, art) = load(&files(&[different_art]).unwrap()).unwrap();
    let snapshot = art.export_rules(&variant);
    let tree = jsonc::parse(&snapshot).unwrap();
    let flyer = tree
        .get("sim")
        .unwrap()
        .get("infantry")
        .unwrap()
        .get("Flyer")
        .unwrap();
    assert_eq!(
        flyer.get("$art").and_then(jsonc::Node::as_str),
        Some("Scout")
    );
    assert_eq!(
        flyer.get("$legacy").and_then(jsonc::Node::as_str),
        Some("Pilot")
    );
    let (again, bound) = load(&files(&[&snapshot]).unwrap()).unwrap();
    assert_eq!(bound.export_rules(&again), snapshot);
    assert_eq!(
        again.ruleset.sim.infantry["Flyer"],
        original.ruleset.sim.infantry["Pilot"]
    );
    let invalid = r#"{"schema":1,"mode":"patch","sim":{"infantry":{
        "Fresh":{"$new":true,"$art":"Pilot","primary":"ABCDEFGHIJKLMNOPQRSTUVWXY"}}}}"#;
    let err = load(&files(&[invalid]).unwrap()).expect_err("art must not grant a gameplay link");
    assert!(err.contains("unknown weapon"), "{err}");
    let snapshot = import.export_rules(&changed);
    let (reload, _) = load(&files(&[&snapshot]).unwrap()).unwrap();
    for kind in ["buildings", "animations", "weapons", "tiberiums"] {
        assert_eq!(
            reload.ruleset.registries[kind],
            changed.ruleset.registries[kind]
        );
    }
    assert_eq!(reload.ruleset.registries["overlays"], ["Stripe", "Arrow"]);
    assert_eq!(reload.ruleset.sim.weapons, changed.ruleset.sim.weapons);
    assert_eq!(reload.ruleset.sim.particles, changed.ruleset.sim.particles);
    assert_eq!(reload.ruleset.sim.infantry, changed.ruleset.sim.infantry);
    let typo = snapshot.replace("ABCDEFGHIJKLMNOPQRSTUVWXY", "ABCDEFGHIJKLMNOPQRSTUVWXZ");
    let bad = files(&[&typo]).unwrap();
    assert!(load(&bad).unwrap_err().contains("unknown weapon"));
    let (replaced, _) = load(&files(&[EXTEND, REPLACE]).unwrap()).unwrap();
    assert_eq!(replaced.ruleset.registries["infantry"], ["Only"]);
    assert_eq!(replaced.ruleset.sim.infantry["Only"].strength, None);
    assert!(replaced.ruleset.sim.weapons.is_empty());
    assert_eq!(
        load(&RuleFiles::default()).unwrap().0.sim_rules_hash,
        original.sim_rules_hash
    );
    assert_eq!(
        block_on(glasnost_convert::inputs::read(&vfs, "rulesmd.ini"))
            .unwrap()
            .bytes,
        ORIGINAL.as_bytes()
    );
    assert_eq!(
        block_on(glasnost_convert::inputs::read(&vfs, "langrule.ini"))
            .unwrap()
            .bytes,
        lang.as_bytes()
    );
}
