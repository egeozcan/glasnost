//! Synthetic action rules, author examples and hostile layers (#632).

use glasnost_rules::{Resolved, jsonc, mod_actions::TargetKind, resolve::Source, resolve_ruleset};
use serde_json::{Value, json};

const BASE: &str = r#"{
    "schema":1,
    "registries":{"vehicles":["Rime","Kiln","Barge"]},
    "types":{"vehicles":{
        "Rime":{"index":0,"created":"list"},
        "Kiln":{"index":1,"created":"list"},
        "Barge":{"index":2,"created":"list"}
    }},
    "sim":{"general":{},"vehicles":{
        "Rime":{"locomotor":"drive"},"Kiln":{"locomotor":"hover"},"Barge":{"locomotor":"ship"}
    }}
}"#;

fn layers(patches: &[&str]) -> Result<Resolved, String> {
    let sources: Vec<_> = std::iter::once(BASE)
        .chain(patches.iter().copied())
        .map(|text| Source {
            layer: "test",
            file: "signals.jsonc",
            text,
        })
        .collect();
    resolve_ruleset(None, &sources).map_err(|e| e.to_string())
}

fn patch(defs: &Value) -> String {
    json!({"sim":{"general":{"mod_actions":defs}}}).to_string()
}

fn check(defs: &Value) -> Result<Resolved, String> {
    layers(&[&patch(defs)])
}

fn doctrine(id: &str) -> Value {
    json!({"id":id,"label":"Tip","kind":"doctrine","target":"none","effect":"custom"})
}

fn scan() -> Value {
    json!({"id":"scan","label":"Scan","kind":"ability","target":"cell","effect":{"reveal":{"radius":1}}})
}

#[test]
fn guide_patch_resolves_and_later_arrays_replace_in_compact_id_order() {
    // The app consumes the patch mode before sending the tree to the resolver.
    let guide = include_str!("../../../../docs/game/mod-actions.md");
    let text = guide
        .split_once("```jsonc\n")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let node = jsonc::parse(text).unwrap();
    assert_eq!(node.get("mode").unwrap().as_str(), Some("patch"));
    let first = jsonc::write(&jsonc::object([(
        "sim".into(),
        node.get("sim").unwrap().clone(),
    )]));
    let game = layers(&[&first]).unwrap();
    let defs = game.ruleset.sim.general.mod_actions.as_ref().unwrap();
    assert_eq!(defs.actions[3].id, "scan");
    assert_eq!(defs.actions[4].target, TargetKind::SelfActor);
    assert_eq!(defs.resources[0].id, "signal");

    let mut reordered = defs.clone();
    reordered.actions.swap(0, 3);
    // Keep omitted defaults absent so order is the only hash difference.
    let mut raw: Value = glasnost_rules::de::from_node(&node).unwrap();
    let list = &mut raw["sim"]["general"]["mod_actions"]["actions"];
    list.as_array_mut().unwrap().swap(0, 3);
    let next = patch(&json!({"actions":list}));
    let second = layers(&[&first, &next]).unwrap();
    assert_eq!(
        second.ruleset.sim.general.mod_actions.as_ref(),
        Some(&reordered)
    );
    assert_ne!(second.sim_rules_hash, game.sim_rules_hash);
    let renamed = first.replace("Scout scan", "Another label");
    assert_ne!(
        layers(&[&renamed]).unwrap().sim_rules_hash,
        game.sim_rules_hash
    );
    let missing = patch(&json!({"resources":[]}));
    assert!(
        layers(&[&first, &missing])
            .unwrap_err()
            .contains("resource")
    );
    let replacement = patch(&json!({"actions":[scan()]}));
    let last = layers(&[&first, &missing, &replacement]).unwrap();
    let defs = last.ruleset.sim.general.mod_actions.unwrap();
    assert_eq!(defs.actions.len(), 1);
    assert!(defs.resources.is_empty());
    assert!(layers(&[&first, &patch(&json!({"actions":{"+":[scan()]}}))]).is_err());
    let base = layers(&[]).unwrap();
    assert!(base.ruleset.sim.general.mod_actions.is_none());
    assert_eq!(
        base.sim_rules_hash,
        layers(&[&first, &patch(&Value::Null)])
            .unwrap()
            .sim_rules_hash
    );
}

#[test]
fn graph_handles_forward_diamonds_cycles_and_indirect_branch_conflicts() {
    let mut defs =
        json!({"actions":[doctrine("tip"),doctrine("left"),doctrine("right"),doctrine("base")]});
    let a = &mut defs["actions"];
    a[0]["requires"] = json!(["left", "right"]);
    a[1]["requires"] = json!(["base"]);
    a[2]["requires"] = json!(["base"]);
    a[3]["exclusive_group"] = json!("research");
    check(&defs).unwrap();
    for (i, parents) in [
        (0, json!(["tip"])),
        (3, json!(["tip"])),
        (0, json!(["left", "left"])),
        (0, json!(["missing"])),
    ] {
        let mut bad = defs.clone();
        bad["actions"][i]["requires"] = parents;
        assert!(check(&bad).unwrap_err().contains("requires"));
    }
    for i in [0, 1] {
        let mut bad = defs.clone();
        bad["actions"][i]["exclusive_group"] = json!("research");
        assert!(check(&bad).unwrap_err().contains("exclusive"));
    }
    defs["actions"][1]["exclusive_group"] = json!("branch");
    defs["actions"][2]["exclusive_group"] = json!("branch");
    assert!(check(&defs).unwrap_err().contains("exclusive"));
    defs["actions"][0]["requires"] = json!(["left"]);
    check(&defs).unwrap();
    defs["actions"][1]["kind"] = json!("ability");
    defs["actions"][1]
        .as_object_mut()
        .unwrap()
        .remove("exclusive_group");
    assert!(check(&defs).unwrap_err().contains("doctrine"));
}

#[test]
fn highest_bit_and_list_bounds() {
    let mut actions = Vec::new();
    for i in 0..64 {
        let mut a = doctrine(&format!("a{i}"));
        if i < 63 {
            a["requires"] = json!([format!("a{}", i + 1)]);
        }
        actions.push(a);
    }
    let mut defs = json!({"actions":actions});
    check(&defs).unwrap();
    defs["actions"][63]["requires"] = json!(["a0"]);
    assert!(check(&defs).unwrap_err().contains("cyclic"));
    actions.push(doctrine("more"));
    assert!(check(&json!({"actions":actions})).is_err());
    assert!(check(&json!({"actions":[]})).is_err());
    let resources: Vec<_> = (0..9)
        .map(|i| json!({"id":format!("r{i}"),"label":"R","cap":1}))
        .collect();
    assert!(check(&json!({"actions":[scan()],"resources":resources})).is_err());
    let mut a = scan();
    a["actors"] = json!(vec![json!({"kind":"vehicle","type":"Rime"}); 17]);
    a["range"] = json!(3);
    assert!(check(&json!({"actions":[a]})).unwrap_err().contains("16"));
}

#[test]
fn bounds_and_compatibility_are_strict() {
    // spec: S-0409 claim 6 (radius 1–10)
    let mut a = scan();
    a["effect"]["reveal"]["radius"] = json!(10);
    a["cooldown_ticks"] = json!(1_000_000);
    a["charges"] = json!(255);
    a["label"] = json!("L".repeat(32));
    a["tooltip"] = json!("T".repeat(128));
    a["hotkey"] = json!("s");
    a["icon"] = json!(vec!["101010101010"; 10]);
    a["cost"] = json!({"credits":1_000_000_000});
    check(&json!({"actions":[a]})).unwrap();
    for (field, value) in [
        ("extra", json!(true)),
        ("id", json!("9x")),
        ("id", json!("A")),
        ("id", json!("a".repeat(33))),
        ("id", json!("a.b")),
        ("label", json!("")),
        ("label", json!("x".repeat(33))),
        ("label", json!("\n")),
        ("tooltip", json!("ç")),
        ("tooltip", json!("t".repeat(129))),
        ("hotkey", json!("S")),
        ("hotkey", json!("sd")),
        ("icon", json!(["0"])),
        ("icon", json!(vec!["00000000000x"; 10])),
        ("actors", json!([])),
        ("cooldown_ticks", json!(1_000_001)),
        ("cooldown_ticks", json!(-1)),
        ("charges", json!(0)),
        ("charges", json!(256)),
        ("range", json!(1)),
        ("relation", json!("enemy")),
        ("exclusive_group", json!("choice")),
        ("target", json!("none")),
        ("target", json!("self")),
        ("cost", json!({"credits":0})),
        ("cost", json!({"credits":1_000_000_001})),
        ("cost", json!({"credits":1,"xp":2})),
        ("cost", json!({"xp":2})),
        ("effect", json!({"reveal":{"radius":0}})),
        ("effect", json!({"reveal":{"radius":11}})),
        ("effect", json!({"reveal":{"radius":1,"extra":1}})),
        ("effect", json!({"weapon":{"name":"missing"}})),
        ("effect", json!({"grant":{"id":"unknown","amount":7}})),
        (
            "effect",
            json!({"spawn":{"unit":{"kind":"infantry","type":"Rime"}}}),
        ),
    ] {
        let mut bad = a.clone();
        bad[field] = value;
        assert!(check(&json!({"actions":[bad]})).is_err(), "accepted {bad}");
    }
    let mut other = a.clone();
    other["id"] = json!("different");
    assert!(
        check(&json!({"actions":[a, other]}))
            .unwrap_err()
            .contains("hotkey")
    );
    assert!(
        check(&json!({"actions":[scan(),scan()]}))
            .unwrap_err()
            .contains("duplicate")
    );
    let huge = "z".repeat(10000);
    a["id"] = json!(huge);
    assert!(check(&json!({"actions":[a]})).unwrap_err().len() < 200);
    a["effect"] = json!(huge);
    assert!(check(&json!({"actions":[a]})).unwrap_err().len() < 200);
}

#[test]
fn actor_targets_and_modifier_selectors() {
    let ty = json!({"kind":"vehicle","type":"Rime"});
    let mut a = json!({"id":"fix","label":"Fix","kind":"ability","actors":[ty],"target":"unit",
        "relation":"own","range":512,"effect":{"heal":{"amount":7}}});
    check(&json!({"actions":[a]})).unwrap();
    for (field, value) in [
        ("range", json!(513)),
        ("range", Value::Null),
        ("relation", Value::Null),
        ("relation", json!("enemy")),
        ("actors", json!([ty, ty])),
        ("effect", json!({"heal":{"amount":0}})),
        ("kind", json!("doctrine")),
    ] {
        let mut bad = a.clone();
        bad[field] = value;
        assert!(check(&json!({"actions":[bad]})).is_err(), "accepted {bad}");
    }
    a = doctrine("rush");
    a["effect"] = json!({"speed":{"types":[ty],"percent":50}});
    check(&json!({"actions":[a]})).unwrap();
    for effect in [
        json!({"speed":{"types":[ty,ty],"percent":2}}),
        json!({"speed":{"types":[{"kind":"vehicle","type":"Barge"}],"percent":2}}),
        json!({"speed":{"types":[ty],"percent":0}}),
        json!({"firepower":{"types":[ty],"percent":51}}),
        json!({"discount":{"types":[ty],"kind":"vehicle","percent":5}}),
        json!({"discount":{"percent":5}}),
    ] {
        a["effect"] = effect;
        assert!(check(&json!({"actions":[a]})).is_err());
    }
}

#[test]
fn budgets_and_legacy_xp_sources() {
    let mut a = scan();
    a["cost"] = json!({"resource":{"id":"ore","amount":5}});
    let mut defs =
        json!({"resources":[{"id":"ore","label":"Ore","initial":5,"cap":5}],"actions":[a]});
    check(&defs).unwrap();
    for (key, value) in [
        ("initial", 6),
        ("cap", 4),
        ("per_enemy_kill", 1_000_000_001),
    ] {
        let mut bad = defs.clone();
        bad["resources"][0][key] = json!(value);
        assert!(check(&bad).is_err());
    }
    defs["resources"][0]["initial"] = json!(0);
    defs["resources"][0]["cap"] = json!(4);
    assert!(check(&defs).unwrap_err().contains("cost exceeds"));
    defs["actions"][0]["cost"] = json!({"xp":1});
    let legacy = r#"{"sim":{"general":{"upgrades":{"xp_per_kill":6,
        "offers":[{"effect":"infantry_discount","cost":1,"percent":2}]}}}}"#;
    layers(&[legacy, &patch(&defs)]).unwrap();
    defs["xp_per_kill"] = json!(6);
    layers(&[legacy, &patch(&defs)]).unwrap();
    defs["xp_per_kill"] = json!(7);
    assert!(
        layers(&[legacy, &patch(&defs)])
            .unwrap_err()
            .contains("matching")
    );
    for n in [0, 1000] {
        defs["xp_per_kill"] = json!(n);
        assert!(check(&defs).is_err());
    }
}

#[test]
fn schema_advertises_the_same_sizes_and_sight_range() {
    // spec: S-0409 claim 6. Other limits are design #632.
    let schema: Value = serde_json::from_str(&glasnost_rules::schema::json_schema()).unwrap();
    let defs = &schema["$defs"];
    assert_eq!(defs["ModActions"]["additionalProperties"], false);
    let list = &defs["ModActions"]["properties"];
    assert_eq!(list["actions"]["minItems"], 1);
    assert_eq!(list["actions"]["maxItems"], 64);
    assert_eq!(list["resources"]["maxItems"], 8);
    let fields = &defs["Action"]["properties"];
    assert_eq!(fields["choice_only"]["type"], "boolean");
    assert_eq!(fields["actors"]["maxItems"], 16);
    assert_eq!(fields["requires"]["maxItems"], 8);
    assert_eq!(fields["icon"]["maxItems"], 10);
    assert_eq!(fields["icon"]["items"]["pattern"], "^[01]{12}$");
    let effects = defs["Effect"]["oneOf"].as_array().unwrap();
    let reveal = effects
        .iter()
        .find_map(|v| v["properties"].get("reveal"))
        .unwrap();
    let radius = &reveal["properties"]["radius"];
    assert_eq!(radius["minimum"], 1);
    assert_eq!(radius["maximum"], 10);
}

#[test]
fn choice_only_validation_and_serialization() {
    // nocite: design: #634 choice_only actions must be global, untargeted, hotkey-free,
    // and serialize omitting default false.
    let mut perk = doctrine("perk");
    perk["choice_only"] = json!(true);
    let mut repeat = json!({
        "id": "bonus",
        "label": "Bonus",
        "kind": "ability",
        "choice_only": true,
        "target": "none",
        "effect": "custom"
    });
    let ordinary = doctrine("ordinary");
    let resolved = check(&json!({"actions": [perk.clone(), repeat.clone(), ordinary]})).unwrap();
    let defs = resolved.ruleset.sim.general.mod_actions.as_ref().unwrap();
    assert!(defs.actions[0].choice_only);
    assert!(defs.actions[1].choice_only);
    assert!(!defs.actions[2].choice_only);

    // Serialization omits choice_only when false and preserves it when true.
    let ser_true = serde_json::to_value(&defs.actions[0]).unwrap();
    assert_eq!(ser_true.get("choice_only"), Some(&json!(true)));
    let ser_false = serde_json::to_value(&defs.actions[2]).unwrap();
    assert_eq!(ser_false.get("choice_only"), None);

    // Reject choice_only with hotkey.
    let mut with_hotkey = perk.clone();
    with_hotkey["hotkey"] = json!("p");
    assert!(
        check(&json!({"actions": [with_hotkey]}))
            .unwrap_err()
            .contains("choice_only")
    );

    // Reject choice_only with non-empty actors.
    let mut with_actor = repeat.clone();
    with_actor["actors"] = json!([{"kind": "vehicle", "type": "Rime"}]);
    assert!(
        check(&json!({"actions": [with_actor]}))
            .unwrap_err()
            .contains("choice_only")
    );

    // Reject choice_only with cell, unit, or self targets.
    repeat["target"] = json!("cell");
    repeat["effect"] = json!({"reveal": {"radius": 1}});
    assert!(
        check(&json!({"actions": [repeat.clone()]}))
            .unwrap_err()
            .contains("choice_only")
    );

    let mut unit_target = json!({
        "id": "u",
        "label": "U",
        "kind": "ability",
        "choice_only": true,
        "target": "unit",
        "relation": "own",
        "effect": {"heal": {"amount": 5}}
    });
    assert!(
        check(&json!({"actions": [unit_target.clone()]}))
            .unwrap_err()
            .contains("choice_only")
    );

    unit_target["target"] = json!("self");
    unit_target["actors"] = json!([{"kind": "vehicle", "type": "Rime"}]);
    unit_target.as_object_mut().unwrap().remove("relation");
    assert!(
        check(&json!({"actions": [unit_target]}))
            .unwrap_err()
            .contains("choice_only")
    );
}
