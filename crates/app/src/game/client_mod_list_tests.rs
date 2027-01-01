//! Exercise the real picker, draft and Apply boundary with tiny local files.
use super::*;

fn package(name: &str, rule: &[u8]) -> Arc<ModPackage> {
    let manifest = json!({"schema":1,"name":name,"rules":["setup.jsonc"]});
    Arc::new(
        ModPackage::parse(&zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("setup.jsonc", rule),
        ]))
        .unwrap(),
    )
}

fn money(name: &str, credits: u32) -> Arc<ModPackage> {
    let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
        "min_money":2000, "max_money":26000, "money":credits, "money_increment":500, "crates":false
    }}}});
    package(name, rule.to_string().as_bytes())
}

fn scripts(name: &str, text: &str, count: usize) -> Arc<ModPackage> {
    let paths = (0..count).map(|i| format!("s{i}.lua")).collect::<Vec<_>>();
    let entries = paths
        .iter()
        .map(|file| json!({"file":file, "events":["start"]}))
        .collect::<Vec<_>>();
    let manifest = json!({"schema":1,"name":name,"scripts": entries}).to_string();
    let mut files = vec![("mod.json", manifest.as_bytes())];
    files.extend(paths.iter().map(|p| (p.as_str(), text.as_bytes())));
    Arc::new(ModPackage::parse(&zip(&files)).unwrap())
}

fn stage(c: &mut Client, p: Arc<ModPackage>) {
    pick_mod(c);
    let dialog = c.take_mod_picker().unwrap();
    c.mod_picked(dialog, Some(ModChoice::Loaded(p)));
    finish(c);
}

fn replace(c: &mut Client, row: usize, choice: ModChoice) {
    click(c, Action::Replace(row));
    let dialog = c.take_mod_picker().unwrap();
    c.mod_picked(dialog, Some(choice));
    finish(c);
}

fn apply(c: &mut Client) {
    click(c, Action::Apply);
    finish(c);
    assert!(c.idle_menu(), "{}", problem(c));
}

fn credits(c: &mut Client) -> i32 {
    c.menu_press(MenuHit::Skirmish);
    let result = c.shell.setup.as_ref().unwrap().credits;
    c.setup_press(SetupHit::Back);
    result
}

#[test]
fn comic_boom_is_opt_in_and_remains_available_after_removal() {
    let mut c = base();
    assert!(c.library.entries.is_empty() && c.active_mod().is_none());
    for cancel in [true, false] {
        open_manager(&mut c);
        let menu = c.frame().0.texts().join(" ");
        assert!(menu.contains("Comic Boom") && menu.contains("Off") && menu.contains("Enable"));
        click(&mut c, Action::AddBundled);
        finish(&mut c);
        assert!(c.take_mod_picker().is_none());
        assert!(c.library.entries.is_empty() && c.active_mod().is_none());
        assert_eq!(
            c.frame().0.texts().join(" ").matches("Comic Boom").count(),
            1
        );
        if cancel {
            click(&mut c, Action::Cancel);
        } else {
            apply(&mut c);
        }
    }
    let active = c.active_mod().unwrap();
    assert_eq!(active.name(), "Comic Boom");
    assert!(active.effects.vehicle_destroyed.is_some() && active.scripts.is_empty());
    open_manager(&mut c);
    click(&mut c, Action::Toggle(0));
    apply(&mut c);
    assert!(c.active_mod().is_none() && !c.library.entries[0].enabled);
    open_manager(&mut c);
    click(&mut c, Action::Toggle(0));
    apply(&mut c);
    assert!(c.active_mod().unwrap().effects.vehicle_destroyed.is_some());
    remove_mod(&mut c);
    finish(&mut c);
    assert!(c.library.entries.is_empty() && c.active_mod().is_none());
    open_manager(&mut c);
    assert!(c.frame().0.texts().contains(&"Enable"));
}

#[test]
fn the_draft_controls_order_and_cancel_preserves_the_last_playable_setup() {
    let mut c = base();
    let original = credits(&mut c);
    stage(&mut c, money("Shore", 12000));
    stage(&mut c, money("Dawn", 15000));
    assert!(c.active_mod().is_none());
    apply(&mut c);
    assert_eq!(credits(&mut c), 15000);
    let both = c.package.as_ref().unwrap().clone();
    stage(&mut c, money("dawn", 14000));
    assert!(problem(&c).contains("already in the list"));
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), 2);
    click(&mut c, Action::Up(1));
    click(&mut c, Action::Remove(1));
    access_tests::key(&mut c, Key::Escape);
    assert!(c.idle_menu());
    assert!(Arc::ptr_eq(&both, c.package.as_ref().unwrap()));
    assert_eq!(credits(&mut c), 15000);
    open_manager(&mut c);
    click(&mut c, Action::Down(0));
    apply(&mut c);
    assert_eq!(credits(&mut c), 12000);
    open_manager(&mut c);
    click(&mut c, Action::AllOff);
    apply(&mut c);
    assert_eq!(c.library.entries.len(), 2);
    assert!(c.active_mod().is_none());
    assert_eq!(credits(&mut c), original);
    open_manager(&mut c);
    click(&mut c, Action::Toggle(0));
    apply(&mut c);
    assert_eq!(c.active_mod().unwrap().name(), "Dawn");
    assert_eq!(credits(&mut c), 15000);
    c.mount(files());
    finish(&mut c);
    assert!(c.library.entries.is_empty() && c.active_mod().is_none());
}

#[test]
fn disabled_edits_and_readding_identical_bytes_preserve_setup_and_generated_map() {
    let mut c = base();
    let first = money("Dawn", 12000);
    let second = money("Dawn", 16000);
    assert_eq!(first.archive.len(), second.archive.len());
    stage(&mut c, first.clone());
    apply(&mut c);
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    press(&mut c, GenHit::Open);
    press(&mut c, GenHit::Use);
    let map = c.generation.selected.as_ref().unwrap().map.hash.clone();
    c.shell.setup.as_mut().unwrap().credits = 4500;
    c.setup_press(SetupHit::Back);
    let selection = c.package.as_ref().unwrap().clone();
    stage(&mut c, money("Evening", 14000));
    click(&mut c, Action::Toggle(1));
    apply(&mut c);
    assert!(Arc::ptr_eq(&selection, c.package.as_ref().unwrap()));
    assert_eq!(c.library.entries.len(), 2);
    open_manager(&mut c);
    replace(&mut c, 0, ModChoice::Loaded(money("Dawn", 12000)));
    assert!(c.editor.as_ref().unwrap().draft.same_list(&c.library));
    replace(&mut c, 1, ModChoice::Loaded(money("Evening 2", 15000)));
    apply(&mut c);
    assert_eq!(c.library.entries[1].package.name(), "Evening 2");
    assert!(!c.library.entries[1].enabled);
    assert!(Arc::ptr_eq(&selection, c.package.as_ref().unwrap()));
    assert_eq!(c.generation.selected.as_ref().unwrap().map.hash, map);
    assert_eq!(credits(&mut c), 4500);
    open_manager(&mut c);
    click(&mut c, Action::Remove(0));
    stage(&mut c, money("Dawn", 12000));
    assert!(Arc::ptr_eq(
        c.editor.as_ref().unwrap().draft.active().next().unwrap(),
        &first
    ));
    apply(&mut c);
    assert!(Arc::ptr_eq(&selection, c.package.as_ref().unwrap()));
    assert!(Arc::ptr_eq(c.library.active().next().unwrap(), &first));
    assert_eq!(c.generation.selected.as_ref().unwrap().map.hash, map);
    assert_eq!(credits(&mut c), 4500);
    open_manager(&mut c);
    click(&mut c, Action::Remove(1));
    stage(&mut c, second);
    apply(&mut c);
    assert!(c.generation.selected.is_none());
    assert_eq!(credits(&mut c), 16000);
}

#[test]
fn replacement_keeps_the_chosen_slot_and_cannot_displace_the_live_game_until_apply() {
    let mut c = base();
    for (name, amount) in [("Early", 5000), ("Middle", 8000), ("Late", 12500)] {
        stage(&mut c, money(name, amount));
    }
    click(&mut c, Action::Toggle(2));
    apply(&mut c);
    let live = c.package.as_ref().unwrap().clone();
    assert_eq!(credits(&mut c), 8000);
    open_manager(&mut c);
    // The target may reuse its own name, but cannot take another row's,
    // including the name of a disabled mod.
    replace(&mut c, 1, ModChoice::Loaded(money("late", 13000)));
    assert!(problem(&c).contains("already in the list"));
    assert!(c.editor.as_ref().unwrap().draft.same_list(&c.library));
    let bad = br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Unknown":{"damage":77}}}}"#;
    replace(&mut c, 1, ModChoice::Loaded(package("Middle", bad)));
    click(&mut c, Action::Apply);
    finish(&mut c);
    assert!(problem(&c).contains("Unknown"), "{}", problem(&c));
    assert!(Arc::ptr_eq(&live, c.package.as_ref().unwrap()));
    let replacement = money("Middle", 17500);
    replace(&mut c, 1, ModChoice::Loaded(replacement.clone()));
    let draft = &c.editor.as_ref().unwrap().draft;
    assert_eq!(draft.entries.len(), 3);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Toggle(1))));
    for i in [0, 2] {
        assert!(Arc::ptr_eq(
            &draft.entries[i].package,
            &c.library.entries[i].package
        ));
    }
    assert!(Arc::ptr_eq(&draft.entries[1].package, &replacement));
    assert!(!draft.entries[2].enabled);
    assert!(Arc::ptr_eq(&live, c.package.as_ref().unwrap()));
    click(&mut c, Action::Cancel);
    assert_eq!(credits(&mut c), 8000);
    open_manager(&mut c);
    replace(&mut c, 1, ModChoice::Loaded(replacement));
    apply(&mut c);
    assert_eq!(credits(&mut c), 17500);
    open_manager(&mut c);
    click(&mut c, Action::Toggle(2));
    apply(&mut c);
    assert_eq!(credits(&mut c), 12500);
}

#[test]
fn replacement_counts_only_the_other_rows_even_at_both_the_slot_and_entry_limit() {
    fn archive(name: &str, extra: usize) -> Vec<u8> {
        let manifest = json!({"schema":1,"name":name,"rules":["setup.jsonc"]}).to_string();
        let names = (0..extra).map(|i| format!("dir{i}/")).collect::<Vec<_>>();
        let mut files = vec![("mod.json", manifest.as_bytes()), ("setup.jsonc", SETUP)];
        files.extend(names.iter().map(|n| (n.as_str(), &b""[..])));
        zip(&files)
    }
    let mut c = base();
    // Fill all 32 local slots and all 2048 local ZIP entries:
    // 4 rows of 498 entries (= 1992) + 28 rows of 2 entries (= 56) = 2048 entries.
    let mut list = ModLibrary::single(Arc::new(ModPackage::parse(&archive("Dawn", 496)).unwrap()));
    for i in 1..4 {
        list.add(Arc::new(
            ModPackage::parse(&archive(&format!("Big {i}"), 496)).unwrap(),
        ))
        .unwrap();
    }
    for i in 4..mod_package::LOCAL_MAX_MODS {
        list.add(money(&format!("Other {i}"), 5000)).unwrap();
    }
    assert_eq!(list.entries.len(), mod_package::LOCAL_MAX_MODS);
    for entry in &mut list.entries {
        entry.enabled = false;
    }
    c.open_mod_manager(list.clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.zip");
    for (bytes, reason) in [
        (b"incomplete".to_vec(), "ZIP"),
        (archive("Dawn", 497), "2048"),
    ] {
        std::fs::write(&path, bytes).unwrap();
        replace(&mut c, 0, ModChoice::File(path.clone()));
        assert!(problem(&c).contains(reason), "{}", problem(&c));
        assert!(c.editor.as_ref().unwrap().draft.same_list(&list));
    }
    std::fs::write(&path, archive("Dawn", 496)).unwrap();
    replace(&mut c, 0, ModChoice::File(path));
    let editor = c.editor.as_ref().unwrap();
    assert!(editor.error.is_none());
    assert_eq!(editor.draft.entries.len(), mod_package::LOCAL_MAX_MODS);
    assert_eq!(editor.draft.entries[0].package.name(), "Dawn");
    assert!(!editor.draft.entries[0].enabled);
    assert_eq!(
        editor.draft.entries[mod_package::LOCAL_MAX_MODS - 1]
            .package
            .name(),
        format!("Other {}", mod_package::LOCAL_MAX_MODS - 1)
    );
}

#[test]
fn cancelled_or_stale_replacements_cannot_change_a_reordered_draft_or_another_dialog() {
    let mut c = base();
    stage(&mut c, money("One", 5000));
    stage(&mut c, money("Two", 7500));
    apply(&mut c);
    open_manager(&mut c);
    let choice = || Some(ModChoice::Loaded(money("New", 12000)));
    click(&mut c, Action::Replace(0));
    let stale = c.take_mod_picker().unwrap();
    click(&mut c, Action::Down(0));
    c.mod_picked(stale, choice());
    assert!(c.job.is_none());
    click(&mut c, Action::Replace(1));
    let dialog = c.take_mod_picker().unwrap();
    c.mod_picked(dialog, None);
    assert!(c.job.is_none());
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[1].package.name(),
        "One"
    );
    click(&mut c, Action::Replace(1));
    let dialog = c.take_mod_picker().unwrap();
    c.mod_picked(dialog, choice());
    let old = pollster::block_on(Box::pin(run_job(c.job.take().unwrap())));
    click(&mut c, Action::Cancel);
    open_manager(&mut c);
    click(&mut c, Action::Replace(0));
    let dialog = c.take_mod_picker().unwrap();
    c.done(old);
    assert!(c.editor.as_ref().unwrap().draft.same_list(&c.library));
    c.mod_picked(dialog, choice());
    finish(&mut c);
    apply(&mut c);
    assert_eq!(c.library.entries[0].package.name(), "New");
    assert_eq!(credits(&mut c), 7500);
}

#[test]
fn a_patch_can_be_added_before_its_dependency_and_fixed_in_place_after_apply() {
    let mut c = base();
    stage(&mut c, money("First", 12500));
    apply(&mut c);
    let saved = c.package.as_ref().unwrap().clone();
    let patch = br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Flare":{"damage":77}}}}"#;
    let add =
        br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Flare":{"$new":true,"damage":31}}}}"#;
    stage(&mut c, package("Brighter", patch));
    assert!(c.editor.as_ref().unwrap().error.is_none());
    click(&mut c, Action::Apply);
    finish(&mut c);
    assert!(
        problem(&c).contains("Brighter - Rules 1 setup.jsonc") && problem(&c).contains("Flare"),
        "{}",
        problem(&c)
    );
    assert!(Arc::ptr_eq(&saved, c.package.as_ref().unwrap()));
    assert_eq!(c.library.entries.len(), 1);
    stage(&mut c, package("New weapons", add));
    click(&mut c, Action::Up(2));
    apply(&mut c);
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    assert_eq!(
        c.session.as_ref().unwrap().play.game.world.rules().weapons["Flare"].damage,
        Some(77)
    );
}

#[test]
fn cancelled_import_and_apply_replies_cannot_replace_the_next_draft_or_game() {
    let mut c = base();
    pick_mod(&mut c);
    let ticket = c.take_mod_picker().unwrap();
    c.mod_picked(ticket, Some(ModChoice::Loaded(money("Old", 5000))));
    let old = c.job.take().unwrap();
    access_tests::key(&mut c, Key::Escape);
    stage(&mut c, money("New", 14000));
    complete(&mut c, old);
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), 1);
    click(&mut c, Action::Apply);
    let old = c.job.take().unwrap();
    click(&mut c, Action::Cancel);
    assert!(c.idle_menu());
    stage(&mut c, money("Current", 16000));
    click(&mut c, Action::Apply);
    let reply = pollster::block_on(Box::pin(run_job(old)));
    assert!(matches!(&reply, Done::Mod { menu: Err(why), .. } if why.contains("cancelled")));
    c.done(reply);
    assert!(c.busy() && c.active_mod().is_none());
    finish(&mut c);
    assert_eq!(credits(&mut c), 16000);
}

#[test]
fn cli_combination_errors_do_not_commit_a_prefix_and_can_be_repaired_or_cancelled() {
    for cancel in [true, false] {
        let mut c = Client::new();
        c.resize((960, 600));
        let mut list = ModLibrary::single(scripts("West", "memory.n = 1", 3));
        list.add(scripts("East", "memory.n = 2", 2)).unwrap();
        c.startup_mod = Some(list);
        c.mount(files());
        finish(&mut c);
        assert!(c.active_mod().is_none() && c.library.entries.is_empty());
        assert!(c.frame().0.texts().join(" ").contains("5 gameplay scripts"));
        assert!(
            c.menu_targets
                .rect_of(&MenuHit::Manage(Action::Apply))
                .is_none()
        );
        if cancel {
            click(&mut c, Action::Cancel);
            assert!(c.idle_menu() && c.library.entries.is_empty());
        } else {
            click(&mut c, Action::Toggle(1));
            apply(&mut c);
            assert_eq!(c.active_mod().unwrap().scripts.len(), 3);
            assert_eq!(c.library.entries.len(), 2);
        }
    }
}

// spec: S-0213 claim 25 (display capacity and expiry).
#[test]
fn four_simultaneous_faults_retain_the_global_number_and_the_full_package_source() {
    let mut c = base();
    let names = [
        "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW1",
        "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW2",
    ];
    for name in names {
        stage(&mut c, scripts(name, "missing()", 2));
    }
    apply(&mut c);
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    let play = &mut c.session.as_mut().unwrap().play;
    play.status_font = Some(idle_loop_tests::test_status_font());
    play.status_view(320, false);
    play.update_messages(0);
    play.step();
    let mut messages = play.visible_messages();
    for n in 1..=4 {
        assert!(
            messages.contains(&format!("Script {n} stopped")),
            "{messages}"
        );
    }
    for t in 1..=4 {
        play.update_messages(t * 8000);
        messages.push_str(&play.visible_messages());
    }
    for n in 0..4 {
        assert!(
            messages.contains(&format!(
                "Script {} / {} #{}",
                n + 1,
                names[n / 2],
                n % 2 + 1
            )),
            "{messages}"
        );
    }
    assert!(play.status_problems.is_empty());
}

#[test]
fn narrow_script_labels_finish_and_surviving_programs_can_send_notices_again() {
    let name = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW";
    for width in [22, 45] {
        let mut c = base();
        stage(&mut c, scripts(name, "missing()", 1));
        let survivor = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"East","scripts":[{"file":"alive.lua","every":1}]}"#,
            ),
            ("alive.lua", b"game.notify('Alive')"),
        ]);
        stage(&mut c, Arc::new(ModPackage::parse(&survivor).unwrap()));
        apply(&mut c);
        c.menu_press(MenuHit::Skirmish);
        start(&mut c);
        let play = &mut c.session.as_mut().unwrap().play;
        play.status_font = Some(idle_loop_tests::test_status_font());
        play.status_view(width, false);
        play.update_messages(0);
        play.step();
        let mut label = String::new();
        for page in 1..=6 {
            play.update_messages(8000 * page);
            label.push_str(&play.visible_messages());
        }
        // spec: S-0213 claim 25. The first width cannot fit a glyph.
        // The second needs more than six lines for the attribution.
        if width == 45 {
            assert!(label.contains(&format!("Script 1 / {name} #1")), "{label}");
        }
        play.status_view(320, true);
        play.step();
        assert!(
            play.visible_messages().contains("Mod / Alive"),
            "{}",
            play.visible_messages()
        );
        assert!(play.status_problems.iter().all(|msg| !msg.contains(name)));
    }
}

#[test]
fn cli_duplicates_show_a_menu_notice_and_keep_both_gameplay_scripts_active() {
    let mut c = Client::new();
    let mut list = ModLibrary::single(scripts("West", "game.notify('Echo')", 1));
    list.add(scripts("East", "game.notify('Echo')", 1)).unwrap();
    c.startup_mod = Some(list);
    c.resize((960, 600));
    c.mount(files());
    finish(&mut c);
    assert!(c.idle_menu());
    for size in [(320, 240), (960, 600)] {
        c.resize(size);
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains("Duplicate Gameplay Lua"), "{text}");
    }
    c.menu_press(MenuHit::Skirmish);
    start(&mut c);
    let play = &mut c.session.as_mut().unwrap().play;
    play.step();
    assert_eq!(play.game.gameplay_notices(), ["Echo", "Echo"]);
    assert_eq!(play.game.gameplay_activations(), [1, 1]);
    leave(&mut c);
    open_manager(&mut c);
    let text = c.frame().0.texts().join(" ");
    assert!(text.contains("#1 (West) and #2 (East)"), "{text}");
    click(&mut c, Action::Toggle(1));
    apply(&mut c);
    let text = c.frame().0.texts().join(" ");
    assert!(
        text.contains("Gameplay Lua") && !text.contains("Duplicate"),
        "{text}"
    );
}

#[test]
fn gameplay_uses_load_order_and_separate_memory_across_packages() {
    let mut c = base();
    stage(&mut c, scripts("One", "memory.n = 1 game.notify('One')", 1));
    stage(
        &mut c,
        scripts(
            "Two",
            "if memory.n then missing() end game.notify('Two')",
            1,
        ),
    );
    apply(&mut c);
    let mut hashes = Vec::new();
    for notices in [["One", "Two"], ["Two", "One"]] {
        c.menu_press(MenuHit::Skirmish);
        start(&mut c);
        let play = &mut c.session.as_mut().unwrap().play;
        hashes.push(play.game.state_hash());
        play.step();
        assert_eq!(play.game.gameplay_notices(), notices);
        assert!(play.game.gameplay_faults().next().is_none());
        leave(&mut c);
        open_manager(&mut c);
        click(&mut c, Action::Up(1));
        apply(&mut c);
    }
    assert_ne!(hashes[0], hashes[1]);
}

const INSET: SafeArea = SafeArea {
    top: 21,
    bottom: 32,
    left: 12,
    right: 12,
};

fn full(c: &mut Client) {
    let mut list = ModLibrary::default();
    for i in 0..8 {
        list.add(money(&format!("Mod {i}"), 10000 + i * 500))
            .unwrap();
    }
    c.resize((320, 480));
    c.set_insets(INSET, 0);
    c.open_mod_manager(list);
    let _ = c.frame();
}

fn press_across_redraw(c: &mut Client, touch: bool, at: Point, change: impl FnOnce(&mut Client)) {
    let m = Modifiers::default();
    if touch {
        c.touch(touch::Phase::Start, 1, at, 10, m);
    } else {
        c.pointer_down(Button::Left, at);
    }
    change(c);
    let _ = c.frame();
    assert_eq!(c.menu_targets.hit(at), Some(MenuHit::Quit));
    if touch {
        c.touch(touch::Phase::End, 1, at, 30, m);
    } else {
        c.pointer_up(Button::Left, at, m);
    }
    assert!(!c.quit && c.idle_menu(), "touch={touch}");
}

#[test]
fn a_press_across_the_folder_load_or_its_redraw_cannot_quit_the_game() {
    for (touch, before) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut c = Client::new();
        c.resize((480, 208));
        c.mount(files());
        let job = c.job.take().unwrap();
        complete(&mut c, job);
        let _ = c.frame();
        assert!(c.busy());
        let at = Point::new(400, 123);
        assert_eq!(c.menu_targets.hit(at), Some(MenuHit::Settings));
        if before {
            press_across_redraw(&mut c, touch, at, finish);
        } else {
            // The folder is ready but the user still sees the previous frame.
            finish(&mut c);
            assert!(c.menu_targets.list.is_empty());
            press_across_redraw(&mut c, touch, at, |_| {});
        }
    }
}

#[test]
fn a_press_across_the_dense_menu_breakpoint_cannot_quit_the_game() {
    for (touch, inset) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut c = base();
        stage(&mut c, money("West", 12000));
        apply(&mut c);
        c.resize((480, 240));
        let _ = c.frame();
        let at = Point::new(400, 145);
        assert_eq!(c.menu_targets.hit(at), Some(MenuHit::Settings));
        press_across_redraw(&mut c, touch, at, |c| {
            if inset {
                c.set_insets(
                    SafeArea {
                        bottom: 1,
                        ..SafeArea::ZERO
                    },
                    0,
                );
            } else {
                c.resize((480, 239));
            }
        });
    }
}

#[test]
fn keyboard_and_pointer_can_edit_the_list_in_short_landscape_windows() {
    use access_tests::key;
    for (size, safe) in [((480, 208), INSET), ((360, 165), SafeArea::ZERO)] {
        let mut c = base();
        c.resize(size);
        c.set_insets(safe, 0);
        stage(&mut c, money("West", 12000));
        apply(&mut c);
        let _ = c.frame();
        let entry = c.menu_targets.rect_of(&MenuHit::Mod).unwrap();
        assert!(entry.h >= 44 && entry.w >= 44, "{size:?} {entry:?}");
        let at = c.ui_scale().rect(entry).centre();
        c.touch(touch::Phase::Start, 1, at, 10, Modifiers::default());
        c.touch(touch::Phase::End, 1, at, 30, Modifiers::default());
        assert!(c.editor.is_some());
        let _ = c.frame();
        for action in [Action::Add, Action::AllOff, Action::Toggle(0)] {
            key(&mut c, Key::Tab);
            assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(action)));
            let rect = c.menu_targets.rect_of(&c.menu_focus.at.unwrap()).unwrap();
            assert_eq!(rect.h, 44);
            assert!(rect.y >= safe.top && rect.bottom() <= size.1 - safe.bottom);
        }
        key(&mut c, Key::Enter);
        assert!(!c.editor.as_ref().unwrap().draft.entries[0].enabled);
        click(&mut c, Action::Toggle(0));
        assert!(c.editor.as_ref().unwrap().draft.entries[0].enabled);
        click(&mut c, Action::Remove(0));
        assert!(c.editor.as_ref().unwrap().draft.entries.is_empty());
    }
}

#[test]
fn moving_or_removing_a_row_keeps_focus_visible_while_over_the_script_limit() {
    use access_tests::key;
    let mut list = ModLibrary::default();
    for i in 0..7 {
        list.add(scripts(&format!("Entry {i}"), "memory.n = 1", 1))
            .unwrap();
    }
    let mut c = base();
    c.resize((320, 480));
    c.set_insets(INSET, 0);
    c.open_mod_manager(list);
    let _ = c.frame();
    for action in [Action::Up(6), Action::Remove(5)] {
        let at = MenuHit::Manage(action);
        for _ in 0..c.menu_targets.stops.len() {
            key(&mut c, Key::Tab);
            if c.menu_focus.at == Some(at) {
                break;
            }
        }
        assert_eq!(c.menu_focus.at, Some(at));
        key(&mut c, Key::Enter);
        let toggled = MenuHit::Manage(Action::Toggle(5));
        assert!(c.editor.as_ref().unwrap().preview.is_err());
        assert_eq!(c.menu_focus.at, Some(toggled));
        assert_eq!(c.menu_targets.rect_of(&toggled).unwrap().h, 44);
    }
}

#[test]
fn keyboard_reveals_each_action_and_follows_moved_and_removed_rows() {
    use access_tests::key;
    let mut c = base();
    full(&mut c);
    let order: Vec<_> = c.menu_targets.stops.iter().map(|s| s.main).collect();
    for stop in order {
        key(&mut c, Key::Tab);
        assert_eq!(c.menu_focus.at, Some(stop));
        let rect = c.menu_targets.rect_of(&stop).unwrap();
        assert_eq!(rect.h, 44);
        assert!(rect.y >= 21 && rect.bottom() <= 480 - 32);
    }
    // Step back past Apply, Cancel, Catalog tab, SaveProfile, AddBundled, Remove(7) and Replace(7).
    key(&mut c, Key::Up);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Cancel)));
    key(&mut c, Key::Up);
    assert_eq!(
        c.menu_focus.at,
        Some(MenuHit::Manage(Action::Tab(
            glasnost_ui::mods::Tab::Catalog
        )))
    );
    for _ in 0..5 {
        key(&mut c, Key::Up);
    }
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Up(7))));
    key(&mut c, Key::Enter);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Toggle(6))));
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[6].package.name(),
        "Mod 7"
    );
    key(&mut c, Key::PageUp);
    assert!(c.menu_targets.rect_of(&c.menu_focus.at.unwrap()).is_none());
    key(&mut c, Key::Enter);
    assert!(c.editor.as_ref().unwrap().draft.entries[6].enabled);
    key(&mut c, Key::Enter);
    assert!(!c.editor.as_ref().unwrap().draft.entries[6].enabled);
    for _ in 0..3 {
        key(&mut c, Key::Tab);
    }
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Replace(6))));
    key(&mut c, Key::Enter);
    let dialog = c.take_mod_picker().unwrap();
    c.mod_picked(dialog, None);
    key(&mut c, Key::Tab);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Remove(6))));
    key(&mut c, Key::Enter);
    assert_eq!(c.menu_focus.at, Some(MenuHit::Manage(Action::Toggle(6))));
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[6].package.name(),
        "Mod 6"
    );
    key(&mut c, Key::Escape);
    assert!(c.library.entries.is_empty() && c.idle_menu());
}

#[test]
fn gestures_stay_with_the_manager_and_focus_loss_cannot_confirm_pending_changes() {
    use touch::Phase;
    let mut c = base();
    full(&mut c);
    let action = |c: &Client, a| {
        c.ui_scale()
            .rect(c.menu_targets.rect_of(&MenuHit::Manage(a)).unwrap())
            .centre()
    };
    let apply = action(&c, Action::Apply);
    let toggle = action(&c, Action::Toggle(0));
    c.pointer_down(Button::Left, toggle);
    c.scroll_screen(120);
    c.pointer_up(Button::Left, toggle, Modifiers::default());
    assert!(c.editor.as_ref().unwrap().draft.entries[0].enabled);
    c.scroll_screen(-120);
    let _ = c.frame();
    c.pointer_down(Button::Left, toggle);
    c.pointer_up(Button::Left, apply, Modifiers::default());
    c.touch(Phase::Start, 1, toggle, 10, Modifiers::default());
    c.touch(Phase::End, 1, apply, 20, Modifiers::default());
    assert!(!c.take_haptic_pulse(), "a drag must not confirm an edit");
    assert!(c.job.is_none() && c.editor.is_some());
    c.pointer_down(Button::Left, apply);
    c.focus(false);
    c.key(Key::Enter, true);
    c.focus(true);
    c.key_event(Key::Enter, true, true);
    c.pointer_up(Button::Left, apply, Modifiers::default());
    assert!(c.job.is_none() && c.editor.is_some());
    c.pointer_down(Button::Left, apply);
    c.resize((320, 490));
    let _ = c.frame();
    c.pointer_up(Button::Left, apply, Modifiers::default());
    assert!(c.job.is_none() && c.editor.is_some());
    c.touch(Phase::Start, 3, toggle, 80, Modifiers::default());
    c.touch(Phase::End, 3, toggle, 90, Modifiers::default());
    assert!(c.take_haptic_pulse());
    assert!(!c.take_haptic_pulse(), "one pulse per edit");
    assert!(!c.editor.as_ref().unwrap().draft.entries[0].enabled);
    c.menu_press(MenuHit::Skirmish);
    c.menu_press(MenuHit::Install);
    assert!(c.shell.screen == Screen::Menu && !c.pick_install);
    c.pointer_down(Button::Left, toggle);
    c.key(Key::Escape, true);
    let _ = c.frame();
    let skirmish = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    c.pointer_up(Button::Left, skirmish.centre(), Modifiers::default());
    assert!(c.idle_menu());
}

#[test]
fn mod_manager_enforces_target_game_renders_metadata_and_auto_sorts() {
    let make = |mut m: serde_json::Value, credits: u32| -> Arc<ModPackage> {
        m["schema"] = json!(1);
        m["rules"] = json!(["setup.jsonc"]);
        let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
            "min_money":2000, "max_money":26000, "money":credits, "money_increment":500, "crates":false
        }}}});
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", m.to_string().as_bytes()),
                ("setup.jsonc", rule.to_string().as_bytes()),
            ]))
            .unwrap(),
        )
    };

    // Synthetic base() install is classified as Yuri's Revenge (countries West/East).
    let mut c = base();
    let free_only = make(
        json!({
            "name": "Free Exclusive",
            "version": "2.0.0",
            "author": "Dev",
            "description": "Only for Free Pack.",
            "target_game": "free"
        }),
        14000,
    );
    stage(&mut c, free_only);
    let text = c.frame().0.texts().join(" ");
    assert!(text.contains("Free Exclusive  v2.0.0"), "{text}");
    assert!(text.contains("by Dev"), "{text}");
    assert!(text.contains("Free Pack"), "{text}");
    assert!(text.contains("Only for Free Pack."), "{text}");
    assert!(
        text.contains("Free Exclusive targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Apply))
            .is_none()
    );
    click(&mut c, Action::Remove(0));

    // Dependency ordering error offers Action::Sort and resolves on click.
    let core = make(
        json!({
            "name": "Core Rules",
            "id": "core-rules",
            "target_game": "yr"
        }),
        12000,
    );
    let addon = make(
        json!({
            "name": "Addon Rules",
            "requires": ["core-rules"],
            "target_game": "any"
        }),
        15000,
    );
    stage(&mut c, addon);
    stage(&mut c, core);
    let text = c.frame().0.texts().join(" ");
    assert!(
        text.contains("Addon Rules must load after 'Core Rules' (core-rules)."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Apply))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Sort))
            .is_some()
    );

    click(&mut c, Action::Sort);
    let _ = c.frame();
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Sort))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Apply))
            .is_some()
    );
    apply(&mut c);
    // Core Rules (12000) loads before Addon Rules (15000), so Addon wins.
    assert_eq!(credits(&mut c), 15000);
}

#[test]
fn persisted_library_profiles_cli_override_and_incompatible_fallback() {
    use crate::game::mod_store::MemoryModStore;

    let store = MemoryModStore::new();

    // Session 1: install two mods, save two profiles, switch, delete one, apply.
    let mut c1 = Client::new();
    c1.resize((960, 600));
    c1.attach_mod_store(Box::new(store.clone()));
    c1.mount(files());
    finish(&mut c1);
    let base_credits = credits(&mut c1);

    stage(&mut c1, money("Alpha", 12000));
    stage(&mut c1, money("Beta", 15000));
    // Save Profile 1: [Alpha (on), Beta (on)] -> 15000.
    click(&mut c1, Action::SaveProfile);
    assert_eq!(
        c1.editor.as_ref().unwrap().draft.active_profile(),
        Some("Profile 1")
    );
    // Reorder & turn off Beta -> Save Profile 2: [Beta (off), Alpha (on)] -> 12000.
    click(&mut c1, Action::Toggle(1));
    assert!(c1.editor.as_ref().unwrap().draft.active_profile().is_none());
    click(&mut c1, Action::Up(1));
    click(&mut c1, Action::SaveProfile);
    assert_eq!(
        c1.editor.as_ref().unwrap().draft.active_profile(),
        Some("Profile 2")
    );
    // Cycle to Profile 1 via Switch -> restores [Alpha (on), Beta (on)].
    click(&mut c1, Action::NextProfile);
    assert_eq!(
        c1.editor.as_ref().unwrap().draft.active_profile(),
        Some("Profile 1")
    );
    assert!(c1.editor.as_ref().unwrap().draft.entries[0].enabled);
    assert!(c1.editor.as_ref().unwrap().draft.entries[1].enabled);
    // Switch back to Profile 2 and Apply.
    click(&mut c1, Action::NextProfile);
    assert_eq!(
        c1.editor.as_ref().unwrap().draft.active_profile(),
        Some("Profile 2")
    );
    apply(&mut c1);
    assert_eq!(credits(&mut c1), 12000);
    assert_eq!(c1.library.entries.len(), 2);
    assert_eq!(c1.library.profiles().len(), 2);
    assert_eq!(store.state().unwrap().entries.len(), 2);
    assert_eq!(store.state().unwrap().profiles.len(), 2);

    // Session 2: simulated restart restores persisted library, disabled row and profiles.
    let mut c2 = Client::new();
    c2.resize((960, 600));
    c2.attach_mod_store(Box::new(store.clone()));
    c2.mount(files());
    finish(&mut c2);
    assert!(c2.idle_menu());
    assert_eq!(c2.library.entries.len(), 2);
    assert_eq!(c2.library.entries[0].package.name(), "Beta");
    assert!(!c2.library.entries[0].enabled);
    assert_eq!(c2.library.entries[1].package.name(), "Alpha");
    assert!(c2.library.entries[1].enabled);
    assert_eq!(c2.library.profiles().len(), 2);
    assert_eq!(c2.library.active_profile(), Some("Profile 2"));
    assert_eq!(credits(&mut c2), 12000);

    // Deleting the active profile and clicking Apply persists without reloading the game.
    open_manager(&mut c2);
    click(&mut c2, Action::DeleteProfile);
    assert_eq!(c2.editor.as_ref().unwrap().draft.profiles().len(), 1);
    assert!(c2.editor.as_ref().unwrap().draft.active_profile().is_none());
    apply(&mut c2);
    assert_eq!(store.state().unwrap().profiles.len(), 1);
    assert_eq!(credits(&mut c2), 12000);

    // Session 3: CLI --mod (`startup_mod`) applies without clobbering the persisted library.
    let mut c3 = Client::new();
    c3.resize((960, 600));
    c3.attach_mod_store(Box::new(store.clone()));
    c3.startup_mod = Some(ModLibrary::single(money("CliOverride", 19000)));
    c3.mount(files());
    finish(&mut c3);
    assert!(c3.idle_menu());
    assert_eq!(credits(&mut c3), 19000);
    assert_eq!(c3.active_mod().unwrap().name(), "CliOverride");
    // Persisted store still holds Alpha & Beta untouched!
    let saved = store.state().unwrap();
    assert_eq!(saved.entries.len(), 2);
    assert_eq!(saved.entries[1].name, "Alpha");

    // Session 4: persisted mod targeting Free Pack fails safely on a YR install.
    let free_store = MemoryModStore::new();
    let free_manifest = json!({
        "schema": 1,
        "name": "Free Pack Only",
        "target_game": "free",
        "rules": ["setup.jsonc"]
    });
    let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
        "min_money":2000, "max_money":26000, "money":14500, "money_increment":500, "crates":false
    }}}});
    let free_pkg = Arc::new(
        ModPackage::parse(&zip(&[
            ("mod.json", free_manifest.to_string().as_bytes()),
            ("setup.jsonc", rule.to_string().as_bytes()),
        ]))
        .unwrap(),
    );
    let mut free_lib = ModLibrary::single(free_pkg);
    free_lib.save_profile(Some("FreePreset")).unwrap();
    let state = crate::game::mod_store::PersistedState::from_library(&free_lib);
    let zips = crate::game::mod_store::collect_library_zips(&free_lib);
    free_store.save(&state, &zips).unwrap();

    let mut c4 = Client::new();
    c4.resize((960, 600));
    c4.attach_mod_store(Box::new(free_store.clone()));
    c4.mount(files());
    finish(&mut c4);
    // Stays on playable base game with a non-fatal notice, library & store preserved!
    assert!(c4.idle_menu());
    assert!(c4.active_mod().is_none());
    assert_eq!(credits(&mut c4), base_credits);
    assert_eq!(c4.library.entries.len(), 1);
    assert_eq!(c4.library.profiles().len(), 1);
    assert!(
        c4.status.contains("Saved mods not applied") && c4.status.contains("Free Pack"),
        "{}",
        c4.status
    );
    assert_eq!(free_store.state().unwrap().entries.len(), 1);
}

#[test]
fn failed_startup_restore_shows_pending_allows_retry_and_probe_reflects_mounted_package() {
    use crate::game::mod_store::MemoryModStore;

    let store = MemoryModStore::new();
    // Valid mod archive that passes ModPackage::parse and resolve_for, but fails prepare_with_rules.
    let bad_rules = br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Unknown":{"damage":77}}}}"#;
    let bad_pkg = package("BrokenRule", bad_rules);
    let lib = ModLibrary::single(bad_pkg);
    let state = crate::game::mod_store::PersistedState::from_library(&lib);
    let zips = crate::game::mod_store::collect_library_zips(&lib);
    store.save(&state, &zips).unwrap();

    let mut c = Client::new();
    c.resize((960, 600));
    c.attach_mod_store(Box::new(store));
    c.mount(files());
    finish(&mut c);

    // Base game stayed mounted; library keeps the unapplied enabled entry so the user can inspect/fix it.
    assert!(c.idle_menu());
    assert!(c.active_mod().is_none());
    assert_eq!(c.library.entries.len(), 1);
    assert!(c.library.entries[0].enabled);
    assert_eq!(c.mods_probe(), "closed/0");
    assert!(c.status.contains("Saved mods not applied"), "{}", c.status);

    // Opening Mods must show "Pending" (not "Applied") and probe active=0 (mounted), draft_active=1.
    open_manager(&mut c);
    let text = c.frame().0.texts().join(" ");
    assert!(text.contains("Pending"), "{text}");
    assert!(!text.contains("Applied"), "{text}");
    assert_eq!(c.mods_probe(), "draft/0/1/1");

    // Clicking Apply WITHOUT toggling retries Job::Mod instead of returning early!
    click(&mut c, Action::Apply);
    assert!(
        c.job.is_some(),
        "Apply must retry Job::Mod after failed restore"
    );
    finish(&mut c);
    assert!(problem(&c).contains("Unknown"), "{}", problem(&c));
    assert!(c.active_mod().is_none());
    assert_eq!(c.mods_probe(), "rejected/0/1/1");

    // Replacing with a valid mod and applying mounts it and updates mods_probe to 1.
    replace(&mut c, 0, ModChoice::Loaded(money("FixedRule", 14000)));
    apply(&mut c);
    assert_eq!(c.mods_probe(), "closed/1");
    assert_eq!(credits(&mut c), 14000);
}

#[test]
fn late_web_hydration_does_not_clobber_user_edits_and_remount_rearms_hydration() {
    use crate::game::mod_store::{HydrateOutcome, Hydrated};

    // 1. User opens Mods, adds and removes a mod, applies empty library; late startup hydration must NOT clobber.
    let mut c = base();
    stage(&mut c, money("UserMod", 13000));
    click(&mut c, Action::Remove(0));
    apply(&mut c);
    assert!(c.library.entries.is_empty() && c.active_mod().is_none());

    c.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
        library: ModLibrary::single(money("StaleSaved", 16000)),
        warnings: Vec::new(),
        had_io_error: false,
    }));
    assert!(c.job.is_none());
    assert!(c.library.entries.is_empty());
    assert!(c.active_mod().is_none());

    // 2. Delivering Empty while web store is attached marks hydration finished so a later reply is ignored.
    let mut c2 = base();
    c2.set_web_mod_store_attached(true);
    c2.web_mod_store_loaded(HydrateOutcome::Empty);
    c2.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
        library: ModLibrary::single(money("LateMod", 17000)),
        warnings: Vec::new(),
        had_io_error: false,
    }));
    assert!(c2.job.is_none());
    assert!(c2.library.entries.is_empty());

    // 3. After remounting a folder on web, reset_web_mod_store_for_remount re-arms hydration.
    assert!(c2.reset_web_mod_store_for_remount());
    c2.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
        library: ModLibrary::single(money("RestoredAfterSwitch", 15500)),
        warnings: Vec::new(),
        had_io_error: false,
    }));
    finish(&mut c2);
    assert_eq!(c2.active_mod().unwrap().name(), "RestoredAfterSwitch");
    assert_eq!(credits(&mut c2), 15500);
}

#[test]
fn profile_bar_focus_moves_off_save_when_reaching_max_profiles_and_size_errors_distinguish_caps() {
    let mut c = base();
    stage(&mut c, money("Alpha", 12000));
    for _ in 0..mod_package::MAX_PROFILES {
        click(&mut c, Action::SaveProfile);
    }
    assert_eq!(
        c.editor.as_ref().unwrap().draft.profiles().len(),
        mod_package::MAX_PROFILES
    );
    assert_eq!(
        c.menu_focus.at,
        Some(MenuHit::Manage(Action::DeleteProfile))
    );
    let _ = c.frame();
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::SaveProfile))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::DeleteProfile))
            .is_some()
    );

    // Single-file > 64 MiB vs aggregate local library cap (256 MiB) produce distinct messages.
    let single_err = ModPackage::check_file_size(
        mod_package::MAX_BYTES as u64 + 1,
        mod_package::MAX_BYTES,
        mod_package::LOCAL_MAX_BYTES,
    )
    .unwrap_err();
    assert!(single_err.contains("no larger than 64 MiB"), "{single_err}");

    let library_err = ModPackage::check_file_size(
        10 * 1024 * 1024,
        5 * 1024 * 1024,
        mod_package::LOCAL_MAX_BYTES,
    )
    .unwrap_err();
    assert!(library_err.contains("256 MiB"), "{library_err}");
}

#[test]
fn mod_dir_reload_picks_up_edits_and_preserves_old_mod_on_invalid_edit() {
    use mod_package::ModInput;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("dev_mod");
    std::fs::create_dir(&dir).unwrap();
    let write_mod = |credits: u32| {
        std::fs::write(
            dir.join("mod.json"),
            json!({"schema": 1, "name": "DevFolder", "rules": ["setup.jsonc"]}).to_string(),
        )
        .unwrap();
        let rule = json!({"schema": 1, "mode": "patch", "sim": {"general": {"economy": {
            "min_money": 2000, "max_money": 26000, "money": credits, "money_increment": 500, "crates": false
        }}}});
        std::fs::write(dir.join("setup.jsonc"), rule.to_string()).unwrap();
    };
    write_mod(11500);

    let mut c = base();
    let startup = ModLibrary::read_inputs(&[ModInput::Dir(dir.clone())]).unwrap();
    c.open_mod_manager(startup);
    // Dir-backed row offers Reload (not Replace) and preserves source_dir across Apply.
    let texts = c.frame().0.texts().join(" ");
    assert!(texts.contains("Reload"), "{texts}");
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Reload(0)))
            .is_some()
    );
    apply(&mut c);
    assert_eq!(credits(&mut c), 11500);
    assert_eq!(
        c.library.entries[0].source_dir.as_deref(),
        Some(dir.as_path())
    );

    // Edit files on disk, click Reload without restart, verify updated value after Apply.
    write_mod(14500);
    open_manager(&mut c);
    // Toggle row off first, then reload — Reload must preserve disabled state and slot!
    click(&mut c, Action::Toggle(0));
    click(&mut c, Action::Reload(0));
    finish(&mut c);
    assert!(!c.editor.as_ref().unwrap().draft.entries[0].enabled);
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[0]
            .source_dir
            .as_deref(),
        Some(dir.as_path())
    );
    click(&mut c, Action::Toggle(0));
    apply(&mut c);
    assert_eq!(credits(&mut c), 14500);

    // Break mod.json on disk, click Reload — old valid draft stays intact and diagnostic appears.
    std::fs::write(dir.join("mod.json"), "{ invalid json").unwrap();
    open_manager(&mut c);
    let before_sha = c.editor.as_ref().unwrap().draft.entries[0]
        .package
        .sha256_hex();
    click(&mut c, Action::Reload(0));
    finish(&mut c);
    assert!(problem(&c).contains("mod.json"), "{}", problem(&c));
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[0]
            .package
            .sha256_hex(),
        before_sha
    );
    assert_eq!(
        c.editor.as_ref().unwrap().draft.entries[0]
            .source_dir
            .as_deref(),
        Some(dir.as_path())
    );
}

#[test]
fn lua_map_enforces_cosmetic_only_across_post_startup_paths_and_disabled_reload() {
    let dir = std::env::temp_dir().join(format!(
        "glasnost-lua-map-cosmetic-reload-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let write_cosmetic = || {
        std::fs::write(
            dir.join("mod.json"),
            r#"{"schema":1,"name":"Cosmetic Dir","id":"cos-dir","client_only":true,"tilesets":"tilesets.json"}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("tilesets.json"),
            r#"{"schema":1,"biomes":[{"id":"ash","name":"Ash"}]}"#,
        )
        .unwrap();
    };
    write_cosmetic();

    let mut c = Client::new();
    c.lua_map = Some(Ok("map.ring()".into()));
    c.startup_mod = Some(
        ModLibrary::read_inputs(&[crate::game::mod_package::ModInput::Dir(dir.clone())]).unwrap(),
    );
    c.mount(files());
    finish(&mut c);
    assert!(
        c.active_mod().is_some(),
        "cosmetic startup mod must mount with --lua-map: {}",
        c.status
    );
    assert!(c.offer_mod(), "cosmetic active mod keeps Mods accessible");
    assert!(c.lua_map.is_some());

    // (a) Attempting to add a gameplay mod in the Mod Manager is rejected before entering draft.
    open_manager(&mut c);
    let before_len = c.editor.as_ref().unwrap().draft.entries.len();
    stage(&mut c, money("Gameplay", 9000));
    assert!(
        problem(&c).contains("client-only cosmetic"),
        "expected cosmetic-only rejection: {}",
        problem(&c)
    );
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), before_len);

    // (b) Toggling the cosmetic row OFF, editing its folder on disk to add gameplay rules,
    //     and clicking Reload must be rejected BEFORE mutating editor.draft or fast-committing!
    click(&mut c, Action::Toggle(0));
    assert!(!c.editor.as_ref().unwrap().draft.entries[0].enabled);
    std::fs::write(
        dir.join("mod.json"),
        r#"{"schema":1,"name":"Cosmetic Dir","id":"cos-dir","rules":["setup.jsonc"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("setup.jsonc"),
        r#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":12345}}}}"#,
    )
    .unwrap();
    click(&mut c, Action::Reload(0));
    finish(&mut c);
    assert!(
        problem(&c).contains("client-only cosmetic"),
        "disabled-row reload adding gameplay rules must fail: {}",
        problem(&c)
    );
    assert!(c.editor.as_ref().unwrap().draft.all_local_cosmetic_only());
    click(&mut c, Action::Cancel);

    // (c) Restoring a saved library containing a disabled gameplay mod is rejected
    //     without replacing `self.library` or dropping the active cosmetic mod.
    let mut mixed = ModLibrary::default();
    mixed.add(money("Disabled Gameplay", 8000)).unwrap();
    mixed.entries[0].enabled = false;
    c.apply_restored_library(crate::game::mod_store::Hydrated {
        library: mixed,
        warnings: Vec::new(),
        had_io_error: false,
    });
    assert!(c.library.all_local_cosmetic_only());
    assert!(c.active_mod().is_some());
    assert!(c.lua_map.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}
