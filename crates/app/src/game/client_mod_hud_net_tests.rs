//! Two-peer lockstep tests for declarative mod HUD choices, `#629` ModOptions,
//! `#632` mod actions, `#635` cosmetic-only isolation, delayed/stale choice
//! rejection, and snapshot rejoin (#634).
//!
//! // nocite: design: #634 two-peer lockstep HUD + options + actions + rejoin + cosmetic isolation

use super::*;
use glasnost_sim::mod_actions::{ModTarget, order};
use glasnost_sim::mod_hud::Key as HudKey;

#[test]
fn two_peer_lockstep_shared_zip_options_actions_choices_rejoin_and_cosmetic_isolation() {
    let (_rt, relay) = relay(634);
    let clock = Clock::new();

    let hud_zip = zip(&[
        (
            "mod.json",
            br#"{
                "schema": 1,
                "name": "HUD Tactics",
                "id": "hud-tactics",
                "rules": ["actions.jsonc"],
                "options": [
                    {"type": "int", "key": "bonus", "label": "Choice Bonus", "min": 10, "max": 200, "step": 10, "default": 90}
                ],
                "scripts": [
                    {"file": "hud.lua", "api_version": 2, "hud": true, "events": ["start", "mod_action"]}
                ]
            }"#,
        ),
        (
            "actions.jsonc",
            br#"{"schema":1,"mode":"patch","sim":{"general":{
                "mod_actions":{
                    "resources":[{"id":"ore","label":"Ore","initial":10,"cap":100}],
                    "actions":[
                        {"id":"pick_gold","label":"Gold Cache","choice_only":true,"kind":"ability","target":"none","effect":"custom"},
                        {"id":"pick_ore","label":"Ore Cache","choice_only":true,"kind":"ability","target":"none","effect":{"grant":{"id":"ore","amount":7}}},
                        {"id":"normal_mint","label":"Mint","kind":"ability","target":"none","cost":{"credits":10},"effect":{"grant":{"id":"ore","amount":3}}}
                    ]
                }
            }}}"#,
        ),
        (
            "hud.lua",
            br#"
for i in range(1, #game.events) do
    local ev = game.events[i]
    if ev.kind == "start" then
        game.hud.set("obj_main", {kind="objective", scope="public", label="Claim supply drop", status="active"})
        game.hud.set("wave_timer", {kind="timer", scope="public", label="Supply window", ticks=200, color="accent"})
        game.hud.set("pub_drop", {kind="choice", scope="public", label="Supply Drop", ticks=180, options={"pick_gold", "pick_ore"}})
        game.hud.set("p0_perk", {kind="choice", scope=0, label="Host Perk", ticks=180, options={"pick_gold", "pick_ore"}})
    elseif ev.kind == "mod_action" then
        if ev.choice_is_mine and ev.action_id == "pick_gold" then
            house.add_credits(ev.house, game.options.bonus)
            game.hud.set("obj_main", {kind="objective", scope="public", label="Claim supply drop", status="complete"})
        end
    end
end
"#,
        ),
    ]);

    // Client-only cosmetic ZIP (#635) loaded ONLY on Peer A.
    let cosmetic_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Cosmetic HUD Sidecar","id":"cosmetic-hud-sidecar","client_only":true,"tilesets":"tilesets.json"}"#,
        ),
        (
            "tilesets.json",
            br#"{"schema":1,"biomes":[{"id":"dusk","name":"Dusk","auto_apply_theaters":["temperate"],"ambiance":{"ground_tint":[1.1,0.9,0.9]}}]}"#,
        ),
    ]);

    // Peer A loads both the shared gameplay HUD ZIP and the client-only cosmetic sidecar.
    let mut a = player(&relay, "Ann", Some(&hud_zip));
    let mut lib = a.library.clone();
    lib.add(Arc::new(ModPackage::parse(&cosmetic_zip).unwrap()))
        .unwrap();
    a.open_mod_manager(lib);
    a.apply_mods();
    finish(&mut a);

    // Peer B has neither ZIP locally (receives only the required shared HUD ZIP).
    let mut b = player(&relay, "Bea", None);
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    agree(&mut a, &mut b, &clock, 8);

    assert_eq!(
        a.session.as_ref().unwrap().play.game.state_hash(),
        b.session.as_ref().unwrap().play.game.state_hash(),
        "cosmetic-only sidecar on Peer A must never affect simulation or HUD hashes"
    );

    // Both peers see the live public offer (offer_id = 1).
    let guest_seat = b.session.as_ref().unwrap().play.me();
    let host_seat = a.session.as_ref().unwrap().play.me();
    let guest_credits_before =
        b.session.as_ref().unwrap().play.world().houses[usize::from(guest_seat.0)].credits;

    // Peer B submits pick_gold (action_id 0) for public offer_id 1.
    b.session.as_mut().unwrap().submit_choice_action(1, 0);
    assert_eq!(b.session.as_ref().unwrap().pending_choice(), Some((1, 0)));

    let target_tick = b.session.as_ref().unwrap().play.world().tick + 24;
    agree(&mut a, &mut b, &clock, target_tick);

    // Verify public offer 1 was consumed, Peer B got +90 (from ModOptions.bonus),
    // and both peers agree on identical hashes and HUD state.
    for c in [&a, &b] {
        let s = c.session.as_ref().unwrap();
        assert!(s.pending_choice().is_none());
        let w = s.play.world();
        assert_eq!(
            w.houses[usize::from(guest_seat.0)].credits,
            guest_credits_before + 90
        );
        let hud = w.mod_hud.as_ref().unwrap();
        assert!(!hud.records.contains_key(&HudKey {
            publisher: 0,
            id: "pub_drop".into()
        }));
        assert!(hud.records.contains_key(&HudKey {
            publisher: 0,
            id: "p0_perk".into()
        }));
    }
    assert_eq!(
        a.session.as_ref().unwrap().play.game.state_hash(),
        b.session.as_ref().unwrap().play.game.state_hash()
    );

    // Stale/delayed submission for already-consumed offer 1 from Peer A is rejected cleanly!
    let host_credits_before =
        a.session.as_ref().unwrap().play.world().houses[usize::from(host_seat.0)].credits;
    a.session
        .as_mut()
        .unwrap()
        .play
        .issue(vec![order(0, None, ModTarget::Choice { offer_id: 1 })]);
    let after_stale = a.session.as_ref().unwrap().play.world().tick + 20;
    agree(&mut a, &mut b, &clock, after_stale);
    assert_eq!(
        a.session.as_ref().unwrap().play.world().houses[usize::from(host_seat.0)].credits,
        host_credits_before,
        "stale choice offer must never grant rewards"
    );

    // Snapshot / rejoin continuity: Peer A saves a snapshot, Peer B restores via replace_game,
    // and both preserve mod_hud records, last_offer_id, mod_options, and lockstep hashes.
    let snap = a.session.as_ref().unwrap().play.game.save();
    let restored = b
        .session
        .as_ref()
        .unwrap()
        .play
        .game
        .restore_snapshot(&snap)
        .expect("rejoin snapshot with mod_hud + mod_actions + mod_options");
    assert_eq!(
        restored.state_hash(),
        a.session.as_ref().unwrap().play.game.state_hash()
    );
    assert_eq!(restored.replay().mod_options.len(), 1);
    assert_eq!(
        restored.world.mod_hud.as_ref().unwrap().last_offer_id,
        a.session
            .as_ref()
            .unwrap()
            .play
            .world()
            .mod_hud
            .as_ref()
            .unwrap()
            .last_offer_id
    );
    b.session.as_mut().unwrap().replace_game(restored);
    let after_rejoin = a.session.as_ref().unwrap().play.world().tick + 16;
    agree(&mut a, &mut b, &clock, after_rejoin);
    assert!(a.net_desync().is_none());
    assert!(b.net_desync().is_none());
    assert_eq!(
        a.session.as_ref().unwrap().play.game.state_hash(),
        b.session.as_ref().unwrap().play.game.state_hash()
    );
}
