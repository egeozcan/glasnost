//! Original skirmish upgrades use the ordinary layered rules and hashes.
use glasnost_rules::{Resolved, resolve::Source, resolve_ruleset};

const BASE: &str = r#"{
    "schema": 1,
    "registries": {"vehicles": ["CART","BOAT"]},
    "types": {"vehicles": {
        "CART": {"index":0,"created":"list"},
        "BOAT": {"index":1,"created":"list"}
    }},
    "sim":{"vehicles":{"CART":{"locomotor":"drive"},"BOAT":{"locomotor":"ship"}}}
}"#;
const SHOP: &str = r#"{"sim":{"general":{"upgrades":{
    "xp_per_kill":10, "tanks":["CART"], "offers":[
        {"effect":"tank_speed","cost":20,"percent":5},
        {"effect":"infantry_discount","cost":40,"percent":10}
    ]
}}}}"#;

fn resolve(layers: &[&str]) -> Result<Resolved, String> {
    let layers: Vec<_> = layers
        .iter()
        .map(|text| Source {
            layer: "test",
            file: "layer.jsonc",
            text,
        })
        .collect();
    resolve_ruleset(None, &layers).map_err(|e| e.to_string())
}

#[test]
fn upgrades_can_be_layered_and_participate_in_the_simulation_hash() {
    let base = resolve(&[BASE]).unwrap();
    let game = resolve(&[BASE, SHOP]).unwrap();
    let changed = resolve(&[
        BASE,
        SHOP,
        r#"{"sim":{"general":{"upgrades":{"xp_per_kill":15}}}}"#,
    ])
    .unwrap();
    assert!(base.ruleset.sim.general.upgrades.is_none());
    assert_eq!(
        changed.ruleset.sim.general.upgrades.unwrap().xp_per_kill,
        15
    );
    assert_ne!(base.sim_rules_hash, game.sim_rules_hash);
    assert_ne!(game.sim_rules_hash, changed.sim_rules_hash);
    let disabled = resolve(&[BASE, SHOP, r#"{"sim":{"general":{"upgrades":null}}}"#]).unwrap();
    assert!(disabled.ruleset.sim.general.upgrades.is_none());
}

#[test]
fn invalid_effects_values_and_vehicle_lists_are_rejected_after_merging() {
    for (from, to) in [
        ("tank_speed", "unlisted"),
        ("tank_speed", "infantry_discount"),
        ("20", "0"),
        ("20", "1000"),
        ("40", "-1"),
        (":5}", ":0}"),
        (":5}", ":51}"),
        ("kill\":10", "kill\":0"),
        ("kill\":10", "kill\":1000"),
        ("CART", "BOAT"),
        ("CART", "MISSING"),
        ("\"CART\"", ""),
        ("\"CART\"", "\"CART\",\"CART\""),
    ] {
        let rule = SHOP.replace(from, to);
        assert!(resolve(&[BASE, &rule]).is_err(), "accepted {rule}");
    }
    assert!(
        resolve(&[
            BASE,
            SHOP,
            r#"{"sim":{"general":{"upgrades":{"offers":[]}}}}"#
        ])
        .is_err()
    );
}
