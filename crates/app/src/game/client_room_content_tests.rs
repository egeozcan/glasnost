//! Two full clients and a real relay. Exercise the same package and job
//! paths as the desktop menus, with a tiny synthetic install.

use super::super::generation_tests::{files_with_rules, finish, press};
use super::*;
use crate::game::mod_package::tests::{tiny, zip};
use crate::game::session::{MapOrigin, content_hash};

#[path = "client_room_demo_tests.rs"]
mod demos;

// spec: S-0009, S-0412, S-0701. A base vehicle keeps every seat in play.
// The base sound table has a known cue that can be checked after a join.
const BASE: &str = "[General]\nBaseUnit=Cart\n[VehicleTypes]\n0=Cart\n[Cart]\nOwner=East,West\nStrength=50\nCost=100\n[AudioVisual]\nSellSound=TestChime\n[MultiplayerDialogSettings]\nBases=yes\n";

fn player(relay: &Relay, name: &str, package: Option<&[u8]>) -> Client {
    player_with_files(relay, name, package, files_with_rules(BASE))
}

fn player_with_files(
    relay: &Relay,
    name: &str,
    package: Option<&[u8]>,
    files: Vec<PickedFile>,
) -> Client {
    let mut c = Client::new();
    c.direct = None;
    c.cpu_map = false;
    c.resize((960, 600));
    c.mount(files);
    c.startup_mod = package.map(|z| ModLibrary::single(Arc::new(ModPackage::parse(z).unwrap())));
    finish(&mut c);
    assert_eq!(c.active_mod().is_some(), package.is_some(), "{}", c.status);
    c.netform.relay = format!("ws://{}/", relay.addr);
    c.netform.name = name.into();
    c
}

/// Mount the same bytes under a second listing so the replay loader can
/// actually read the installed file when it prefers that source.
fn player_with_alias(
    relay: &Relay,
    name: &str,
    package: &[u8],
    bytes: &[u8],
    label: &str,
) -> Client {
    use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::MemSource;
    use std::rc::Rc;

    let mut files = files_with_rules(BASE);
    let archive = MixWriter {
        layout: WriteLayout::Plain,
        files: vec![(id_hash("copy.map"), bytes.to_vec())],
    };
    files.push(PickedFile {
        path: "expandmd01.mix".into(),
        source: Rc::new(MemSource(archive.write())),
    });
    let mut c = player_with_files(relay, name, Some(package), files);
    let install = c.install.as_mut().unwrap();
    let hash = content_hash(bytes);
    let row = install.map_hashes.iter().position(|h| h == &hash).unwrap();
    install.maps[row].1.label = label.into();
    c
}

fn map_biomes() -> Vec<u8> {
    zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Seasons","client_only":true,"tilesets":"tilesets.json"}"#,
        ),
        (
            "tilesets.json",
            br#"{"schema":1,"biomes":[{"id":"frost","name":"Frost"},{"id":"ash","name":"Ash"}],
                "map_bindings":{"Mod North":"frost","Mod Copy":"ash","Generated map":"frost"}}"#,
        ),
    ])
}

fn example() -> Vec<u8> {
    water(false)
}

fn water(options: bool) -> Vec<u8> {
    let mut extra = vec![0; 320_000];
    Fake(321).fill(&mut extra);
    let mut manifest = serde_json::json!({"schema":1,"name":"High Water","ai":"bot.lua",
            "maps":[{"name":"Lagoon","file":"a.map"}],
            "rules":["patch.jsonc"],
            "scripts":[{"file":"effect.lua","events":["start"],"units":true},
                       {"file":"check.lua","every":1,"units":true}]});
    if options {
        manifest["options"] = serde_json::json!([
            {"key":"tide","type":"bool","label":"High tide","default":false}
        ]);
    }
    let z = zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        (
            "patch.jsonc",
            br#"{"schema":1,"mode":"patch","sim":{
                "vehicles":{"Cart":{"cost":101}},
                "weapons":{"Flare":{"$new":true,"damage":47}}
            }}"#,
        ),
        ("bot.lua", b"memory.decisions = (memory.decisions or 0) + 1"),
        ("effect.lua", b"unit.set_health(game.units[1], 40)"),
        (
            "check.lua",
            b"if game.units[1].health ~= 40 then missing() end",
        ),
        ("a.map", tiny().text().as_bytes()),
        ("extra.bin", &extra),
    ]);
    assert!(z.len() > glasnost_net::lobby::content::WINDOW_BYTES as usize);
    z
}

// A later patch depends on the first ZIP and has a fresh script sharing
// both a filename and a memory key with other programs. A disabled archive
// sits between them in the host's list and must never reach the room.
fn add_tide(c: &mut Client, program: &[u8]) {
    let private = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Private","ai":"bot.lua"}"#,
        ),
        ("bot.lua", b"missing()"),
        ("notes", b"keep local"),
    ]);
    let tide = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Tide","rules":["patch.jsonc"],
            "scripts":[{"file":"effect.lua","api_version":2,"every":1,"units":true}]}"#,
        ),
        (
            "patch.jsonc",
            br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Flare":{"damage":71}}}}"#,
        ),
        ("effect.lua", program),
    ]);
    let mut list = c.library.clone();
    list.add(Arc::new(ModPackage::parse(&private).unwrap()))
        .unwrap();
    list.entries[1].enabled = false;
    list.add(Arc::new(ModPackage::parse(&tide).unwrap()))
        .unwrap();
    c.open_mod_manager(list);
    c.apply_mods();
    finish(c);
    assert_eq!(c.library.entries.len(), 3);
    assert_eq!(c.active_mod().unwrap().packages.len(), 2);
}

fn check_order(c: &Client) {
    let links = &c.match_package().unwrap().packages;
    assert_eq!(
        links.iter().map(|p| p.name()).collect::<Vec<_>>(),
        ["High Water", "Tide"]
    );
    let play = &c.session.as_ref().unwrap().play;
    assert_eq!(play.game.world.rules().weapons["Flare"].damage, Some(71));
    assert_eq!(play.script_sources[2], ("Tide".to_owned(), 1));
    assert_eq!(play.game.gameplay_script_count(), 3);
}

fn generate(c: &mut Client) -> String {
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    press(c, GenHit::Open);
    press(c, GenHit::Use);
    let hash = content_hash(&c.generation.selected.as_ref().expect("map").map.bytes);
    c.setup_press(SetupHit::Back);
    hash
}

fn host(c: &mut Client, clock: &Clock, layout: bool) {
    press_menu(c, MenuHit::Multiplayer);
    press_net(c, NetHit::Host);
    assert!(!c.networked());
    press_net(c, NetHit::Share { layout });
    assert!(c.networked(), "{:?}", c.net_status);
    pump(clock, &mut [c], "the shared room", |c| {
        c[0].room_code().is_some()
    });
}

fn ask(a: &mut Client, b: &mut Client, clock: &Clock) {
    if b.shell.screen == Screen::Menu {
        press_menu(b, MenuHit::Multiplayer);
    }
    b.netform.code = a.room_code().unwrap().to_owned();
    press_net(b, NetHit::Join);
    pump(clock, &mut [a, b], "the offer", |c| {
        assert!(c[1].networked(), "{:?}", c[1].net_status);
        c[1].sharing_stage().is_some()
    });
    let _ = b.frame();
    assert!(b.net_targets.rect_of(&NetHit::Accept).is_some());
    assert_eq!(a.room().unwrap().members.len(), 1);
    check_host_start(a, false);
}

fn check_host_start(a: &mut Client, enabled: bool) {
    let original = a.size;
    for size in [(360, 700), original] {
        a.resize(size);
        let _ = a.frame();
        assert_eq!(
            a.setup_targets.rect_of(&SetupHit::Start_).is_some(),
            enabled,
            "host Start at {size:?}"
        );
    }
}

fn accept(a: &mut Client, b: &mut Client, clock: &Clock) {
    press_net(b, NetHit::Accept);
    pump(clock, &mut [a, b], "a verified guest", |c| {
        assert!(c[1].networked(), "{:?}", c[1].net_status);
        c.iter()
            .all(|c| c.room().is_some_and(|r| r.members.len() == 2))
    });
    assert!(a.room().unwrap().content.is_some());
    assert_eq!(a.room().unwrap().content, b.room().unwrap().content);
    check_host_start(a, false);
}

fn begin(a: &mut Client, b: &mut Client, clock: &Clock) {
    press_room(b, SetupHit::Start_);
    pump(clock, &mut [a, b], "ready", |c| {
        let r = c[0].room().unwrap();
        r.members.iter().all(|m| m.ready || m.id == r.host)
    });
    check_host_start(a, true);
    press_room(a, SetupHit::Start_);
    pump(clock, &mut [a, b], "lockstep", |c| {
        for p in c {
            assert!(p.networked(), "{:?} {}", p.net_status, p.status);
        }
        c.iter()
            .all(|p| p.lockstep().is_some_and(|ls| ls.phase() == Phase::Running))
    });
}

fn agree(a: &mut Client, b: &mut Client, clock: &Clock, after: i32) {
    let mut states = [BTreeMap::new(), BTreeMap::new()];
    pump_seen(
        clock,
        &mut [a, b],
        "matching scripted games",
        |k, c| {
            assert!(
                c.networked() && c.net_desync().is_none(),
                "{:?} {:?}",
                c.net_banner(),
                c.net_status
            );
            let g = &c.session.as_ref().unwrap().play.game;
            assert_eq!(g.lua_faults().count(), 0);
            assert_eq!(g.gameplay_faults().count(), 0);
            if g.world.tick >= after {
                states[k]
                    .entry(g.world.tick)
                    .or_insert_with(|| g.state_hash());
            }
        },
        |cs| cs.iter().all(|c| tick_of(c) >= after + 12),
    );
    let mut n = 0;
    for (tick, hash) in &states[0] {
        if let Some(other) = states[1].get(tick) {
            assert_eq!(hash, other, "tick {tick}");
            n += 1;
        }
    }
    assert!(n > 0);
}

#[test]
fn a_new_guest_plays_the_generated_layout_with_mod_ai_and_gameplay_then_serves_a_cold_host() {
    let (_rt, relay) = relay(310);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", Some(&example()));
    // The first ZIP still runs v1 scripts. The second keeps a v2 draw in
    // both script memory and the world, including across the cold rejoin.
    add_tide(
        &mut a,
        br#"
        local cart = game.units[1]
        if game.tick == 1 then memory.decisions = { tick = 0 } end
        local previous = memory.decisions
        if previous.tick ~= game.tick - 1 or unit.get_tag(cart, "draw") ~= previous.draw then
            missing_previous_draw()
        end
        previous.tick = game.tick
        previous.draw = game.rand_int(1, 1000000)
        unit.set_tag(cart, "draw", previous.draw)
        "#,
    );
    let mut b = player(&relay, "Bea", None);
    let layout = generate(&mut a);
    host(&mut a, &clock, true);
    assert_eq!(a.room().unwrap().map.hash, layout);
    ask(&mut a, &mut b, &clock);
    let text = b.frame().0.texts().join(" ");
    assert!(
        text.contains("1. High Water")
            && text.contains("2. Tide")
            && !text.contains("Private")
            && text.contains("Gameplay #3")
            && text.contains("Gameplay #1-2")
            && text.contains("all sides")
            && text.contains("AI")
            && text.contains("Generated map"),
        "{text}"
    );
    accept(&mut a, &mut b, &clock);
    assert!(b.active_mod().is_none() && b.generation.selected.is_none());
    // spec: S-0703 Edge cases. Music diagnostics must hide imported
    // identifiers for a shared rules patch on an otherwise stock install.
    assert!(b.rule_files.is_empty() && !b.match_rules().is_empty());
    a.room_press(SetupHit::Kind(2, -1));
    pump(&clock, &mut [&mut a, &mut b], "computer", |c| {
        // The guest can see the AI while the host still sees a closed slot.
        c.iter()
            .all(|p| p.room().unwrap().setup.slots[2].kind == SlotKind::Ai)
    });
    // On a phone the script selector starts below the visible controls.
    // Reach it by keyboard, then actually use the selected Lua opponent.
    let original = a.size;
    a.resize((360, 600));
    let _ = a.frame();
    let script = SetupHit::Script(2, 1);
    assert!(a.setup_targets.rect_of(&script).is_none());
    assert!(a.setup_focus.set(&a.setup_targets, &SetupHit::Start(2, 1)));
    access_tests::key(&mut a, Key::Tab);
    assert_eq!(a.setup_focus.target(&a.setup_targets), Some(script));
    let rect = a.setup_focus.rect(&a.setup_targets).unwrap();
    assert_eq!(rect.intersect(&a.scroll_metrics.viewport), rect);
    access_tests::key(&mut a, Key::Left);
    pump(&clock, &mut [&mut a, &mut b], "Lua", |c| {
        c.iter()
            .all(|p| p.room().unwrap().setup.slots[2].ai.script == glasnost_ai::lua::ID)
    });
    assert!(a.frame().0.texts().contains(&"Mod Lua"));
    a.resize(original);
    for c in [&mut a, &mut b] {
        let text = c.frame().0.texts().join(" ");
        assert!(
            text.contains("Mod Lua") && text.contains("2 mods"),
            "{text}"
        );
    }
    begin(&mut a, &mut b, &clock);
    for p in [&a, &b] {
        let s = p.session.as_ref().unwrap();
        assert_eq!(s.map_id, layout);
        let g = &s.play.game;
        check_order(p);
        assert!(g.replay().rules_hash.contains(":lua:"));
    }
    agree(&mut a, &mut b, &clock, 10);
    let kept = a.settings.rejoin.clone().unwrap();
    assert!(kept.content.is_some());
    drop(a);
    pump(&clock, &mut [&mut b], "disconnect", |c| {
        notice(c[0], |s| s.starts_with("Ann left the game"))
    });
    let mut a = player(&relay, "Ann", None);
    a.settings.rejoin = Some(kept);
    press_menu(&mut a, MenuHit::Multiplayer);
    press_net(&mut a, NetHit::Reconnect);
    pump(&clock, &mut [&mut a, &mut b], "reconnected host", |c| {
        assert!(c[0].networked(), "{:?} {}", c[0].net_status, c[0].status);
        notice(c[0], |s| s == "You are back in the game.")
    });
    assert_eq!(
        a.session
            .as_ref()
            .unwrap()
            .play
            .game
            .gameplay_script_count(),
        3
    );
    check_order(&a);
    let after = tick_of(&a) + 5;
    agree(&mut a, &mut b, &clock, after);
    for c in [&a, &b] {
        let world = &c.session.as_ref().unwrap().play.game.world;
        let tags = &world.gameplay_ext.as_ref().expect("v2 world state").tags;
        assert!(tags.values().any(|t| t.contains_key("draw")));
    }
    assert!(a.active_mod().is_none());
}

#[test]
fn correcting_the_install_after_a_cold_reconnect_keeps_the_ticket_and_zip() {
    // The ZIP loads on this base, but its patch leaves different unit rules.
    retry_with_original_folder(&BASE.replace("Strength=50", "Strength=51"), "Rules differ");
}

#[test]
fn a_missing_unit_in_the_patch_base_does_not_cost_another_download() {
    // The ZIP is intact, but the patch references a unit missing from this base.
    retry_with_original_folder(&BASE.replace("Cart", "Wagon"), "unknown ID");
}

fn retry_with_original_folder(other: &str, expected: &str) {
    let (_rt, relay) = relay(329);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", Some(&example()));
    let mut b = player(&relay, "Bea", None);
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    let saved = b.settings.rejoin.clone().unwrap();
    drop(b);
    pump(&clock, &mut [&mut a], "guest disconnected", |c| {
        notice(c[0], |s| s.starts_with("Bea left the game"))
    });

    let mut b = player(&relay, "Bea", None);
    b.mount(files_with_rules(other));
    finish(&mut b);
    b.settings.rejoin = Some(saved.clone());
    press_menu(&mut b, MenuHit::Multiplayer);
    press_net(&mut b, NetHit::Reconnect);
    pump(&clock, &mut [&mut a, &mut b], "wrong base", |c| {
        assert!(c[1].session.is_none());
        !c[1].networked()
    });
    assert_eq!(
        b.settings.rejoin.as_ref(),
        Some(&saved),
        "{:?}",
        b.net_status
    );
    assert!(b.net_status.0.contains(expected), "{:?}", b.net_status);
    let reason = b.net_status.0.clone();
    let rendered = b.frame().0.texts().concat();
    assert!(rendered.contains(&reason), "{rendered:?} lacks {reason:?}");
    assert!(b.rejoin_content.is_some(), "{:?}", b.net_status);
    assert!(b.net_status.0.contains("game folder"), "{:?}", b.net_status);

    press_net(&mut b, NetHit::Back);
    b.mount(files_with_rules(BASE));
    finish(&mut b);
    press_menu(&mut b, MenuHit::Multiplayer);
    press_net(&mut b, NetHit::Reconnect);
    pump(&clock, &mut [&mut a, &mut b], "corrected base", |c| {
        assert!(c[1].networked(), "{:?}", c[1].net_status);
        assert!(!matches!(
            c[1].sharing_stage(),
            Some(glasnost_ui::netmenu::share::Stage::Receiving(_))
        ));
        notice(c[1], |s| s == "You are back in the game.")
    });
    let after = tick_of(&b) + 5;
    agree(&mut a, &mut b, &clock, after);
}

// spec: S-0412. An unrelated mod can inherit a valid starting value
// outside the slider. Keep that value until the host edits the slider.
#[test]
fn a_shared_room_preserves_inherited_defaults_outside_the_sliders() {
    let (_rt, relay) = relay(330);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", None);
    a.mount(files_with_rules(&format!(
        "{BASE}UnitCount=0\nMinUnitCount=1\nMoney=12000\nMaxMoney=10000\n"
    )));
    a.startup_mod = Some(ModLibrary::single(Arc::new(
        ModPackage::parse(&example()).unwrap(),
    )));
    finish(&mut a);
    let rules = &a.install.as_ref().unwrap().setup;
    assert_eq!((rules.money, rules.units), (12000, 0));
    assert_eq!((rules.money_range.1, rules.units_range.0), (10000, 1));
    press_menu(&mut a, MenuHit::Multiplayer);
    press_net(&mut a, NetHit::Host);
    press_net(&mut a, NetHit::Share { layout: false });
    pump(&clock, &mut [&mut a], "inherited defaults", |c| {
        assert!(c[0].networked(), "{:?}", c[0].net_status);
        c[0].room().is_some()
    });
    let view = a.room().unwrap();
    assert_eq!((view.setup.credits, view.setup.units), (12000, 0));
    assert_eq!((view.offered.credits.1, view.offered.units.0), (10000, 1));
    let fixes = view.setup.fixes;
    a.room_press(SetupHit::Fixes);
    pump(&clock, &mut [&mut a], "unrelated edit", |c| {
        c[0].room().unwrap().setup.fixes != fixes
    });
    let s = &a.room().unwrap().setup;
    assert_eq!((s.credits, s.units), (12000, 0));
    a.room_press(SetupHit::Units(1));
    pump(&clock, &mut [&mut a], "unit slider", |c| {
        c[0].room().unwrap().setup.units == 1
    });
    a.room_press(SetupHit::Credits(-1));
    pump(&clock, &mut [&mut a], "money slider", |c| {
        c[0].room().unwrap().setup.credits == 10000
    });
}

#[test]
fn decline_cancel_leave_and_host_succession_do_not_replace_local_content() {
    let (_rt, relay) = relay(311);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", Some(&example()));
    add_tide(&mut a, b"memory.decisions = (memory.decisions or 0) + 1");
    let mut b = player(
        &relay,
        "Bea",
        Some(&zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Local","ai":"private.lua"}"#,
            ),
            ("private.lua", b"missing()"),
        ])),
    );
    let local = b.package.clone().unwrap();
    let before = b.install.as_ref().unwrap().rules_hash.clone();
    let prior = generate(&mut b);
    let unchanged = |b: &Client| {
        assert!(Arc::ptr_eq(&local, b.package.as_ref().unwrap()));
        assert_eq!(b.install.as_ref().unwrap().rules_hash, before);
        assert_eq!(
            content_hash(&b.generation.selected.as_ref().unwrap().map.bytes),
            prior
        );
    };
    host(&mut a, &clock, false);
    assert!(a.room().unwrap().map.label.contains("Lagoon"));
    ask(&mut a, &mut b, &clock);
    press_net(&mut b, NetHit::Back);
    unchanged(&b);
    ask(&mut a, &mut b, &clock);
    press_net(&mut b, NetHit::Accept);
    press_net(&mut b, NetHit::Back);
    unchanged(&b);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    unchanged(&b);
    press_room(&mut b, SetupHit::Back);
    unchanged(&b);
    pump(&clock, &mut [&mut a], "open seat", |c| {
        c[0].room().unwrap().members.len() == 1
    });
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    a.room_press(SetupHit::Back);
    pump(&clock, &mut [&mut b], "promotion", |c| {
        let r = c[0].room().unwrap();
        r.host == r.you
    });
    let mut c = player(&relay, "Cal", None);
    ask(&mut b, &mut c, &clock);
    accept(&mut b, &mut c, &clock);
    begin(&mut b, &mut c, &clock);
    assert_eq!(
        b.session
            .as_ref()
            .unwrap()
            .play
            .game
            .gameplay_script_count(),
        3
    );
    agree(&mut b, &mut c, &clock, 5);
    unchanged(&b);

    // Retain a real frame from before the disconnect. A fresh session's
    // opening and the rejoin transfer are both at other positions.
    let before_drop = {
        let play = &mut b.session.as_mut().unwrap().play;
        let point = crate::game::capture::Snapshot::periodic(&play.game);
        let tick = point.ticks_run;
        play.capture.index.insert(point);
        tick
    };
    agree(&mut b, &mut c, &clock, before_drop + 8);

    // Return on the same client. Its local ZIP and last generated map
    // are different from the room files it just served as promoted host.
    b.net.as_mut().unwrap().close();
    pump(&clock, &mut [&mut b, &mut c], "lost host", |cs| {
        !cs[0].networked() && notice(cs[1], |s| s.starts_with("Bea left the game"))
    });
    unchanged(&b);
    assert!(b.rejoin_content.is_some());
    press_net(&mut b, NetHit::Reconnect);
    pump(&clock, &mut [&mut b, &mut c], "warm reconnect", |cs| {
        assert!(cs[0].networked(), "{:?}", cs[0].net_status);
        assert!(!matches!(
            cs[0].sharing_stage(),
            Some(glasnost_ui::netmenu::share::Stage::Receiving(_))
        ));
        notice(cs[0], |s| s == "You are back in the game.")
    });
    check_order(&b);
    check_order(&c);
    let after = tick_of(&b) + 5;
    agree(&mut b, &mut c, &clock, after);
    assert!(
        b.session
            .as_ref()
            .unwrap()
            .play
            .capture
            .index
            .points()
            .iter()
            .any(|p| p.ticks_run == before_drop)
    );
    b.session_event(SessionEvent::Leave);
    assert!(b.rejoin_content.is_none() && b.settings.rejoin.is_none());
    assert!(b.idle_menu());
    unchanged(&b);
}

#[test]
fn share_just_a_finished_layout_and_leave_without_changing_the_map_list() {
    let (_rt, relay) = relay(312);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", None);
    let mut b = player(&relay, "Bea", None);
    let layout = generate(&mut a);
    host(&mut a, &clock, true);
    ask(&mut a, &mut b, &clock);
    let shown = b.frame().0.texts().join(" ");
    assert!(
        shown.contains("No Lua scripts") && !shown.contains("ZIP"),
        "{shown}"
    );
    // The host can still edit the lobby while a guest reviews the offer.
    // The subsequent Join must use the latest map, not the initial preview.
    let installed = a.install.as_ref().unwrap().map_hashes[0].clone();
    a.room_press(SetupHit::Map(1));
    pump(&clock, &mut [&mut a], "the installed map", |c| {
        c[0].room().unwrap().map.hash == installed
    });
    accept(&mut a, &mut b, &clock);
    assert_eq!(b.room().unwrap().map.hash, installed);
    a.room_press(SetupHit::Map(-1));
    pump(&clock, &mut [&mut a, &mut b], "the generated map", |c| {
        c.iter().all(|p| p.room().unwrap().map.hash == layout)
    });
    assert_eq!(b.map_list.entries().len(), 1);
    begin(&mut a, &mut b, &clock);
    assert_eq!(b.session.as_ref().unwrap().map_id, layout);
    agree(&mut a, &mut b, &clock, 5);
    b.session_event(SessionEvent::Leave);
    assert!(b.generation.selected.is_none() && b.vfs.is_some());
    assert_eq!(b.map_list.entries().len(), 1);
}

fn guest_with_legacy_art(relay: &Relay) -> Client {
    let png = crate::art::tests::png(8, 8, [255, 80, 20, 255]);
    let legacy = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Legacy","id":"legacy-art","art":"glasnost-art/pack.json",
                "vehicle_destroyed":{"file":"flash.png","columns":1,"rows":1,"scale":2}}"#,
        ),
        ("flash.png", &png),
        (
            "glasnost-art/pack.json",
            br#"{"version":1,"entries":[{"icon":"Cart","file":"cart.png"}]}"#,
        ),
        ("glasnost-art/cart.png", &png),
    ]);
    let cosmetic = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Accent","client_only":true,"requires":["legacy-art"],
                "art":"glasnost-art/pack.json"}"#,
        ),
        (
            "glasnost-art/pack.json",
            br#"{"version":1,"entries":[{"model":"Cart","file":"cart.obj"}]}"#,
        ),
        (
            "glasnost-art/cart.obj",
            b"v 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n",
        ),
    ]);
    let mut guest = player(relay, "Bea", Some(&legacy));
    let mut list = guest.library.clone();
    list.add(Arc::new(ModPackage::parse(&cosmetic).unwrap()))
        .unwrap();
    guest.open_mod_manager(list);
    guest.apply_mods();
    finish(&mut guest);
    assert_eq!(guest.active_mod().unwrap().packages.len(), 2);
    guest
}

#[test]
fn layout_only_room_keeps_guest_legacy_art_and_dependent_cosmetics() {
    use crate::game::client::records::tests::{export, hit, on_stack, panel, read};
    use glasnost_ui::records::Hit;

    fn no_guest_art(c: &Client) {
        let s = c.session.as_ref().unwrap();
        assert!(s.presentation_art_summary.is_none());
        assert!(s.loaded.assets.modern.icons.is_empty());
        assert!(s.loaded.assets.modern.models.is_empty());
        assert!(!s.loaded.live.as_ref().unwrap().has_hd_vehicle_effect());
    }

    on_stack(|| {
        let (_rt, relay) = relay(414);
        let clock = Clock::new();
        let mut a = player(&relay, "Ann", None);
        let mut b = guest_with_legacy_art(&relay);
        let hash = generate(&mut a);
        host(&mut a, &clock, true);
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        let s = b.session.as_ref().unwrap();
        assert_eq!(
            s.presentation_art_summary.as_deref(),
            Some("Legacy, Accent")
        );
        assert_eq!(s.loaded.assets.modern.icons.len(), 1);
        assert!(s.loaded.live.as_ref().unwrap().has_hd_vehicle_effect());
        assert_eq!(s.loaded.assets.modern.models.len(), 1);
        assert!(a.shared_offer().unwrap().mods.is_empty());
        assert!(a.files.active.as_ref().unwrap().zips().is_empty());
        no_guest_art(&a);
        agree(&mut a, &mut b, &clock, 5);

        // The host's save has only the generated layout. On resume this is
        // an explicit base-only game, even for the same modded guest.
        panel(&mut a);
        let save = export(&mut a, Hit::Save);
        b.session_event(SessionEvent::Leave);
        drop(a);
        let mut a = player(&relay, "Ann", None);
        press_menu(&mut a, MenuHit::Multiplayer);
        press_net(&mut a, NetHit::OpenSave);
        read(&mut a, save);
        hit(&mut a, Hit::Host);
        assert!(a.files.host.is_some());
        press_net(&mut a, NetHit::Host);
        press_net(&mut a, NetHit::Share { layout: true });
        pump(&clock, &mut [&mut a], "saved layout", |c| {
            c[0].room_code().is_some()
        });
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        assert!(b.match_package().is_none());
        no_guest_art(&b);
        assert_eq!(
            b.session.as_ref().unwrap().selected_map_origin,
            Some(MapOrigin::Generated)
        );
        let inputs = b.files.active.as_ref().unwrap();
        assert_eq!(inputs.layout.as_ref().unwrap().hash, hash);
        b.session_event(SessionEvent::Leave);
        drop(a);

        // An explicitly shared base replaces Legacy, so Accent loses its provider.
        let mut a = player(&relay, "Ann", Some(&example()));
        generate(&mut a);
        host(&mut a, &clock, true);
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        assert_eq!(b.match_package().unwrap().name(), "High Water");
        no_guest_art(&b);
        assert_eq!(b.active_mod().unwrap().packages.len(), 2);
    });
}

fn cycle_map(c: &mut Client, clock: &Clock, step: i32, expected: &str) {
    let previous = c.room().unwrap().map.label.clone();
    c.room_press(SetupHit::Map(step));
    pump(clock, &mut [c], "map change", |cs| {
        cs[0].room().unwrap().map.label != previous
    });
    assert_eq!(c.room().unwrap().map.label, expected);
}

#[test]
fn map_arrows_step_past_a_duplicate_layout_in_both_directions() {
    let (_rt, relay) = relay(313);
    let clock = Clock::new();
    let mut second = tiny();
    second.preview = Some(vec![122; 12]);
    let south = second.text();
    let z = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Tide","maps":[
            {"name":"North","file":"a.map"},
            {"name":"Copy","file":"b.map"},
            {"name":"South","file":"c.map"}]}"#,
        ),
        ("a.map", tiny().text().as_bytes()),
        ("b.map", tiny().text().as_bytes()),
        ("c.map", south.as_bytes()),
    ]);
    for (index, label, biome) in [(0, "Mod North", "frost"), (1, "Mod Copy", "ash")] {
        let mut a = player_with_alias(&relay, "Ann", &z, south.as_bytes(), "mOD sOUTH");
        let mut b = player(&relay, "Bea", Some(&map_biomes()));
        host(&mut a, &clock, false);
        assert_eq!(a.room().unwrap().map.label, "Mod North");
        let north = a.room().unwrap().map.hash.clone();
        cycle_map(&mut a, &clock, 1, "Mod Copy");
        assert_eq!(a.room().unwrap().map.hash, north);
        cycle_map(&mut a, &clock, 1, "Mod South");
        cycle_map(&mut a, &clock, -1, "Mod Copy");
        cycle_map(&mut a, &clock, -1, "Mod North");
        // Wrap through the installed rows both ways. Only the installed
        // North is distinct. The case alias of Mod South must be skipped.
        cycle_map(&mut a, &clock, -1, "North");
        cycle_map(&mut a, &clock, -1, "Mod South");
        cycle_map(&mut a, &clock, 1, "North");
        cycle_map(&mut a, &clock, 1, "Mod North");
        if index == 1 {
            cycle_map(&mut a, &clock, 1, label);
        }
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        for c in [&a, &b] {
            let s = c.session.as_ref().unwrap();
            assert_eq!(s.selected_map_label.as_deref(), Some(label));
            assert_eq!(s.selected_map_origin, Some(MapOrigin::Packaged { index }));
        }
        let trace = b.session.as_ref().unwrap().resolved_biome_trace().unwrap();
        assert_eq!(trace.biome_id.as_str(), biome);
    }
}

#[test]
fn room_recordings_embed_only_the_selected_generated_layout_on_reopen_and_reexport() {
    check_layout_recording(false);
}

#[test]
fn option_layout_recordings_keep_generated_and_packaged_aliases_distinct_with_cosmetics() {
    check_layout_recording(true);
}

fn check_layout_recording(with_options: bool) {
    use crate::game::{
        client::records::tests::{export, hit, on_stack, panel, read},
        recording::MatchFile,
    };
    use glasnost_ui::records::Hit;

    on_stack(move || {
        let (_rt, relay) = relay(415);
        let clock = Clock::new();
        let mut source = player(&relay, "Ann", None);
        let hash = generate(&mut source);
        let layout = source.generation.selected.take().unwrap().map;
        drop(source);
        let mut manifest = serde_json::json!({"schema":1,"name":"Tide","maps":[{"name":"Copy","file":"copy.map"}]});
        if with_options {
            manifest["options"] = serde_json::json!([{"type":"bool","key":"tide","label":"High tide","default":true}]);
        }
        let copy = zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("copy.map", &layout.bytes),
        ]);
        let biomes = map_biomes();
        let mut cases = vec![(true, "Generated map"), (false, "Mod Copy")];
        if with_options {
            // Same label and bytes as the offered layout, but selected
            // independently from the installed list.
            cases.push((false, "Generated map"));
        }
        for (generated, label) in cases {
            let installed = !generated && label == "Generated map";
            let alias = if with_options { label } else { "Mod Copy" };
            let with_copy = || player_with_alias(&relay, "Bea", &biomes, &layout.bytes, alias);
            let mut a = if installed {
                player_with_alias(&relay, "Ann", &copy, &layout.bytes, alias)
            } else {
                player(&relay, "Ann", Some(&copy))
            };
            let mut b = with_copy();
            assert_eq!(generate(&mut a), hash);
            host(&mut a, &clock, true);
            if !generated {
                cycle_map(&mut a, &clock, -1, "Mod Copy");
            }
            if installed {
                let i = a.install.as_ref().unwrap();
                let row = i.map_hashes.iter().position(|h| h == &hash).unwrap();
                if row == 0 {
                    cycle_map(&mut a, &clock, -1, "North");
                }
                cycle_map(&mut a, &clock, -1, label);
            }
            ask(&mut a, &mut b, &clock);
            accept(&mut a, &mut b, &clock);
            begin(&mut a, &mut b, &clock);
            let s = b.session.as_ref().unwrap();
            let origin = if installed {
                let i = b.install.as_ref().unwrap();
                let row = i.map_hashes.iter().position(|h| h == &hash).unwrap();
                MapOrigin::Installed { row }
            } else if generated {
                MapOrigin::Generated
            } else {
                MapOrigin::Packaged { index: 0 }
            };
            assert_eq!(s.selected_map_origin, Some(origin));
            // Mod Copy would bind ash, but the installed row and ZIP both
            // match its canonical pair. The generated layout and its installed
            // alias are unambiguous because the setup distinguishes them.
            let expected_biome = (generated || installed).then_some("frost");
            assert_eq!(
                s.resolved_biome_trace().map(|t| t.biome_id.as_str()),
                expected_biome
            );
            agree(&mut a, &mut b, &clock, 5);
            panel(&mut b);
            hit(&mut b, Hit::Include);
            let bytes = export(&mut b, Hit::Export);
            let check_file = |file: MatchFile| {
                assert_eq!(file.core.map.label, label);
                assert_eq!(file.core.map.hash, hash);
                assert_eq!(file.core.mods.len(), 1);
                assert_eq!(
                    file.core.journal.mod_options.len(),
                    usize::from(with_options)
                );
                assert_eq!(
                    file.core
                        .roster
                        .as_ref()
                        .unwrap()
                        .setup
                        .option_layout_selected,
                    generated && with_options
                );
                assert!(
                    file.layout.as_deref() == generated.then_some(layout.bytes.as_slice()),
                    "unexpected layout attachment for {label}"
                );
            };
            check_file(MatchFile::decode(bytes.clone()).unwrap());
            drop(a);
            drop(b);

            let mut viewer = with_copy();
            panel(&mut viewer);
            read(&mut viewer, bytes);
            hit(&mut viewer, Hit::Watch);
            assert!(viewer.files.viewer.is_some());
            let s = viewer.session.as_ref().unwrap();
            assert_eq!(s.selected_map_label.as_deref(), Some(label));
            assert_eq!(
                s.selected_map_origin == Some(MapOrigin::Generated),
                generated
            );
            assert_eq!(
                s.resolved_biome_trace().map(|t| t.biome_id.as_str()),
                expected_biome
            );
            panel(&mut viewer);
            check_file(MatchFile::decode(export(&mut viewer, Hit::Export)).unwrap());
        }
    });
}

/// spec: S-0701, S-0408. A rules-free ZIP uses the base sound table even
/// when the guest's local custom rules normally build a map-specific one.
#[test]
fn a_guest_with_custom_local_rules_hears_the_shared_games_base_sounds() {
    let (_rt, relay) = relay(314);
    let clock = Clock::new();
    let z = zip(&[
        ("mod.json", br#"{"schema":1,"name":"Dawn","ai":"bot.lua"}"#),
        ("bot.lua", b"order.stop({})"),
    ]);
    let mut a = player(&relay, "Ann", Some(&z));
    let mut b = player(&relay, "Bea", Some(&example()));
    assert_eq!(
        a.install.as_ref().unwrap().names.sell.as_deref(),
        Some("TestChime")
    );
    assert!(b.install.as_ref().unwrap().names.sell.is_none());
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    assert!(!b.rule_files.is_empty() && b.match_rules().is_empty());
    for c in [&a, &b] {
        assert_eq!(
            c.audio.as_ref().unwrap().names().sell.as_deref(),
            Some("TestChime")
        );
    }
    b.session_event(SessionEvent::Leave);
    assert!(b.install.as_ref().unwrap().names.sell.is_none());
    assert_eq!(b.active_mod().unwrap().name(), "High Water");
}

/// The source of a fallback is the ZIP that supplied the art for this
/// session, even if the local menu has no package or a different one.
#[test]
fn shared_art_fallback_names_its_own_package_on_return() {
    let art = |name| {
        zip(&[
            (
                "mod.json",
                format!(r#"{{"schema":1,"name":"{name}","art":"glasnost-art/pack.json"}}"#)
                    .as_bytes(),
            ),
            (
                "glasnost-art/pack.json",
                br#"{"version":1,"entries":[{"model":"Cart","file":"a.obj"}]}"#,
            ),
            ("glasnost-art/a.obj", b"mtllib missing.mtl"),
        ])
    };
    let local = art("Local");
    for prior in [None, Some(local.as_slice())] {
        let (_rt, relay) = relay(315);
        let clock = Clock::new();
        let mut a = player(&relay, "Ann", Some(&art("Night")));
        let mut list = a.library.clone();
        list.add(Arc::new(ModPackage::parse(&art("Dawn")).unwrap()))
            .unwrap();
        a.open_mod_manager(list);
        a.apply_mods();
        finish(&mut a);
        assert_eq!(a.active_mod().unwrap().art_provider(), Some("Dawn"));
        let mut b = player(&relay, "Bea", prior);
        host(&mut a, &clock, false);
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        assert!(b.session.as_ref().unwrap().art_warning().is_some());
        b.session_event(SessionEvent::Leave);
        assert!(
            b.status.contains("Dawn") && b.status.contains("glasnost-art entry 1"),
            "{}",
            b.status
        );
        assert_eq!(b.active_mod().map(|m| m.name()), prior.map(|_| "Local"));
    }
}

#[test]
fn a_guest_sees_the_source_of_a_shared_script_fault_after_the_offer_closes() {
    let (_rt, relay) = relay(358);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", Some(&example()));
    add_tide(&mut a, b"if game.tick >= 18 then missing() end");
    let mut b = player(&relay, "Bea", Some(&example()));
    let local = b.package.as_ref().unwrap().clone();
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    for c in [&mut a, &mut b] {
        let play = &mut c.session.as_mut().unwrap().play;
        play.status_font = Some(super::super::idle_loop_tests::test_status_font());
        play.status_view(320, false);
    }
    pump(
        &clock,
        &mut [&mut a, &mut b],
        "fault in the second ZIP",
        |cs| cs.iter().all(|c| tick_of(c) >= 21),
    );
    for c in [&a, &b] {
        check_order(c);
        let play = &c.session.as_ref().unwrap().play;
        assert_eq!(play.game.gameplay_faults().next().unwrap().0, 3);
        let messages = play.visible_messages();
        assert!(messages.contains("Script 3 / Tide #1"), "{messages}");
        assert!(c.net_desync().is_none());
    }
    assert!(Arc::ptr_eq(&local, b.package.as_ref().unwrap()));
}

#[test]
fn prepare_room_game_fails_closed_for_unbound_named_mod_ai_without_shared_scripts() {
    use glasnost_ai::scripts::MOD_ID_BASE;

    let (_rt, relay) = relay(359);
    let clock = Clock::new();
    let named_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Named","ais":[{"name":"Scout","file":"scout.lua"}]}"#,
        ),
        ("scout.lua", b"memory.n = 1"),
    ]);

    // 1. Plain room (no shared content): prepare_room_game refuses an unbound named mod AI seat.
    let mut a = player(&relay, "Ann", None);
    press_menu(&mut a, MenuHit::Multiplayer);
    press_net(&mut a, NetHit::Host);
    pump(&clock, &mut [&mut a], "host", |c| c[0].room().is_some());
    press_room(&mut a, SetupHit::Start_);
    pump(&clock, &mut [&mut a], "lockstep", |c| {
        assert!(c[0].networked(), "{:?} {}", c[0].net_status, c[0].status);
        c[0].lockstep()
            .is_some_and(|ls| ls.phase() == Phase::Running)
    });
    // Replace the session's game with a network game carrying an unbound MOD_ID_BASE seat
    // and verify prepare_room_game rejects it cleanly.
    let mut session = a.session.take().unwrap();
    let mut s2 = session.play.game.replay().setup.clone();
    s2.ai = vec![
        glasnost_sim::world::AiSeat {
            script: MOD_ID_BASE,
            difficulty: glasnost_sim::world::AiDifficulty::Normal,
        };
        s2.houses.len()
    ];
    let w = session.play.game.world.clone();
    *session.play.game =
        glasnost_ai::game::Game::from_start(w, &session.loaded.map, &session.map_id, s2);
    assert!(session.play.game.has_unbound_named_ai());
    let err = a.prepare_room_game(&mut session).unwrap_err();
    assert!(
        err.contains("Named mod AI requires shared mod scripts."),
        "{err}"
    );

    // 2. A host with a local named-AI mod who opens a private (non-shared) room
    //    must not expose local mod_ais in the room rules.
    let mut host_mod = player(&relay, "ModHost", Some(&named_zip));
    assert_eq!(host_mod.install.as_ref().unwrap().setup.mod_ais, ["Scout"]);
    press_menu(&mut host_mod, MenuHit::Multiplayer);
    press_net(&mut host_mod, NetHit::Host);
    press_net(&mut host_mod, NetHit::Private);
    pump(&clock, &mut [&mut host_mod], "private room", |c| {
        c[0].room().is_some()
    });
    let frame_text = host_mod.frame().0.texts().join(" ");
    assert!(!frame_text.contains("Scout"), "{frame_text}");
}

#[test]
fn cosmetic_only_host_disclosure_and_two_client_lockstep_isolation() {
    let cosmetic_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Visuals Pack","id":"vis-pack","client_only":true,"vfx":"vfx.json","tilesets":"tilesets.json"}"#,
        ),
        (
            "vfx.json",
            br#"{"schema":1,"beams":{"ray":{"duration_ms":150,"color":[255,100,0,255]}},"hooks":[{"on":"weapon","target":"LASER","beams":["ray"]}]}"#,
        ),
        (
            "tilesets.json",
            br#"{"schema":1,"biomes":[{"id":"ash","name":"Ash","auto_apply_theaters":["temperate"],"ambiance":{"ground_tint":[1.4,0.7,0.7]}}]}"#,
        ),
    ]);

    // (a) Cosmetic-only mod with NO generated layout: host_choice skips the share
    //     prompt and opens a normal unshared room with NO Offer.
    let (_rt, relay_a) = relay(411);
    let clock = Clock::new();
    let mut host_cos = player(&relay_a, "Ann", Some(&cosmetic_zip));
    press_menu(&mut host_cos, MenuHit::Multiplayer);
    press_net(&mut host_cos, NetHit::Host);
    assert!(
        host_cos.content_dialog().is_none(),
        "cosmetic-only without generated layout must skip share prompt"
    );
    pump(&clock, &mut [&mut host_cos], "unshared room", |c| {
        c[0].room().is_some()
    });
    assert!(host_cos.shared_offer().is_none());

    // (b) Cosmetic-only mod WITH an accepted generated layout: ordinary host dialog
    //     omits shared ZIPs (hiding "Share ZIP only") and exposes only layout sharing.
    let (_rt2, relay_b) = relay(412);
    let mut host_gen = player(&relay_b, "Ann", Some(&cosmetic_zip));
    let _ = generate(&mut host_gen);
    press_menu(&mut host_gen, MenuHit::Multiplayer);
    press_net(&mut host_gen, NetHit::Host);
    let dialog = host_gen
        .content_dialog()
        .expect("cosmetic + generated layout shows host dialog");
    assert!(
        dialog.mods.is_empty(),
        "cosmetic-only mod must never appear in host share disclosure (got {} mods)",
        dialog.mods.len()
    );
    assert!(
        dialog.layout > 0,
        "accepted generated layout must be disclosed"
    );
    let dialog_text = host_gen.frame().0.texts().join(" ");
    assert!(
        !dialog_text.contains("Share ZIP only"),
        "cosmetic-only + layout must omit 'Share ZIP only': {dialog_text}"
    );

    // (c) Mixed required gameplay mod + client-only cosmetic sidecar:
    //     host disclosure and Offer list ONLY the required shared package, and
    //     Peer A (cosmetic sidecar + VfxQuality::High) vs Peer B (stock visuals +
    //     VfxQuality::Low + deferred redraws) agree on identical state hashes.
    let (_rt3, relay_c) = relay(413);
    let mut a = player(&relay_c, "Ann", Some(&water(true)));
    let mut lib = a.library.clone();
    lib.add(Arc::new(ModPackage::parse(&cosmetic_zip).unwrap()))
        .unwrap();
    a.open_mod_manager(lib);
    a.apply_mods();
    finish(&mut a);
    a.settings.vfx_quality = crate::settings::VfxQuality::High;

    let mut b = player(&relay_c, "Bea", None);
    b.settings.vfx_quality = crate::settings::VfxQuality::Low;

    press_menu(&mut a, MenuHit::Multiplayer);
    press_net(&mut a, NetHit::Host);
    let mixed_dialog = a.content_dialog().expect("mixed share dialog");
    assert_eq!(mixed_dialog.mods.len(), 1);
    assert_eq!(mixed_dialog.mods[0].name, "High Water");

    press_net(&mut a, NetHit::Share { layout: false });
    pump(&clock, &mut [&mut a], "host mixed room", |c| {
        c[0].room().is_some()
    });
    let offer_mods = &a.shared_offer().expect("mixed room offer").mods;
    assert_eq!(offer_mods.len(), 1);
    assert_eq!(offer_mods[0].name, "High Water");
    assert_eq!(a.room().unwrap().setup.mod_options.len(), 1);

    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    b.session.as_mut().unwrap().put_off_frames = true;
    pump(&clock, &mut [&mut a, &mut b], "lockstep ticks", |cs| {
        cs.iter().all(|c| tick_of(c) >= 16)
    });
    assert!(a.net_desync().is_none());
    assert!(b.net_desync().is_none());
    assert_eq!(
        a.session.as_ref().unwrap().play.game.state_hash(),
        b.session.as_ref().unwrap().play.game.state_hash()
    );
}

#[path = "client_saved_room_tests.rs"]
mod saved;

#[path = "client_mod_hud_net_tests.rs"]
mod client_mod_hud_net_tests;

#[test]
fn a_new_guest_receives_the_whole_library_chain_and_setup_binds_the_leaf() {
    use crate::game::mod_package::tests::libraries::chain;
    use glasnost_net::{
        lobby::content::Offer,
        start::{Params, StartInfo},
    };

    let (_rt, relay) = relay(366);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", None);
    let mut b = player(&relay, "Bea", None);
    let mut list = chain(b"return {n=7}");
    // Only the host overrides the imported HD sheet. The guest must
    // reconstruct the consumer binding from the three shared ZIPs.
    let local = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Accent","client_only":true,
        "vehicle_destroyed":{"file":"local.png","columns":1,"rows":1}}"#,
        ),
        ("local.png", &crate::art::tests::png(3, 3, [128; 4])),
    ]);
    list.add(Arc::new(ModPackage::parse(&local).unwrap()))
        .unwrap();
    a.open_mod_manager(list);
    a.apply_mods();
    finish(&mut a);
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    let text = b.frame().0.texts().join(" ");
    for label in ["1. Base", "2. Middle", "3. Top", "Lua modules"] {
        assert!(text.contains(label), "{text}");
    }
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    agree(&mut a, &mut b, &clock, 8);
    assert!(b.library.entries.is_empty());
    let has_hd = |c: &Client| {
        c.session
            .as_ref()
            .unwrap()
            .loaded
            .live
            .as_ref()
            .unwrap()
            .has_hd_vehicle_effect()
    };
    assert!(!has_hd(&a));
    assert!(has_hd(&b));
    let packages = &b.match_package().unwrap().packages;
    assert_eq!(packages.len(), 3);
    let changed = chain(b"return {n=8}").resolve().unwrap().unwrap();
    let offer = |list: &[Arc<ModPackage>]| {
        Offer::new(list.iter().map(|p| p.info()).collect(), None).unwrap()
    };
    let original = offer(packages);
    assert_eq!(a.shared_offer().unwrap().id, original.id);
    let other = offer(&changed.packages);
    assert_eq!(original.mods[1..], other.mods[1..]);
    assert_ne!(original.id, other.id);
    let game = &b.session.as_ref().unwrap().play.game;
    assert_eq!(game.gameplay_script_count(), 1);
    let setup =
        |id| StartInfo::for_game("test", game, "map", Params::default(), Some(id)).setup_hash;
    assert_ne!(setup(original.id), setup(other.id));
}

// nocite: design #632. The guest has no local copy. Resolve the listener
// across both archives and use the same stable ID submission path as cards.
#[test]
fn shared_mod_action_reaches_both_peers_and_settles_the_guest_button() {
    use glasnost_sim::mod_actions::{ModTarget, order};

    let (_rt, relay) = relay(632);
    let clock = Clock::new();
    let script = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Signals",
          "modules":[{"name":"signals","file":"signals.lua"}],
          "scripts":[{"file":"listen.lua","events":["mod_action"]}]}"#,
        ),
        ("signals.lua", b"return {id='radio'}"),
        (
            "listen.lua",
            br#"local event = game.events[1]
            if event.action_id == require('signals').id then
                house.add_credits(event.house, game.options.reward)
            end"#,
        ),
    ]);
    let actions = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Radio","rules":["button.jsonc"],
            "options":[{"type":"int","key":"reward","label":"Reward","min":0,"max":100,
                        "step":5,"default":75}]}"#,
        ),
        (
            "button.jsonc",
            br#"{"schema":1,"mode":"patch","sim":{"general":{
           "mod_actions":{"actions":[{"id":"radio","label":"Radio","kind":"ability",
           "target":"none","charges":1,"cost":{"credits":25},"effect":"custom"}]}
        }}}"#,
        ),
    ]);
    let mut a = player(&relay, "Ann", Some(&script));
    let mut list = a.library.clone();
    list.add(Arc::new(ModPackage::parse(&actions).unwrap()))
        .unwrap();
    a.open_mod_manager(list);
    a.apply_mods();
    finish(&mut a);
    assert_eq!(a.active_mod().unwrap().packages.len(), 2, "{}", a.status);
    let mut b = player(&relay, "Bea", None);
    host(&mut a, &clock, false);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    begin(&mut a, &mut b, &clock);
    agree(&mut a, &mut b, &clock, 8);
    let guest = b.session.as_mut().unwrap();
    let seat = guest.play.me();
    let initial = guest.play.game.world.houses[usize::from(seat.0)].credits;
    guest.submit_or_arm_action("radio", None);
    let action = order(0, None, ModTarget::None);
    assert_eq!(guest.pending_action(), Some(&action));
    let after = guest.play.game.world.tick + 30;
    agree(&mut a, &mut b, &clock, after);
    for c in [&a, &b] {
        let session = c.session.as_ref().unwrap();
        assert!(session.pending_action().is_none());
        let game = &session.play.game;
        assert_eq!(game.gameplay_activations(), [1]);
        assert_eq!(game.replay().mod_options.len(), 1);
        assert!(game.gameplay_faults().next().is_none());
        assert_eq!(game.world.houses[usize::from(seat.0)].credits, initial + 50);
        assert!(
            matches!(game.replay().orders.as_slice(), [(_, h, o)] if *h == seat && *o == action)
        );
    }
    assert!(b.active_mod().is_none());
}
