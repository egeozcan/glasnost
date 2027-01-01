//! Play through the real menu, picker, loader, local AI and removal using
//! the generated-map tests' tiny original installation.
use super::generation_tests::{files, finish, press, upload};
use super::*;
use crate::game::{
    mod_package::tests::{tiny, zip},
    session::content_hash,
};
use glasnost_ai::game::Game;
use glasnost_ui::mods::Action;
use serde_json::json;

const SETUP: &[u8] = include_bytes!("../../../../data/synthetic/user-rules/setup.jsonc");
const SCRIPT: &[u8] = b"memory.decisions = (memory.decisions or 0) + 1";
const RULE_MANIFEST: &[u8] = br#"{"schema":1,"name":"Dawn","rules":["setup.jsonc"]}"#;

fn base() -> Client {
    let mut c = Client::new();
    c.resize((960, 720));
    c.mount(files());
    finish(&mut c);
    assert!(c.idle_menu() && c.offer_mod(), "{}", c.status);
    c
}

fn chosen(files: &[(&str, &[u8])]) -> ModChoice {
    ModChoice::Loaded(Arc::new(ModPackage::parse(&zip(files)).unwrap()))
}

fn enter(c: &mut Client, choice: ModChoice) {
    c.select_mod(choice);
    finish(c);
    assert!(c.active_mod().is_some(), "{}", c.status);
    c.menu_press(MenuHit::Skirmish);
    c.update(0);
}

fn start(c: &mut Client) {
    c.next_seed = 193;
    c.setup_press(SetupHit::Start_);
    // Observe the start before the first pacing update can advance a tick.
    while let Some(job) = c.job.take() {
        complete(c, job);
    }
    assert_eq!(c.shell.screen, Screen::Game, "{}", c.status);
}

fn complete(c: &mut Client, job: Job) {
    c.done(pollster::block_on(Box::pin(run_job(job))));
}

fn leave(c: &mut Client) {
    c.session_event(SessionEvent::Leave);
    assert!(c.idle_menu());
}

fn open_manager(c: &mut Client) {
    let _ = c.frame();
    let r = c.menu_targets.rect_of(&MenuHit::Mod).unwrap();
    access_tests::click(c, r);
}

fn click(c: &mut Client, action: Action) {
    let _ = c.frame();
    let r = c
        .menu_targets
        .rect_of(&MenuHit::Manage(action))
        .unwrap_or_else(|| panic!("{action:?} unavailable"));
    access_tests::click(c, r);
}

fn pick_mod(c: &mut Client) {
    if c.editor.is_none() {
        open_manager(c);
    }
    click(c, Action::Add);
}

fn remove_mod(c: &mut Client) {
    open_manager(c);
    click(c, Action::Remove(0));
    click(c, Action::Apply);
}

fn problem(c: &Client) -> &str {
    c.editor.as_ref().unwrap().error.as_deref().unwrap()
}

#[test]
fn benchmarks_and_standalone_content_exclude_the_mod_picker() {
    let modes: [fn(&mut Client); 4] = [
        |c| c.benchmark = true,
        |c| c.lua_ai = Some(glasnost_ai::lua::Program::compile("order.stop({})").unwrap()),
        |c| c.lua_map = Some(Ok("map.ring()".into())),
        |c| {
            c.rule_files
                .push("setup.jsonc", String::from_utf8(SETUP.to_vec()).unwrap())
                .unwrap()
        },
    ];
    for configure in modes {
        let mut c = Client::new();
        configure(&mut c);
        c.mount(files());
        finish(&mut c);
        assert!(c.idle_menu() && c.install.is_some(), "{}", c.status);
        assert!(!c.frame().0.texts().contains(&"Mods"));
        assert!(c.menu_targets.rect_of(&MenuHit::Mod).is_none());
        c.menu_press(MenuHit::Mod);
        assert!(c.take_mod_picker().is_none());
        c.select_mod(chosen(&[
            ("mod.json", RULE_MANIFEST),
            ("setup.jsonc", SETUP),
        ]));
        assert!(c.idle_menu() && c.active_mod().is_none());
    }
}

#[test]
fn late_dialog_replies_do_not_change_a_different_menu_or_consume_a_new_pick() {
    let mut c = base();
    let choice = || {
        Some(chosen(&[
            ("mod.json", RULE_MANIFEST),
            ("setup.jsonc", SETUP),
        ]))
    };
    pick_mod(&mut c);
    let first = c.take_mod_picker().unwrap();
    c.mount(files());
    finish(&mut c);
    c.mod_picked(first, choice());
    assert!(c.idle_menu() && c.active_mod().is_none());
    pick_mod(&mut c);
    let second = c.take_mod_picker().unwrap();
    c.menu_press(MenuHit::Skirmish);
    c.key(Key::Escape, true);
    c.mod_picked(second, choice());
    assert!(c.idle_menu() && c.active_mod().is_none());
    pick_mod(&mut c);
    let old = c.take_mod_picker().unwrap();
    pick_mod(&mut c);
    let current = c.take_mod_picker().unwrap();
    c.mod_picked(old, choice());
    assert!(c.editor.is_some() && c.active_mod().is_none() && c.job.is_none());
    c.mod_picked(current, choice());
    finish(&mut c);
    click(&mut c, Action::Apply);
    finish(&mut c);
    assert_eq!(c.active_mod().unwrap().name(), "Dawn");
}

#[test]
fn menu_keyboard_cancel_threaded_zip_repeated_play_and_restore() {
    let mut c = base();
    let base_hash = c.install.as_ref().unwrap().rules_hash.clone();
    for _ in 0..6 {
        let _ = c.frame();
        c.key(Key::Tab, true);
        if c.menu_focus.at == Some(MenuHit::Mod) {
            break;
        }
    }
    assert_eq!(c.menu_focus.at, Some(MenuHit::Mod));
    c.key(Key::Enter, true);
    let _ = c.frame();
    c.key(Key::Tab, true);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Add)));
    c.key(Key::Enter, true);
    let dialog = c.take_mod_picker().unwrap();
    // Cancellation supplies no file. The same control can be used again.
    c.mod_picked(dialog, None);
    assert!(c.editor.is_some() && c.active_mod().is_none());
    let dir = std::env::temp_dir().join(format!("glasnost-package-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("choice.zip");
    let (mut loader, rx) = crate::game::native_jobs::tests::loader();
    let mut read = |c: &mut Client| {
        pick_mod(c);
        let dialog = c.take_mod_picker().unwrap();
        c.mod_picked(dialog, Some(ModChoice::File(path.clone())));
        loader.dispatch(c);
        assert!(c.busy() && c.vfs.is_some());
        loader.finish(
            c,
            rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap(),
        );
        assert!(!c.busy());
    };
    std::fs::write(&path, b"incomplete").unwrap();
    read(&mut c);
    assert!(problem(&c).contains("ZIP") && !problem(&c).contains("choice.zip"));
    assert!(c.active_mod().is_none());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, base_hash);
    let bad_script = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Wind","scripts":[{"file":"wind.lua","every":1}]}"#,
        ),
        ("wind.lua", b"\nlocal x = 1/2"),
    ]);
    std::fs::write(&path, bad_script).unwrap();
    read(&mut c);
    assert!(
        problem(&c).contains("Script 1 wind.lua: Lua line 2"),
        "{}",
        problem(&c)
    );
    assert!(c.active_mod().is_none() && c.offer_mod());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, base_hash);
    // A structurally invalid art entry fails before displacing this menu.
    let bad_art = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Broken","art":"glasnost-art/pack.json"}"#,
        ),
        (
            "glasnost-art/pack.json",
            br#"{"version":1,"entries":[{"model":"Kit","file":"a.obj","size":0}]}"#,
        ),
        ("glasnost-art/a.obj", b"v 0 0 0"),
    ]);
    std::fs::write(&path, bad_art).unwrap();
    read(&mut c);
    assert!(problem(&c).contains("pack.json entry 1"), "{}", problem(&c));
    assert!(c.active_mod().is_none() && c.offer_mod());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, base_hash);
    std::fs::write(
        &path,
        zip(&[("mod.json", RULE_MANIFEST), ("setup.jsonc", SETUP)]),
    )
    .unwrap();
    read(&mut c);
    assert!(c.active_mod().is_none());
    click(&mut c, Action::Apply);
    loader.dispatch(&mut c);
    loader.finish(
        &mut c,
        rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap(),
    );
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    let labels = c.frame().0.texts().join(" ");
    assert!(
        labels.contains("Dawn") && labels.contains("Mods"),
        "{labels}"
    );
    let mut hashes = Vec::new();
    for _ in 0..2 {
        c.menu_press(MenuHit::Skirmish);
        assert_eq!(c.shell.setup.as_ref().unwrap().credits, 13500);
        c.select_mod(ModChoice::Remove);
        assert!(c.job.is_none());
        start(&mut c);
        let g = &c.session.as_ref().unwrap().play.game;
        assert_eq!(g.world.houses[0].credits, 13500);
        hashes.push(g.state_hash());
        c.select_mod(ModChoice::Remove);
        assert!(c.job.is_none());
        leave(&mut c);
        assert!(c.frame().0.texts().join(" ").contains("Dawn"));
    }
    assert_eq!(hashes[0], hashes[1]);
    remove_mod(&mut c);
    assert!(c.active_mod().is_some());
    finish(&mut c);
    assert!(c.active_mod().is_none() && c.palettes.is_none() && c.shell.setup.is_none());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, base_hash);
    assert!(c.frame().0.texts().contains(&"Mods"));
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    assert_ne!(
        c.session.as_ref().unwrap().play.game.state_hash(),
        hashes[0]
    );
}

#[test]
fn a_long_rules_id_leaves_the_layer_and_the_reason_on_screen() {
    let mut c = base();
    for id in [
        format!("Ghost{}", "X".repeat(195)),
        format!("{}Scout", "North Ridge ".repeat(17)),
    ] {
        let invalid = json!({"schema":1,"mode":"patch","sim":{"infantry":{(id):{"cost":42}}}});
        c.select_mod(chosen(&[
            ("mod.json", RULE_MANIFEST),
            ("setup.jsonc", invalid.to_string().as_bytes()),
        ]));
        finish(&mut c);
        assert!(c.active_mod().is_none() && c.offer_mod());
        for size in [(640, 480), (320, 450), (320, 480), (393, 852), (852, 393)] {
            c.resize(size);
            let text = c.frame().0.texts().join(" ");
            assert!(
                text.contains("Rules 1 setup.jsonc:1:") && text.contains("unknown ID"),
                "{size:?} {text}"
            );
        }
    }
}

#[test]
fn a_duplicate_registration_keeps_the_layer_and_the_reason_after_a_long_id() {
    let mut c = base();
    let manifest = br#"{"schema":1,"name":"Dawn","rules":["a.jsonc","b.jsonc"]}"#;
    for id in ["A".repeat(220), format!("{}Kit", "West ".repeat(40))] {
        let patch = json!({"schema":1,"mode":"patch","sim":{"vehicles":{
            (id):{"$new":true,"cost":750}
        }}})
        .to_string();
        c.select_mod(chosen(&[
            ("mod.json", manifest),
            ("a.jsonc", patch.as_bytes()),
            ("b.jsonc", patch.as_bytes()),
        ]));
        finish(&mut c);
        assert!(c.active_mod().is_none() && c.offer_mod());
        for size in [(960, 600), (320, 480), (320, 240)] {
            c.resize(size);
            let text = c.frame().0.texts().join(" ");
            assert!(
                text.contains("Rules 2 b.jsonc") && text.contains("already registered"),
                "{size:?} {text}"
            );
        }
    }
}

#[test]
fn a_short_menu_preserves_the_reason_and_missing_copy_source() {
    let mut c = base();
    let manifest = br#"{"schema":1,"name":"Dawn","rules":["test.jsonc"]}"#;
    c.resize((320, 280));
    c.set_insets(
        SafeArea {
            top: 10,
            bottom: 12,
            left: 6,
            right: 6,
        },
        0,
    );
    for id in [
        "EastReconnaissanceVehicle",
        "EastReconnaissanceVehicleFromNorthernFleet",
    ] {
        let rules = json!({"schema":1,"mode":"patch","sim":{"vehicles":{
            (id):{"$copy":"NorthRegionArmoredSentryScoutVehicle","cost":750}
        }}});
        c.select_mod(chosen(&[
            ("mod.json", manifest),
            ("test.jsonc", rules.to_string().as_bytes()),
        ]));
        finish(&mut c);
        let text = c.frame().0.texts().join(" ");
        assert!(
            text.contains("Rules 1 test.jsonc:1:")
                && text.contains("unknown $copy source")
                && text.contains("NorthRegionArmoredSentryScoutVehicle"),
            "{text}"
        );
    }
}

#[test]
fn wrapping_a_multiword_filename_preserves_the_rules_error() {
    let mut c = base();
    let path = "BlueFactionBalanceAndEconomyForWeekends 2026.jsonc";
    let manifest = json!({"schema":1,"name":"Balance","rules":[path]});
    let patch = br#"{"schema":1,"mode":"patch","sim":{"infantry":{"unknown-infantry-of-the-northern-republic":{"cost":42}}}}"#;
    c.select_mod(chosen(&[
        ("mod.json", manifest.to_string().as_bytes()),
        (path, patch),
    ]));
    finish(&mut c);
    for size in [(320, 480), (320, 240)] {
        c.resize(size);
        let text = c.frame().0.texts().join(" ");
        assert!(
            text.contains("Rules 1") && text.contains("unknown ID"),
            "{size:?} {text}"
        );
    }
}

#[test]
fn rejected_or_superseded_changes_keep_one_consistent_install() {
    let mut c = base();
    let hash = c.install.as_ref().unwrap().rules_hash.clone();
    let invalid = br#"{"schema":1,"mode":"patch","sim":{"infantry":{"Ghost":{"cost":42}}}}"#;
    c.select_mod(chosen(&[
        ("mod.json", RULE_MANIFEST),
        ("setup.jsonc", invalid),
    ]));
    finish(&mut c);
    assert!(c.status.contains("Ghost"), "{}", c.status);
    assert!(c.active_mod().is_none() && c.vfs.is_some());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, hash);
    let load = || chosen(&[("mod.json", RULE_MANIFEST), ("setup.jsonc", SETUP)]);
    c.select_mod(load());
    let first = c.job.take().unwrap();
    c.select_mod(load());
    assert!(c.job.is_none());
    c.loader_failed();
    c.select_mod(load());
    complete(&mut c, first);
    assert!(c.busy() && c.active_mod().is_none());
    finish(&mut c);
    let installed = c.install.as_ref().unwrap().rules_hash.clone();
    assert_ne!(hash, installed);
    c.mount(Vec::new());
    finish(&mut c);
    assert_eq!(c.active_mod().unwrap().name(), "Dawn");
    assert_eq!(c.install.as_ref().unwrap().rules_hash, installed);
    c.done(Done::Prepared(
        Vfs::default(),
        Err("bad replacement".into()),
    ));
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    assert_eq!(
        c.session.as_ref().unwrap().play.game.world.houses[0].credits,
        13500
    );
    leave(&mut c);
    c.mount(files());
    finish(&mut c);
    assert!(c.active_mod().is_none() && c.rule_files.is_empty());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, hash);
}

#[test]
fn failed_removal_keeps_the_mod_playable_until_a_successful_retry() {
    let mut c = base();
    let base_hash = c.install.as_ref().unwrap().rules_hash.clone();
    c.select_mod(chosen(&[
        ("mod.json", RULE_MANIFEST),
        ("setup.jsonc", SETUP),
    ]));
    finish(&mut c);
    let mod_hash = c.install.as_ref().unwrap().rules_hash.clone();
    assert_ne!(base_hash, mod_hash);

    remove_mod(&mut c);
    // Simulate an unreadable installation on the loader's private mount.
    let Some(Job::Mod { vfs, .. }) = &mut c.job else {
        panic!("no removal")
    };
    *vfs = Vfs::default();
    finish(&mut c);
    assert!(!problem(&c).is_empty());
    click(&mut c, Action::Cancel);
    assert_eq!(c.active_mod().unwrap().name(), "Dawn");
    assert_eq!(c.install.as_ref().unwrap().rules_hash, mod_hash);
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    assert_eq!(
        c.session.as_ref().unwrap().play.game.world.houses[0].credits,
        13500
    );
    leave(&mut c);

    remove_mod(&mut c);
    finish(&mut c);
    assert!(c.active_mod().is_none() && c.rule_files.is_empty());
    assert_eq!(c.install.as_ref().unwrap().rules_hash, base_hash);
}

#[test]
fn match_specific_rules_failure_returns_to_setup_and_allows_removal() {
    let mut c = base();
    // The setup can offer the new unit. Only the match loader binds its
    // presentation, which refers to a type the pack doesn't have.
    for (name, id) in [
        ("setup.jsonc".to_owned(), "Kit".to_owned()),
        (format!("{}.jsonc", "A".repeat(90)), "X".repeat(150)),
        (
            "night watch.jsonc".into(),
            format!("{}Kit", "West ".repeat(40)),
        ),
        (
            "x.jsonc".into(),
            format!("{} {}", "W".repeat(22), "A".repeat(50)),
        ),
    ] {
        let manifest = json!({"schema":1,"name":"Workshop","rules":[name]});
        let rules = json!({
            "schema":1,"mode":"patch","sim":{"vehicles":{
                (id):{"$new":true,"$art":"Ghost","cost":750}
            }}
        });
        enter(
            &mut c,
            chosen(&[
                ("mod.json", manifest.to_string().as_bytes()),
                (&name, rules.to_string().as_bytes()),
            ]),
        );
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        assert_eq!(c.shell.screen, Screen::Setup, "{}", c.status);
        assert!(c.active_mod().is_some() && c.vfs.is_some());
        for size in [(960, 600), (320, 480)] {
            c.resize(size);
            let text = c.frame().0.texts().join(" ");
            assert!(
                text.contains("Ghost") && text.contains("$art"),
                "{size:?} {text}"
            );
        }
        c.key(Key::Escape, true);
        assert!(
            c.frame().0.texts().join(" ").contains("Ghost"),
            "{}",
            c.status
        );
        remove_mod(&mut c);
        finish(&mut c);
        assert!(c.active_mod().is_none() && c.rules_error.is_none());
    }
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
}

#[test]
fn local_strategy_owns_the_lua_seat_and_its_replay() {
    let mut c = base();
    let ai = br#"{"schema":1,"name":"Scout","ai":"scout.lua"}"#;
    enter(&mut c, chosen(&[("mod.json", ai), ("scout.lua", SCRIPT)]));
    let program = c.active_mod().unwrap().ai.clone().unwrap();
    assert_eq!(
        c.shell.setup.as_ref().unwrap().slots[1].ai.script,
        glasnost_ai::lua::ID
    );
    c.setup_press(SetupHit::Script(1, 1));
    assert_ne!(
        c.shell.setup.as_ref().unwrap().slots[1].ai.script,
        glasnost_ai::lua::ID
    );
    c.setup_press(SetupHit::Script(1, -1));
    c.setup_press(SetupHit::Kind(0, 1));
    c.shell.setup.as_mut().unwrap().slots[0].ai.script = glasnost_ai::lua::ID;
    start(&mut c);
    let s = c.session.as_mut().unwrap();
    let initial = s.play.capture.snapshots().next().unwrap();
    let g = &mut s.play.game;
    assert_eq!(g.ai_houses().len(), 2);
    let rules = g.world.rules_arc();
    let catalog = g.world.catalogue.clone().unwrap();
    let captured = Game::load_with_lua(
        &initial.bytes,
        rules.clone(),
        catalog.clone(),
        Some(&program),
    )
    .unwrap();
    assert_eq!(g.state_hash(), captured.state_hash());
    assert!(Game::load(&initial.bytes, rules.clone(), catalog.clone()).is_err());
    for _ in 0..30 {
        g.step();
    }
    assert!(g.lua_faults().next().is_none());
    let g = &s.play.game;
    let bundled = glasnost_ai::lua::Program::bundled();
    let replay = |p| {
        Game::run_replay_with_lua(
            g.replay(),
            rules.clone(),
            &s.loaded.map,
            catalog.clone(),
            p,
            |_| {},
        )
    };
    assert!(replay(Some(&bundled)).is_err());
    assert_eq!(replay(Some(&program)).unwrap().state_hash(), g.state_hash());
}

fn rules_and_opponent() -> ModChoice {
    let manifest = br#"{"schema":1,"name":"Dawn","ai":"scout.lua","rules":["setup.jsonc"]}"#;
    chosen(&[
        ("mod.json", manifest),
        ("scout.lua", SCRIPT),
        ("setup.jsonc", SETUP),
    ])
}

#[test]
fn each_content_change_starts_a_regular_skirmish_and_keeps_dummy_mode() {
    let mut c = base();
    c.shell.dummy = true;
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::Deathmatch);
    c.setup_press(SetupHit::Back);
    assert!(c.shell.deathmatch);
    enter(&mut c, rules_and_opponent());
    assert!(!c.shell.deathmatch && c.shell.dummy);
    let setup = c.shell.setup.as_ref().unwrap();
    assert_eq!(setup.credits, 13500);
    assert_eq!(setup.slots[1].ai.script, glasnost_ai::lua::ID);
    c.setup_press(SetupHit::Deathmatch);
    c.setup_press(SetupHit::Back);
    assert!(c.shell.deathmatch);
    c.select_mod(ModChoice::Remove);
    finish(&mut c);
    assert!(c.active_mod().is_none());
    assert!(!c.shell.deathmatch && c.shell.dummy);
}

#[test]
fn lost_start_job_drops_package_defaults_and_temporary_map_filters() {
    let mut c = base();
    c.menu_press(MenuHit::Skirmish);
    let credits = c.shell.setup.as_ref().unwrap().credits;
    c.setup_press(SetupHit::Back);
    c.settings.maps.search = "North".into();
    enter(&mut c, rules_and_opponent());
    c.shell.picker.query.search.clear();
    assert_ne!(credits, c.shell.setup.as_ref().unwrap().credits);
    c.setup_press(SetupHit::Start_);
    assert!(matches!(c.job.take(), Some(Job::Start { .. })));
    assert!(c.vfs.is_none());
    c.loader_failed();
    assert!(c.active_mod().is_none() && c.install.is_none());
    c.mount(files());
    finish(&mut c);
    assert!(c.idle_menu() && c.offer_mod());
    c.menu_press(MenuHit::Skirmish);
    let setup = c.shell.setup.as_ref().unwrap();
    assert_eq!(setup.credits, credits);
    assert_ne!(setup.slots[1].ai.script, glasnost_ai::lua::ID);
    assert_eq!(c.shell.picker.query.search, "North");
}

#[test]
fn the_art_fallback_reason_fits_even_with_long_labels() {
    let mut c = base();
    let file = format!("{}.obj", "x".repeat(124));
    let art = json!({"version":1,"entries":[{"model":"W".repeat(128), "file":file}]});
    enter(
        &mut c,
        chosen(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Dawn","art":"glasnost-art/pack.json"}"#,
            ),
            ("glasnost-art/pack.json", art.to_string().as_bytes()),
            (&format!("glasnost-art/{file}"), b"v 0 0 0"),
        ]),
    );
    start(&mut c);
    leave(&mut c);
    assert!(
        c.status.contains("entry 1") && c.status.contains("skipped"),
        "{}",
        c.status
    );
    assert!(
        c.status.contains("unknown vehicle or aircraft type"),
        "{}",
        c.status
    );
}

#[test]
fn deathmatch_keeps_its_own_tactics_with_a_local_opponent_loaded() {
    let mut c = base();
    let ai = br#"{"schema":1,"name":"Scout","ai":"scout.lua",
        "scripts":[{"file":"local.lua","every":1}]}"#;
    enter(
        &mut c,
        chosen(&[
            ("mod.json", ai),
            ("scout.lua", SCRIPT),
            ("local.lua", b"missing()"),
        ]),
    );
    c.setup_press(SetupHit::Deathmatch);
    start(&mut c);
    let g = &c.session.as_ref().unwrap().play.game;
    assert!(glasnost_sim::deathmatch::active(&g.world));
    assert!(!g.replay().rules_hash.contains(":lua:"));
    assert_eq!(g.gameplay_script_count(), 0);
}

fn compact_setup_with_packaged_maps() -> Client {
    use crate::game::native_jobs::tests::{Gate, files};

    let mut c = Client::new();
    c.resize((393, 852));
    c.mount(files(&Gate::default(), 28));
    finish(&mut c);
    let manifest = br#"{"schema":1,"name":"Dawn","maps":[
        {"name":"Amber","file":"a.map"},{"name":"Quartz","file":"b.map"}]}"#;
    let map = tiny().text();
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest),
            ("a.map", map.as_bytes()),
            ("b.map", map.as_bytes()),
        ]),
    );
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 28);
    c
}

#[test]
fn compact_search_keeps_a_visible_selection_through_keyboard_changes() {
    use super::mobile_tests::tap_ui;

    let mut c = compact_setup_with_packaged_maps();
    c.touch_seen = true;
    c.setup_press(SetupHit::OpenMaps);
    let _ = c.frame();
    let selected = SetupHit::PickMap(28);
    for (time, inset) in [(100, 0), (500, 260)] {
        let search = c.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
        tap_ui(&mut c, search, time);
        assert!(c.typing_text());
        // The layout can expand before the soft keyboard appears.
        let _ = c.frame();
        c.set_insets(SafeArea::ZERO, inset);
        let _ = c.frame();
        assert!(c.setup_targets.rect_of(&selected).is_some());
        if inset == 0 {
            c.key(Key::Enter, true);
            c.key(Key::Enter, false);
        } else {
            let done = c.keyboard_done_rect().unwrap();
            tap_ui(&mut c, done, time + 200);
        }
        assert!(!c.typing_text());
        let _ = c.frame();
        c.set_insets(SafeArea::ZERO, 0);
        let _ = c.frame();
        assert!(c.setup_targets.rect_of(&selected).is_some());
    }

    // Scrolling away deliberately while searching must stick.
    let search = c.setup_targets.rect_of(&SetupHit::SearchField).unwrap();
    tap_ui(&mut c, search, 1000);
    let _ = c.frame();
    c.scroll_picker_px(-2000);
    let _ = c.frame();
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    let _ = c.frame();
    assert_eq!(c.shell.picker.scroll_px, 0);
    assert!(c.setup_targets.rect_of(&SetupHit::PickMap(0)).is_some());
}

#[test]
fn compact_picker_opens_at_the_selected_mod_map_after_a_long_installed_list() {
    use glasnost_ui::mappick::Sort;

    let mut c = compact_setup_with_packaged_maps();
    for (size, sort) in [
        ((393, 852), Sort::Listed),
        ((852, 393), Sort::Listed),
        ((852, 393), Sort::Name),
    ] {
        c.resize(size);
        c.shell.picker.query.sort = sort;
        c.setup_press(SetupHit::OpenMaps);
        let _ = c.frame();
        for i in [28, 29] {
            let r = c
                .setup_targets
                .rect_of(&SetupHit::PickMap(i))
                .expect("mod map in view");
            assert_eq!(c.setup_targets.hit(r.centre()), Some(SetupHit::PickMap(i)));
        }
        if sort == Sort::Listed {
            let bottom = c.shell.picker.scroll_px;
            assert_eq!(bottom, c.scroll_metrics.max_scroll());
            c.wheel(-1);
            let _ = c.frame();
            assert_eq!(c.shell.picker.scroll_px, bottom);
            c.wheel(1);
            let _ = c.frame();
            let (_, pitch) = glasnost_ui::mappick::MapPicker::list_metrics(size);
            assert_eq!(c.shell.picker.scroll_px, bottom - 3 * pitch);
            c.setup_press(SetupHit::Map(1));
            let _ = c.frame();
            assert!(c.setup_targets.rect_of(&SetupHit::PickMap(29)).is_some());
            c.setup_press(SetupHit::Map(-1));
            let _ = c.frame();
            // Rotate the phone with the list still open.
            c.resize((size.1, size.0));
            let _ = c.frame();
            let r = c
                .setup_targets
                .rect_of(&SetupHit::PickMap(28))
                .expect("selection after rotation");
            assert_eq!(c.setup_targets.hit(r.centre()), Some(SetupHit::PickMap(28)));
        }
        c.setup_press(SetupHit::MapsDone);
    }
}

#[test]
fn returning_from_a_resized_generator_keeps_the_mod_map_in_view() {
    let mut c = compact_setup_with_packaged_maps();
    c.resize((960, 600));
    c.setup_press(SetupHit::OpenMaps);
    let selected = SetupHit::PickMap(28);
    let _ = c.frame();
    assert!(c.setup_targets.rect_of(&selected).is_some());

    press(&mut c, GenHit::Open);
    c.resize((393, 852));
    let _ = c.frame();
    press(&mut c, GenHit::Back);
    let _ = c.frame();
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 28);
    assert!(c.setup_targets.rect_of(&selected).is_some());

    // At the same size, preserve a deliberate scroll away from that map.
    c.scroll_picker_px(-2000);
    let _ = c.frame();
    press(&mut c, GenHit::Open);
    press(&mut c, GenHit::Back);
    let _ = c.frame();
    assert_eq!(c.shell.picker.scroll_px, 0);
    assert!(c.setup_targets.rect_of(&SetupHit::PickMap(0)).is_some());
}

#[test]
fn a_tall_picker_keeps_the_last_mod_map_visible_on_return_to_desktop() {
    let mut c = compact_setup_with_packaged_maps();
    c.resize((600, 1280));
    c.setup_press(SetupHit::OpenMaps);
    let _ = c.frame();
    c.setup_press(SetupHit::Map(1));
    let selected = SetupHit::PickMap(29);
    let _ = c.frame();
    assert!(c.setup_targets.rect_of(&selected).is_some());

    // The tall touch list fits more rows than the fixed desktop panel.
    c.resize((1280, 600));
    let _ = c.frame();
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 29);
    assert!(c.setup_targets.rect_of(&selected).is_some());
    // A deliberate wheel scroll away from that selection must still stick.
    c.wheel(1);
    let _ = c.frame();
    assert!(c.setup_targets.rect_of(&selected).is_none());
    c.wheel(-1);
    let _ = c.frame();
    assert!(c.setup_targets.rect_of(&selected).is_some());
}

#[test]
fn maps_and_designs_keep_independent_slots_and_temporary_search() {
    let mut c = base();
    let installed = c.install.as_ref().unwrap().map_hashes.clone();
    c.settings.maps.search = "North".into();
    c.shell.picker.query = c.settings.maps.clone();
    let manifest = json!({"schema":1,"name":"Lake",
        "maps":[{"name":"Quartz","file":"a.map"},{"name":"Amber","file":"b.map"}],
        "generators":[{"name":"Broken","file":"x.lua"},{"name":"Rings","file":"y.lua"}]});
    let source = include_str!("../../../../docs/dev/lua-mapgen.md")
        .split_once("```lua")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let a = tiny().text();
    let mut b = tiny();
    b.preview = Some(vec![40; 12]);
    let b = b.text();
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("a.map", a.as_bytes()),
            ("b.map", b.as_bytes()),
            ("x.lua", b"return"),
            ("y.lua", source.as_bytes()),
        ]),
    );
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 1);
    assert!(c.shell.picker.query.search.is_empty());
    let quartz = upload(&mut c);
    c.setup_press(SetupHit::OpenMaps);
    c.setup_press(SetupHit::PickMap(2));
    c.update(0);
    let amber = upload(&mut c);
    assert_ne!(quartz, amber);
    press(&mut c, GenHit::Open);
    assert!(c.generation.draft.is_none());
    assert!(c.frame().0.texts().contains(&"Mod Broken"));
    press(&mut c, GenHit::Design(1));
    press(&mut c, GenHit::Starts(1));
    press(&mut c, GenHit::Preview);
    let draft = content_hash(&c.generation.draft.as_ref().unwrap().map.bytes);
    let preview = upload(&mut c);
    assert!(c.frame().0.texts().contains(&"Mod Rings"));
    press(&mut c, GenHit::Use);
    assert_eq!(upload(&mut c), preview);
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 3);
    assert_eq!(c.map_list.entries()[3].starts, 5);
    assert_eq!(c.install.as_ref().unwrap().map_hashes, installed);
    for (at, id) in [
        (3, draft),
        (2, content_hash(b.as_bytes())),
        (1, content_hash(a.as_bytes())),
        (0, installed[0].clone()),
    ] {
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        c.setup_press(SetupHit::PickMap(at));
        c.setup_press(SetupHit::MapsDone);
        start(&mut c);
        assert_eq!(c.session.as_ref().unwrap().map_id, id);
        leave(&mut c);
    }
    assert_eq!(c.settings.maps.search, "North");
    c.select_mod(ModChoice::Remove);
    finish(&mut c);
    assert_eq!(c.shell.picker.query.search, "North");
    assert_eq!(c.map_list.entries().len(), 1);
    assert_eq!(c.previews.kept(), 0);
    assert!(c.generation.selected.is_none());
}

#[test]
fn mod_countries_do_not_change_the_map_pack_or_builtin_design_order() {
    use glasnost_mapgen::{Pack, generators};

    let mut c = base();
    let countries = |c: &Client| Pack::from_countries(&c.install.as_ref().unwrap().setup.countries);
    assert_eq!(countries(&c), Pack::Yuri);
    // spec: S-0412 claim 15. Add three playable countries with the names
    // used to recognise the Free Pack, leaving the actual terrain alone.
    let patch = br#"{"schema":1,"mode":"patch","sim":{"countries":{
        "Averne":{"$copy":"East"},"Dravik":{"$copy":"East"},"Lithe":{"$copy":"West"}
    }}}"#;
    let manifest = br#"{"schema":1,"name":"Dawn","rules":["setup.jsonc"],
        "generators":[{"name":"Reef","file":"reef.lua"}]}"#;
    let script = concat!(
        "if map.pack ~= 'yr' then return end\n",
        include_str!("../../examples/signal_reach/content/crosscurrent.lua")
    );
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest),
            ("setup.jsonc", patch),
            ("reef.lua", script.as_bytes()),
        ]),
    );
    assert_eq!(countries(&c), Pack::Free);
    c.setup_press(SetupHit::OpenMaps);
    press(&mut c, GenHit::Open);
    assert!(c.generation.draft.is_some(), "{:?}", c.frame().0.texts());
    press(&mut c, GenHit::Design(1));
    assert!(
        c.frame()
            .0
            .texts()
            .contains(&generators(Pack::Yuri)[0].name)
    );
}

#[test]
fn a_missing_theater_reports_a_skirmish_error_and_allows_another_map() {
    let mut c = base();
    // The test installation has temperate and snow tiles only.
    let map = tiny().text().replace("TEMPERATE", "URBAN");
    let manifest = br#"{"schema":1,"name":"Dawn","maps":[{"name":"City","file":"city.map"}]}"#;
    enter(
        &mut c,
        chosen(&[("mod.json", manifest), ("city.map", map.as_bytes())]),
    );
    c.setup_press(SetupHit::Start_);
    finish(&mut c);
    assert_eq!(c.shell.screen, Screen::Setup, "{}", c.status);
    let text = c.frame().0.texts().join(" ");
    assert!(
        text.contains("URBAN tile catalogue") && !text.contains("sandbox"),
        "{text}"
    );
    c.setup_press(SetupHit::OpenMaps);
    c.setup_press(SetupHit::PickMap(0));
    c.setup_press(SetupHit::MapsDone);
    assert!(!c.frame().0.texts().join(" ").contains("tile catalogue"));
    start(&mut c);
}

#[test]
fn map_and_generator_also_play_independently() {
    let mut c = base();
    let rules = c.install.as_ref().unwrap().rules_hash.clone();
    let map = tiny().text();
    enter(
        &mut c,
        chosen(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Dawn","maps":[{"name":"Quartz","file":"x.map"}]}"#,
            ),
            ("x.map", map.as_bytes()),
        ]),
    );
    start(&mut c);
    assert_eq!(
        c.session.as_ref().unwrap().map_id,
        content_hash(map.as_bytes())
    );
    leave(&mut c);
    c.select_mod(ModChoice::Remove);
    finish(&mut c);
    enter(
        &mut c,
        chosen(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Dawn","generators":[{"name":"Reef","file":"reef.lua"}]}"#,
            ),
            (
                "reef.lua",
                include_bytes!("../../examples/signal_reach/content/crosscurrent.lua"),
            ),
        ]),
    );
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
    c.setup_press(SetupHit::OpenMaps);
    press(&mut c, GenHit::Open);
    let id = content_hash(&c.generation.draft.as_ref().unwrap().map.bytes);
    press(&mut c, GenHit::Use);
    start(&mut c);
    assert_eq!(c.session.as_ref().unwrap().map_id, id);
    assert_eq!(c.install.as_ref().unwrap().rules_hash, rules);
}

#[path = "client_mod_lane.rs"]
mod free_pack;

#[test]
fn gameplay_only_mod_starts_afresh_without_a_lua_seat_and_removes_cleanly() {
    let mut c = base();
    let plain = |c: &mut Client| {
        c.menu_press(MenuHit::Skirmish);
        start(c);
        let g = &mut c.session.as_mut().unwrap().play.game;
        assert_eq!(g.gameplay_script_count(), 0);
        g.step();
        let bytes = g.save();
        leave(c);
        bytes
    };
    let before = plain(&mut c);
    let manifest = br#"{"schema":1,"name":"Wind","scripts":[
        {"file":"start.lua","events":["start"]},
        {"file":"timer.lua","every":1}]}"#;
    c.select_mod(chosen(&[
        ("mod.json", manifest),
        (
            "start.lua",
            b"if memory.once then missing() end memory.once = true game.notify('Begin')",
        ),
        (
            "timer.lua",
            b"if memory.once then missing() end game.notify('Guest')",
        ),
    ]));
    finish(&mut c);
    assert!(c.frame().0.texts().join(" ").contains("Gameplay Lua"));
    assert!(c.status.contains("automatically"), "{}", c.status);
    assert!(c.status.contains("Deathmatch off"), "{}", c.status);
    let scripts = c.active_mod().unwrap().scripts.clone();
    for _ in 0..2 {
        c.menu_press(MenuHit::Skirmish);
        start(&mut c);
        let play = &mut c.session.as_mut().unwrap().play;
        assert_eq!(play.game.gameplay_script_count(), 2);
        assert!(
            play.game
                .seats()
                .iter()
                .all(|s| s.choice().script != glasnost_ai::lua::ID)
        );
        let initial = play.capture.snapshots().next().unwrap();
        let g = &play.game;
        let captured = Game::load_with_scripts(
            &initial.bytes,
            g.world.rules_arc(),
            g.world.catalogue.clone().unwrap(),
            None,
            &scripts,
        )
        .unwrap();
        assert_eq!(captured.state_hash(), g.state_hash());
        play.status_font = Some(idle_loop_tests::test_status_font());
        play.status_width = 600;
        play.step();
        assert_eq!(play.game.gameplay_faults().count(), 0);
        assert_eq!(play.game.gameplay_notices(), ["Begin", "Guest"]);
        assert!(play.messages.iter().any(|m| m.text() == "Mod / Begin"));
        play.status_width = 1;
        play.step();
        assert!(
            !play
                .status_problems
                .iter()
                .any(|message| message.contains("Guest"))
        );
        leave(&mut c);
    }
    c.select_mod(ModChoice::Remove);
    finish(&mut c);
    assert!(c.active_mod().is_none());
    assert_eq!(plain(&mut c), before);
}

#[test]
fn four_start_faults_remain_visible_on_a_compact_battlefield() {
    let mut c = base();
    let manifest = br#"{"schema":1,"name":"Wind","scripts":[
        {"file":"one.lua","events":["start"]},
        {"file":"two.lua","events":["start"]},
        {"file":"three.lua","events":["start"]},
        {"file":"four.lua","events":["start"]}]}"#;
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest),
            ("one.lua", b"missing()"),
            ("two.lua", b"\nmissing()"),
            ("three.lua", b"\n\nmissing()"),
            ("four.lua", b"\n\n\nmissing()"),
        ]),
    );
    start(&mut c);
    let play = &mut c.session.as_mut().unwrap().play;
    play.status_font = Some(idle_loop_tests::test_status_font());
    play.status_view(320, false);
    play.step();
    assert_eq!(play.game.gameplay_faults().count(), 4);
    let messages: Vec<_> = play.messages.iter().map(|m| m.text()).collect();
    for i in 1..=4 {
        assert!(
            messages.contains(&format!("Script {i} stopped (tick 0, line {i})")),
            "{messages:?}"
        );
    }
}

#[test]
fn all_gameplay_faults_are_reported_once_and_take_precedence_over_guest_notices() {
    let mut c = base();
    let manifest = br#"{"schema":1,"name":"Wind","scripts":[
        {"file":"one.lua","events":["start"]},
        {"file":"two.lua","every":1},
        {"file":"three.lua","every":1}]}"#;
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest),
            ("one.lua", b"missing()"),
            ("two.lua", b"memory.bad = {}"),
            ("three.lua", b"game.notify('Guest')"),
        ]),
    );
    start(&mut c);
    let play = &mut c.session.as_mut().unwrap().play;
    play.status_font = Some(idle_loop_tests::test_status_font());
    play.status_width = 1000;
    for tick in 0..10 {
        if tick == 1 {
            // The first update sets the clock origin for the initial errors.
            play.update_messages(60_000);
        }
        play.step();
        assert_eq!(play.game.gameplay_notices(), ["Guest"]);
        assert_eq!(play.game.gameplay_faults().count(), 2);
        let messages: Vec<_> = play.messages.iter().map(|m| m.text()).collect();
        for n in 1..=2 {
            assert_eq!(
                messages
                    .iter()
                    .filter(|s| s
                        .starts_with(&format!("Gameplay script {n} stopped at tick {}", n - 1)))
                    .count(),
                1
            );
        }
        assert!(!messages.iter().any(|s| s.contains("Guest")));
    }
    play.update_messages(70_000);
    play.step();
    assert!(play.messages.iter().any(|m| m.text() == "Mod / Guest"));
    assert!(!play.messages.iter().any(|m| m.text().contains("stopped")));
    assert!(play.failed.is_none());
}

#[test]
fn named_mod_ais_default_in_skirmish_run_distinct_seats_and_clear_on_remove() {
    let mut c = base();
    let manifest = br#"{"schema":1,"name":"DualAI","ais":[
        {"name":"Rusher","file":"rusher.lua"},
        {"name":"Turtle","file":"turtle.lua"}
    ]}"#;
    let rusher = b"memory.role = 'rusher'; memory.n = (memory.n or 0) + 1";
    let turtle = b"memory.role = 'turtle'; memory.n = (memory.n or 0) + 2";
    enter(
        &mut c,
        chosen(&[
            ("mod.json", manifest),
            ("rusher.lua", rusher),
            ("turtle.lua", turtle),
        ]),
    );
    // Mod with only `ais` populates SetupRules.mod_ais and defaults slot 1 to MOD_ID_BASE.
    assert_eq!(
        c.install.as_ref().unwrap().setup.mod_ais,
        vec!["Rusher", "Turtle"]
    );
    let base_id = glasnost_ai::scripts::MOD_ID_BASE;
    assert_eq!(c.shell.setup.as_ref().unwrap().slots[1].ai.script, base_id);
    // Watch match: seat 0 = Rusher, seat 1 = Turtle.
    c.setup_press(SetupHit::Kind(0, 1));
    c.shell.setup.as_mut().unwrap().slots[0].ai.script = base_id;
    c.setup_press(SetupHit::Script(1, 1));
    assert_eq!(
        c.shell.setup.as_ref().unwrap().slots[1].ai.script,
        base_id + 1
    );
    let programs = c.active_mod().unwrap().ai_programs();
    start(&mut c);
    let s = c.session.as_mut().unwrap();
    let g = &mut s.play.game;
    assert!(g.replay().rules_hash.contains(":luas:"));
    for _ in 0..30 {
        g.step();
    }
    assert!(g.lua_faults().next().is_none());
    let (save, hash) = g.save_and_state_hash();
    let rules = g.world.rules_arc();
    let catalog = g.world.catalogue.clone().unwrap();
    let loaded =
        Game::load_with_all_scripts(&save, rules.clone(), catalog.clone(), None, &programs, &[])
            .unwrap();
    assert_eq!(loaded.state_hash(), hash);
    let g = &s.play.game;
    let replayed = Game::run_replay_with_all_scripts(
        g.replay(),
        rules,
        &s.loaded.map,
        catalog,
        None,
        &programs,
        &[],
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), hash);

    // Leaving and removing the mod clears mod_ais and restores normal skirmish defaults.
    c.session_event(SessionEvent::Leave);
    c.select_mod(ModChoice::Remove);
    finish(&mut c);
    assert!(c.install.as_ref().unwrap().setup.mod_ais.is_empty());
    c.menu_press(MenuHit::Skirmish);
    assert_eq!(
        c.shell.setup.as_ref().unwrap().slots[1].ai.script,
        glasnost_sim::world::AiSeat::DEFAULT_SCRIPT
    );
}

#[path = "client_mod_list_tests.rs"]
mod list;
