//! Synthetic libraries shared by the loader, room and catalog tests.
use super::*;

fn package(manifest: serde_json::Value, members: &[(&str, &[u8])]) -> Arc<ModPackage> {
    let source = manifest.to_string();
    let mut files = vec![("mod.json", source.as_bytes())];
    files.extend_from_slice(members);
    Arc::new(ModPackage::parse(&zip(&files)).unwrap())
}

pub(crate) fn chain(leaf: &[u8]) -> ModLibrary {
    let base = package(
        json!({
            "schema":1,"id":"base","name":"Base","version":"1",
            "modules":[{"name":"helper","file":"private.lua"},{"name":"public","file":"base.lua"}],
            "exports":{"modules":["public"]}
        }),
        &[
            ("private.lua", leaf),
            ("base.lua", b"return require('helper')"),
        ],
    );
    let mid = package(
        json!({
            "schema":1,"id":"middle","name":"Middle","version":"2",
            "dependencies":[{"id":"base","version":"1"}],
            "imports":{"modules":[{"from":"base","name":"public","as":"leaf"}]},
            "modules":[{"name":"public","file":"middle.lua"}],
            "exports":{"modules":["public"],"assets":[{"name":"fx.burst","file":"burst.png","columns":2,"rows":1,"scale":2}]}
        }),
        &[
            ("middle.lua", b"return require('leaf')"),
            ("burst.png", &art::tests::png(8, 4, [255; 4])),
        ],
    );
    let top=package(json!({
        "schema":1,"name":"Top",
        "dependencies":[{"id":"middle","version":"2","sha256":mid.sha256_hex()}],
        "modules":[{"name":"helper","file":"own.lua"}],
        "imports":{"modules":[{"from":"middle","name":"public","as":"other.helper"}],
                    "assets":[{"from":"middle","name":"fx.burst","on":"destroyed"}]},
        "ai":"ai.lua","ais":[{"name":"Nested","file":"nested.lua"}],
        "scripts":[{"file":"game.lua","api_version":2,"every":1}],
        "generators":[{"name":"Pair","file":"map.lua"}]
    }),&[
        ("own.lua",b"return require('other.helper')"),
        ("ai.lua",b"memory.n = require('helper').n"),
        ("nested.lua",b"memory.n = require('other.helper').n"),
        ("game.lua",b"local a = require('helper') if a ~= require('other.helper') or a.n ~= 7 then missing() end memory.n = {a.n}"),
        ("map.lua",b"map.require_version(1) map.log(require('helper').n) for _,p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
    ]);
    let mut library = ModLibrary::single(base);
    library.add(mid).unwrap();
    library.add(top).unwrap();
    library
}

#[test]
fn providers_are_relinked_for_reused_consumers_and_profiles() {
    let mut list = chain(b"return {n=7}");
    let old = list.resolve().unwrap().unwrap();
    assert!(old.packages[1].contents().gameplay == 0);
    assert_eq!(
        old.effects.vehicle_destroyed.as_ref().unwrap().logical_size,
        (2, 2)
    );
    assert!(old.generators[0].linked.is_some());
    let info = old.packages[2].info();
    assert!(info.scripts.ai && info.scripts.generators);
    assert_eq!(info.scripts.gameplay, 1);
    list.save_profile(Some("Ordered")).unwrap();
    list.entries.reverse();
    assert!(list.resolve().unwrap_err().contains("must load after"));
    assert!(list.sort_by_dependencies().unwrap());
    assert!(!list.sort_by_dependencies().unwrap());
    list.entries[0].enabled = false;
    assert!(list.resolve().unwrap_err().contains("currently off"));
    list.apply_profile(0).unwrap();
    assert!(list.matches_set(Some(&old)));
    list.entries[0].package = chain(b"return {n=8}").entries[0].package.clone();
    let new = list.resolve().unwrap().unwrap();
    assert!(Arc::ptr_eq(&old.packages[2], &new.packages[2]));
    assert_ne!(old.ai().unwrap().digest(), new.ai().unwrap().digest());
    assert_ne!(old.ais[0].program.digest(), new.ais[0].program.digest());
    assert_ne!(old.scripts[0].digest(), new.scripts[0].digest());
    assert_ne!(
        old.generators[0].linked.as_ref().unwrap().digest,
        new.generators[0].linked.as_ref().unwrap().digest
    );
}

#[test]
fn exact_pins_visibility_targets_and_mixed_cycles() {
    let mut list = chain(b"return {n=7}");
    list.entries.truncate(1);
    let consumer = |pin: serde_json::Value, name: &str| {
        package(
            json!({
                "schema":1,"name":"Consumer","dependencies":[pin],
                "imports":{"modules":[{"from":"base","name":name,"as":"helper"}]},
                "ai":"bot.lua"
            }),
            &[("bot.lua", b"return 1")],
        )
    };
    for (pin, name, expected) in [
        (json!({"id":"base","version":"2"}), "public", "version"),
        (
            json!({"id":"base","version":"1","sha256":"0".repeat(64)}),
            "public",
            "SHA-256",
        ),
        (
            json!({"id":"base","version":"1"}),
            "helper",
            "does not export",
        ),
    ] {
        let mut bad = list.clone();
        bad.add(consumer(pin, name)).unwrap();
        assert!(bad.resolve().unwrap_err().contains(expected));
    }
    let top = consumer(json!({"id":"base","version":"1"}), "public");
    for id in [None, Some("base")] {
        let mut manifest =
            json!({"schema":1,"name":"Base","version":"1","ai":"x.lua","requires":["consumer"]});
        if let Some(id) = id {
            manifest["id"] = json!(id);
        }
        let mut bad = ModLibrary::single(package(manifest, &[("x.lua", SIMPLE)]));
        bad.add(top.clone()).unwrap();
        let err = bad.resolve().unwrap_err();
        assert!(
            err.contains(if id.is_some() {
                "Circular"
            } else {
                "requires library"
            }),
            "{err}"
        );
    }
    let mut bad = chain(b"return {n=7}");
    Arc::get_mut(&mut bad.entries[0].package)
        .unwrap()
        .metadata
        .target_game = TargetGame::Yr;
    Arc::get_mut(&mut bad.entries[2].package)
        .unwrap()
        .metadata
        .target_game = TargetGame::Free;
    assert!(bad.resolve().unwrap_err().contains("incompatible"));
}

#[test]
fn template_is_inert_until_imported_then_precedes_consumer_layers() {
    let mut list = ModLibrary::single(package(
        json!({
            "schema":1,"name":"Templates","id":"templates","version":"v1",
            "exports":{"rules":[{"name":"patch","file":"base.jsonc"}]}
        }),
        &[("base.jsonc", RULE)],
    ));
    assert!(list.resolve().unwrap().unwrap().rules().is_empty());
    let own = br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":6200}}}}"#;
    let mut expected = RuleFiles::default();
    for file in [RULE, own.as_slice()] {
        expected
            .push("test", String::from_utf8(file.to_vec()).unwrap())
            .unwrap();
    }
    list.add(package(
        json!({
            "schema":1,"name":"Patch","dependencies":[{"id":"templates","version":"v1"}],
            "imports":{"rules":[{"from":"templates","name":"patch"}]},"rules":["own.jsonc"]
        }),
        &[("own.jsonc", own)],
    ))
    .unwrap();
    assert_eq!(
        list.resolve()
            .unwrap()
            .unwrap()
            .rules()
            .lobby_hash("x".into()),
        expected.lobby_hash("x".into())
    );
}

#[test]
fn disconnected_cycles_missing_and_undeclared_members_are_checked_before_play() {
    let m=json!({"schema":1,"name":"Local","ai":"entry.lua","modules":[{"name":"a","file":"a.lua"},{"name":"b","file":"b.lua"}]}).to_string();
    for (source, reason) in [
        ("-- note\nreturn require('b')", "Circular"),
        ("-- note\nreturn require('undeclared')", "Undeclared"),
        ("-- note\nreturn require('../x')", "invalid require"),
        ("-- note\nreturn require(x)", "expected require"),
    ] {
        let why = error(&[
            ("mod.json", m.as_bytes()),
            ("entry.lua", b"return 1"),
            ("a.lua", source.as_bytes()),
            ("b.lua", b"return require('a')"),
            ("undeclared.lua", SIMPLE),
        ]);
        assert!(why.contains(reason) && why.contains("line "), "{why}");
    }
}

#[test]
fn local_and_external_programs_keep_interleaved_positions() {
    let mut list = chain(b"return {n=7}");
    list.entries.truncate(1);
    list.add(package(json!({
        "schema":1,"name":"Several","dependencies":[{"id":"base","version":"1"}],
        "modules":[{"name":"own","file":"own.lua"}],
        "imports":{"modules":[{"from":"base","name":"public","as":"other"}]},
        "ais":[{"name":"External","file":"a.lua"},{"name":"Plain","file":"b.lua"},{"name":"Local","file":"c.lua"},{"name":"Again","file":"d.lua"}]
    }), &[("own.lua",b"return true"),("a.lua",b"return require('other')"),("b.lua",SIMPLE),("c.lua",b"return require('own')"),("d.lua",b"return require('other')")])).unwrap();
    let set = list.resolve().unwrap().unwrap();
    assert_eq!(set.ai_names(), ["External", "Plain", "Local", "Again"]);
    assert_eq!(set.ais[0].program.digest(), set.ais[3].program.digest());
    assert_eq!(
        set.ais[1].program.digest(),
        Program::compile(std::str::from_utf8(SIMPLE).unwrap())
            .unwrap()
            .digest()
    );
}

// Each entry stays below the per-program cap, but repeats the same ~189 KiB
// of checked sources. Compressible padding keeps the transport tiny.
fn repeated(name: &str, ais: usize, designs: usize, deferred: bool) -> Bytes {
    let entries = |kind: &str, n: usize| {
        (0..n)
            .map(|i| json!({"name":format!("{kind}{i}"),"file":format!("{kind}{i}.lua")}))
            .collect::<Vec<_>>()
    };
    let mut manifest = json!({
        "schema":1,"name":name,
        "modules":[{"name":"a","file":"a.lua"},{"name":"b","file":"b.lua"},{"name":"c","file":"c.lua"}],
        "ais":entries("bot",ais),"generators":entries("map",designs)
    });
    let entry = if deferred {
        manifest["dependencies"] = json!([{"id":"base","version":"1"}]);
        manifest["imports"] = json!({"modules":[{"from":"base","name":"public","as":"leaf"}]});
        "require('leaf') return require('a')"
    } else {
        "return require('a')"
    };
    let mut files = vec![("mod.json".to_string(), manifest.to_string())];
    for (name, source) in [
        ("a.lua", "return require('b')"),
        ("b.lua", "return require('c')"),
        ("c.lua", "return true"),
    ] {
        files.push((name.into(), format!("{source}{}", " ".repeat(63 * 1024))));
    }
    for (kind, n) in [("bot", ais), ("map", designs)] {
        for i in 0..n {
            files.push((format!("{kind}{i}.lua"), entry.into()));
        }
    }
    zip(&files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_bytes()))
        .collect::<Vec<_>>())
    .into()
}

#[test]
fn aggregate_link_budget_applies_to_scratch_installs_verified_imports_and_activation() {
    let big = repeated("Large", 16, 16, false);
    let mut work = Work::default();
    let file = pollster::block_on(work.file_info(&big)).unwrap();
    let mut list = ModLibrary::default();
    let why = pollster::block_on(Box::pin(list.import_hashed(big, file, &mut work))).unwrap_err();
    assert!(why.contains("4 MiB"), "{why}");
    assert!(list.entries.is_empty());

    let first = Arc::new(ModPackage::parse(&repeated("Bots", 12, 0, false)).unwrap());
    let second = Arc::new(ModPackage::parse(&repeated("Designs", 0, 12, false)).unwrap());
    list.add(first).unwrap();
    let why = pollster::block_on(Box::pin(list.import(
        second.archive.clone(),
        Some(&second.info()),
        &mut work,
    )))
    .unwrap_err();
    assert!(why.contains("Combined linked Lua"), "{why}");
    assert_eq!(list.entries.len(), 1);
    list.add(second).unwrap();
    assert!(list.resolve().unwrap_err().contains("Combined linked Lua"));
    list.entries[0].enabled = false;
    assert_eq!(list.resolve().unwrap().unwrap().generators.len(), 12);
}

#[test]
fn active_budget_includes_deferred_closures_before_named_overrides() {
    let source = |text: &str| format!("{text}{}", " ".repeat(63 * 1024));
    let provider = package(
        json!({
            "schema":1,"id":"helpers","name":"Helpers","version":"1",
            "modules":[{"name":"a","file":"a.lua"},{"name":"b","file":"b.lua"},{"name":"c","file":"c.lua"}],
            "exports":{"modules":["a"]}
        }),
        &[
            ("a.lua", source("return require('b')").as_bytes()),
            ("b.lua", source("return require('c')").as_bytes()),
            ("c.lua", source("return true").as_bytes()),
        ],
    );
    let mut list = ModLibrary::single(provider);
    for title in ["First", "Second"] {
        let entries = |role: &str| {
            (0..6)
                .map(|i| json!({"name":format!("{role}{i}"),"file":format!("{role}{i}.lua")}))
                .collect::<Vec<_>>()
        };
        let names = ["bot", "map"]
            .into_iter()
            .flat_map(|role| (0..6).map(move |i| format!("{role}{i}.lua")))
            .collect::<Vec<_>>();
        let consumer = package(
            json!({
                "schema":1,"name":title,"dependencies":[{"id":"helpers","version":"1"}],
                "imports":{"modules":[{"from":"helpers","name":"a","as":"common"}]},
                "ais":entries("bot"),"generators":entries("map")
            }),
            &names
                .iter()
                .map(|name| (name.as_str(), b"return require('common')".as_slice()))
                .collect::<Vec<_>>(),
        );
        list.add(consumer).unwrap();
    }
    let why = list.resolve().unwrap_err();
    assert!(why.contains("4 MiB"), "{why}");
    list.entries[1].enabled = false;
    assert_eq!(list.resolve().unwrap().unwrap().ais.len(), 6);
}

#[test]
fn imported_triggers_conflict_with_both_local_forms() {
    for local in [
        json!({"vehicle_destroyed":{"file":"a.png","rows":1,"columns":1}}),
        json!({"effects":[{"on":"destroyed","file":"a.png","rows":1,"columns":1}]}),
    ] {
        let mut m = json!({
            "schema":1,"name":"Effects","dependencies":[{"id":"helpers","version":"1"}],
            "imports":{"assets":[{"from":"helpers","name":"flash","on":"destroyed"}]}
        });
        m.as_object_mut()
            .unwrap()
            .extend(local.as_object().unwrap().clone());
        let why = error(&[
            ("mod.json", m.to_string().as_bytes()),
            ("a.png", &art::tests::png(2, 2, [255; 4])),
        ]);
        assert!(why.contains("duplicate effect trigger"), "{why}");
    }
}

#[test]
fn deferred_entries_check_private_identifiers_before_receiving_the_provider() {
    let manifest = json!({
        "schema":1,"name":"Deferred","ai":"entry.lua",
        "dependencies":[{"id":"base","version":"1"}],
        "imports":{"modules":[{"from":"base","name":"public","as":"helper"}]}
    })
    .to_string();
    let why = error(&[
        ("mod.json", manifest.as_bytes()),
        (
            "entry.lua",
            b"-- note\nlocal __glasnost_x = 1 return require('helper')",
        ),
    ]);
    assert!(
        why.contains("AI line 2") && why.contains("reserved"),
        "{why}"
    );
}

#[test]
fn auto_sort_does_not_infer_a_library_id_from_a_display_name() {
    let mut list = ModLibrary::single(package(
        json!({"schema":1,"name":"User","ai":"main.lua",
        "dependencies":[{"id":"base","version":"1"}]}),
        &[("main.lua", SIMPLE)],
    ));
    list.add(package(
        json!({"schema":1,"name":"Base","version":"1","ai":"main.lua"}),
        &[("main.lua", SIMPLE)],
    ))
    .unwrap();
    assert!(!list.sort_by_dependencies().unwrap());
    assert!(list.resolve().unwrap_err().contains("requires library"));
}

#[test]
fn standalone_validation_counts_distinct_external_exports_in_either_order() {
    let locals = (0..32)
        .map(|i| json!({"name":format!("m{i}"),"file":format!("m{i}.lua")}))
        .collect::<Vec<_>>();
    let manifest=json!({
        "schema":1,"name":"Deferred","modules":locals,"ai":"entry.lua",
        "dependencies":[{"id":"base","version":"1"}],
        "imports":{"modules":[{"from":"base","name":"public","as":"first"},{"from":"base","name":"public","as":"again"}]}
    }).to_string();
    let names = (0..32).map(|i| format!("m{i}.lua")).collect::<Vec<_>>();
    let parse = |entry: &str| {
        let mut files = vec![
            ("mod.json", manifest.as_bytes()),
            ("entry.lua", entry.as_bytes()),
        ];
        files.extend(
            names
                .iter()
                .map(|name| (name.as_str(), b"return true".as_slice())),
        );
        ModPackage::parse(&zip(&files))
    };
    let local = (0..31)
        .map(|i| format!("require('m{i}')\n"))
        .collect::<String>();
    let aliases = "require('first')\nrequire('again')\n";
    parse(&format!("{local}{aliases}")).unwrap();
    for entry in [
        format!("{local}require('m31')\n{aliases}"),
        format!("{aliases}{local}require('m31')"),
    ] {
        let why = parse(&entry).unwrap_err();
        assert!(why.contains("32 modules") && why.contains("line "), "{why}");
    }
}

#[test]
fn deferred_closures_charge_known_costs_without_double_charging_at_activation() {
    let why = ModPackage::parse(&repeated("Large", 16, 16, true)).unwrap_err();
    assert!(why.contains("4 MiB"), "{why}");
    let mut list = chain(b"return true");
    list.entries.truncate(1);
    let consumer = ModPackage::parse(&repeated("Mixed", 10, 10, true)).unwrap();
    list.add(Arc::new(consumer)).unwrap();
    let set = list.resolve().unwrap().unwrap();
    assert_eq!((set.ais.len(), set.generators.len()), (10, 10));

    let manifest=json!({
        "schema":1,"name":"Deferred","modules":[{"name":"local_data","file":"data.lua"}],"ai":"entry.lua",
        "dependencies":[{"id":"base","version":"1"}],
        "imports":{"modules":[{"from":"base","name":"public","as":"helper"}]}
    }).to_string();
    let names = format!("return {{ {} }}", "key=true,".repeat(2050));
    let why = error(&[
        ("mod.json", manifest.as_bytes()),
        (
            "entry.lua",
            b"require('helper') return require('local_data')",
        ),
        ("data.lua", names.as_bytes()),
    ]);
    assert!(
        why.contains("local_data line 1") && why.contains("constants"),
        "{why}"
    );
}

#[test]
fn shared_layers_retain_imported_effects_and_charge_every_binding() {
    use crate::settings::VfxQuality;
    let mut list = chain(b"return {n=7}");
    let consumer = list.entries.pop().unwrap();
    let inert = list.resolve().unwrap().unwrap();
    let (pres, warns) =
        layer_presentation_content(Some(&inert), &[], Pack::Free, VfxQuality::High, true);
    assert!(warns.is_empty());
    assert!(pres.legacy_effects.vehicle_destroyed.is_none());
    list.entries.push(consumer);
    let cosmetics = package(
        json!({"schema":1,"name":"Cosmetic","client_only":true,
        "vehicle_destroyed":{"file":"local.png","rows":1,"columns":1}}),
        &[("local.png", &art::tests::png(3, 3, [128; 4]))],
    );
    for check in [true, false] {
        let set = list.resolve().unwrap().unwrap();
        let shared = set.compose_shared().unwrap().unwrap();
        assert_eq!(shared.packages.len(), 3);
        let (pres, warns) = layer_presentation_content(
            Some(&shared),
            std::slice::from_ref(&cosmetics),
            Pack::Free,
            VfxQuality::High,
            check,
        );
        assert!(warns.is_empty(), "{warns:?}");
        assert_eq!(
            pres.legacy_effects.vehicle_destroyed.unwrap().logical_size,
            if check { (2, 2) } else { (3, 3) }
        );
    }
    let imports = (0..31)
        .map(
            |i| json!({"from":"middle","name":"fx.burst","on":"anim","target":format!("Spark{i}")}),
        )
        .collect::<Vec<_>>();
    list.add(package(
        json!({"schema":1,"name":"More","dependencies":[{"id":"middle","version":"2"}],
        "imports":{"assets":imports}}),
        &[],
    ))
    .unwrap();
    let set = list.resolve().unwrap().unwrap();
    let (pres, warns) = layer_presentation_content(
        Some(&set),
        &[cosmetics],
        Pack::Free,
        VfxQuality::High,
        false,
    );
    assert_eq!(
        pres.legacy_effects.vehicle_destroyed.unwrap().logical_size,
        (2, 2)
    );
    assert_eq!(pres.legacy_effects.anims.len(), 31);
    assert_eq!(warns.len(), 1);
    assert!(warns[0].contains("combined effects"), "{warns:?}");
}

#[test]
fn local_cosmetics_cannot_satisfy_an_explicit_library_dependency() {
    let mut list = ModLibrary::single(package(
        json!({"schema":1,"id":"base","name":"Cosmetic","version":"1",
            "client_only":true,"strings":"strings.json"}),
        &[(
            "strings.json",
            br#"{"schema":1,"countries":{"East":"Local"}}"#,
        )],
    ));
    list.add(package(
        json!({"schema":1,"name":"Consumer","dependencies":[{"id":"base","version":"1"}],
            "ai":"ai.lua"}),
        &[("ai.lua", b"return")],
    ))
    .unwrap();
    let why = list.resolve().unwrap_err();
    assert!(why.contains("requires library 'base'"), "{why}");
}

#[test]
fn libraries_must_be_shared() {
    let source = b"return true";
    for (fields, path) in [
        (json!({"client_only":true}), "local.lua"),
        (json!({"vfx":"fx.json"}), "local.lua"),
        (json!({"tilesets":"tile.json"}), "local.lua"),
    ] {
        let mut m = json!({"schema":1,"name":"Library","id":"library",
            "modules":[{"name":"a","file":path}],"exports":{"modules":["a"]}});
        m.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let why = error(&[("mod.json", m.to_string().as_bytes()), (path, source)]);
        assert!(
            why.contains("client_only")
                || why.to_ascii_lowercase().contains("visual")
                || why.contains("gameplay"),
            "{why}"
        );
    }
}
