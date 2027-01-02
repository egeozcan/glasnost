//! File dialogs are the only boundary substituted in these client tests.
//! Draw and click the same controls used by the desktop and web shells.

use super::*;
use crate::game::client::{
    Key, MenuHit, ModChoice, SetupHit,
    access_tests::{click, key},
    generation_tests, run_job,
};
use glasnost_ui::hud::PauseHit;

pub(in crate::game::client) fn on_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(test)
        .unwrap()
        .join()
        .unwrap();
}

fn finish_jobs(c: &mut Client) {
    if c.job.is_some() {
        let (mut loader, rx) = crate::game::native_jobs::tests::loader();
        while c.job.is_some() {
            loader.dispatch(c);
            let result = rx
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("desktop loader");
            loader.finish(c, result);
        }
    }
}

pub(in crate::game::client) fn settle(c: &mut Client) {
    for _ in 0..10000 {
        finish_jobs(c);
        if !c.files.rebuilding() && c.files.viewer.as_ref().is_none_or(|v| v.seek.is_none()) {
            return;
        }
        c.update(c.clock + 1);
    }
    panic!("file operation did not finish");
}

const CART: &str = "[General]\nBaseUnit=Cart\n[VehicleTypes]\n0=Cart\n[Cart]\nUIName=N:Cart\nOwner=East,West\nStrength=50\nCost=100\n[AudioVisual]\nSellSound=TestChime\n[MultiplayerDialogSettings]\nBases=yes\n";

fn player(pack: bool) -> Client {
    let mut c = Client::new();
    c.cpu_map = pack;
    c.resize((960, 600));
    if pack {
        c.begin_job(Job::Folder(
            std::env::var_os("GLASNOST_FREE_PACK")
                .expect("generated pack")
                .into(),
        ));
    } else {
        c.mount(generation_tests::files_with_rules(CART));
    }
    settle(&mut c);
    c.update(0);
    assert!(c.install.is_some(), "{}", c.status);
    c
}

fn start(c: &mut Client, ticks: i32) {
    c.menu_press(MenuHit::Skirmish);
    c.update(0);
    c.next_seed = 193;
    c.setup_press(SetupHit::Start_);
    settle(c);
    assert_eq!(c.shell.screen, Screen::Game, "{}", c.status);
    let s = c.session.as_mut().unwrap();
    for _ in 0..ticks {
        s.step();
    }
    assert_eq!(s.play.game.replay().ticks, ticks);
    assert!(s.menu_allowed());
}

pub(in crate::game::client) fn panel(c: &mut Client) {
    let _ = c.frame();
    let r = if c.session.is_none() {
        c.menu_targets.rect_of(&MenuHit::Files).unwrap()
    } else {
        if !c.session.as_ref().unwrap().paused {
            key(c, Key::Escape);
        }
        c.session
            .as_ref()
            .unwrap()
            .pause_targets()
            .rect_of(&PauseHit::Files)
            .unwrap()
    };
    click(c, r);
    assert!(c.files.page == Some(Page::Files));
}

pub(in crate::game::client) fn hit(c: &mut Client, hit: Hit) {
    let _ = c.frame();
    let r = c
        .files
        .targets
        .rect_of(&hit)
        .unwrap_or_else(|| panic!("missing {hit:?} ({})", c.files.note));
    click(c, r);
    settle(c);
}

pub(in crate::game::client) fn export(c: &mut Client, hit_kind: Hit) -> Bytes {
    hit(c, hit_kind);
    let req = c
        .take_file_request()
        .unwrap_or_else(|| panic!("missing write ({})", c.files.note));
    let FileDialog::Write { name, data } = req.dialog else {
        panic!("expected write")
    };
    assert!(name.ends_with(if hit_kind == Hit::Export {
        ".greplay"
    } else {
        ".gsave"
    }));
    c.file_answer(req.ticket, Ok(Answer::Written));
    data.into()
}

pub(in crate::game::client) fn read(c: &mut Client, bytes: Bytes) {
    hit(c, Hit::Open);
    let req = c.take_file_request().unwrap();
    assert!(matches!(req.dialog, FileDialog::Open));
    c.file_answer(req.ticket, Ok(Answer::Read(bytes)));
    settle(c);
}

pub(in crate::game::client) fn screen(c: &mut Client, label: &str) {
    if let Some(dir) = std::env::var_os("GLASNOST_MATCH_SCREENS") {
        let path = std::path::Path::new(&dir).join(format!("{label}.png"));
        image::save_buffer(
            path,
            &c.frame_rgba(),
            c.size.0 as u32,
            c.size.1 as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

fn starting_unit(s: &mut Session) -> (glasnost_sim::world::ObjectId, Point) {
    let unit = s
        .play
        .world()
        .objects
        .values()
        .find(|o| o.owner.is_some() && o.on_map)
        .expect("starting unit");
    let (id, pos) = (unit.id, unit.pos);
    let (x, y) = glasnost_render::projection::project_lifted(pos.x, pos.y, pos.z);
    s.set_centre((x, y));
    let (m, v) = (s.map_rect(), s.view());
    let p = Point::new(
        (x - v.origin.0) * m.w / v.size.0 as i32,
        (y - v.origin.1) * m.h / v.size.1 as i32,
    );
    assert_eq!(s.under(p).1, Some(id));
    (id, p)
}

/// The replay can sit at tick zero forever. Its transport and camera
/// must work before the simulation would accept a live order.
fn opening_controls(c: &mut Client) {
    let _ = c.frame();
    let play = c.files.targets.rect_of(&Hit::Play).unwrap();
    c.pointer_moved(c.ui_scale().rect(play).centre());
    let _ = c.frame();
    assert!(
        !c.draws_cursor(),
        "Play must keep the system pointer visible"
    );
    let s = c.session.as_mut().unwrap();
    let hash = s.play.game.state_hash();
    assert_eq!(s.play.game.replay().ticks, 0);
    assert!(glasnost_sim::orders::blocked(&s.play.game.world));
    assert!(s.arrow_event_accepted());
    assert!(s.pan((-32, -40)));
    let (id, p) = starting_unit(s);
    crate::game::client::access_tests::click_at(c, p);
    let s = c.session.as_ref().unwrap();
    assert_eq!(s.play.selection, [id]);
    assert_eq!(s.play.game.state_hash(), hash);
    assert_eq!(
        c.desired_game_stand(),
        Some(glasnost_audio::stand::Stand::Menu)
    );
}

fn round_trip(pack: bool) {
    let mut c = player(pack);
    if pack {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods/Signal-Reach.zip");
        c.select_mod(ModChoice::File(path));
        settle(&mut c);
        assert!(c.active_mod().is_some(), "{}", c.status);
    }
    let ticks = if pack { 176 } else { 80 };
    start(&mut c, ticks);
    let hash = c.session.as_ref().unwrap().play.game.state_hash();
    panel(&mut c);
    if pack {
        hit(&mut c, Hit::Include);
        screen(&mut c, "save");
    }
    let data = export(&mut c, Hit::Save);
    let replay = export(&mut c, Hit::Export);
    drop(c);

    let mut c = player(pack);
    panel(&mut c);
    read(&mut c, data);
    assert!(c.files.page == Some(Page::Review), "{}", c.files.note);
    if pack {
        screen(&mut c, "load");
    }
    hit(&mut c, Hit::Load);
    assert_eq!(c.shell.screen, Screen::Game, "{}", c.files.note);
    let s = c.session.as_ref().unwrap();
    assert!(s.paused && !s.play.watching());
    assert_eq!(s.play.game.state_hash(), hash);
    assert_eq!(
        s.play.credits.shown,
        glasnost_sim::econ::production::available_credits(
            &s.play.game.world,
            s.play.local.unwrap()
        )
        .max(0)
    );
    assert!(s.play.cues.is_empty());
    assert!(c.active_mod().is_none());
    assert_eq!(c.files.active.as_ref().unwrap().package.is_some(), pack);

    panel(&mut c);
    read(&mut c, replay);
    hit(&mut c, Hit::Watch);
    assert!(matches!(c.files.page, Some(Page::Replace(OpenAs::Watch))));
    assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
    hit(&mut c, Hit::Continue);
    assert!(
        c.files.viewer.as_ref().is_some_and(|v| !v.playing),
        "{}",
        c.files.note
    );
    let s = c.session.as_ref().unwrap();
    assert!(s.play.watching());
    assert_eq!(s.play.game.replay().ticks, 0);
    opening_controls(&mut c);
    c.key(Key::Right, true);
    assert!(c.held.contains(&true));
    key(&mut c, Key::Char('h'));
    c.key(Key::Right, false);
    key(&mut c, Key::Escape);
    assert!(!c.held.contains(&true), "Help swallowed the arrow release");
    hit(&mut c, Hit::Timeline);
    let mid = c.session.as_ref().unwrap().play.game.replay().ticks;
    assert!((1..ticks).contains(&mid));
    key(&mut c, Key::Char('b'));
    if pack {
        screen(&mut c, "viewer");
        hit(&mut c, Hit::More);
        screen(&mut c, "viewer-more");
    }
    key(&mut c, Key::PageDown);
    settle(&mut c);
    assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
    assert_eq!(c.shell.screen, Screen::Game);
    key(&mut c, Key::Char('n'));
    settle(&mut c);
    assert_eq!(c.session.as_ref().unwrap().play.game.replay().ticks, mid);
    key(&mut c, Key::Char('d'));
    settle(&mut c);
    assert_eq!(
        c.session.as_ref().unwrap().play.game.replay().ticks,
        mid + 1
    );
    key(&mut c, Key::Char('a'));
    settle(&mut c);
    assert_eq!(c.session.as_ref().unwrap().play.game.replay().ticks, mid);
    key(&mut c, Key::PageUp);
    settle(&mut c);
    opening_controls(&mut c);
    panel(&mut c);
    let annotated = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
    assert_eq!(annotated.core.bookmarks, vec![mid]);
    assert_eq!(annotated.core.journal.ticks, ticks);
    assert!(!c.files.viewer.as_ref().unwrap().dirty);
}

// spec: S-0213 table T2. A command-bar order can be pending at the instant
// of capture. Loading restores the controls, watching never exposes them.
#[test]
fn command_bar_orders_survive_a_save_and_stay_read_only_in_the_viewer() {
    use glasnost_ui::hud::{Command, HudHit};
    on_stack(|| {
        let cheer = |c: &mut Client| {
            let _ = c.frame();
            let s = c.session.as_ref().unwrap();
            let target = s
                .hud_targets()
                .rect_of(&HudHit::Command(Command::Cheer))
                .unwrap();
            assert!(s.layout().command_bar.contains(target.centre()));
            click(c, target);
        };
        let mut c = player(false);
        c.resize((1280, 800));
        start(&mut c, 80);
        cheer(&mut c);
        panel(&mut c);
        let save = export(&mut c, Hit::Save);
        let expected = c.session.as_ref().unwrap().play.game.save();
        let mut c = player(false);
        c.resize((1280, 800));
        panel(&mut c);
        read(&mut c, save);
        hit(&mut c, Hit::Load);
        let _ = c.frame();
        let s = c.session.as_ref().unwrap();
        assert_eq!(s.play.game.save(), expected);
        assert_eq!(s.play.game.replay().orders.len(), 1);
        let resume = s.pause_targets().rect_of(&PauseHit::Resume).unwrap();
        click(&mut c, resume);
        cheer(&mut c);
        panel(&mut c);
        let replay = export(&mut c, Hit::Export);
        let expected = &c.session.as_ref().unwrap().play.game;
        assert_eq!(expected.replay().orders.len(), 2);
        let hash = expected.state_hash();
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, replay);
        hit(&mut c, Hit::Watch);
        for size in [(1280, 800), (360, 700), (710, 304)] {
            c.resize(size);
            let _ = c.frame();
            let s = c.session.as_ref().unwrap();
            assert!(s.layout().command_bar.is_empty());
            assert!(
                !s.hud_targets()
                    .list
                    .iter()
                    .any(|(_, h)| matches!(h, HudHit::Command(_)))
            );
            assert!(c.files.targets.rect_of(&Hit::Timeline).is_some());
        }
        key(&mut c, Key::PageDown);
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
    });
}

#[test]
fn native_close_preserves_dirty_bookmarks_across_cancel_retry_and_quit() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let replay = export(&mut c, Hit::Export);
        c.request_window_close();
        assert!(c.quit);
        let open = || {
            let mut c = player(false);
            panel(&mut c);
            read(&mut c, replay.clone());
            hit(&mut c, Hit::Watch);
            key(&mut c, Key::Char('b'));
            key(&mut c, Key::Space);
            c.request_window_close();
            assert!(!c.quit && c.files.page == Some(Page::Quit));
            assert!(!c.files.viewer.as_ref().unwrap().playing);
            assert!(c.frame().0.texts().join(" ").contains("Discard & quit"));
            c
        };
        let mut c = open();
        screen(&mut c, "close-unsaved");
        hit(&mut c, Hit::Back);
        assert!(c.files.page.is_none() && !c.quit);
        assert!(c.files.viewer.as_ref().unwrap().dirty);
        c.request_window_close();
        hit(&mut c, Hit::Export);
        let req = c.take_file_request().unwrap();
        c.request_window_close();
        assert!(c.files.owns(&req.ticket) && !c.quit);
        c.file_answer(req.ticket, Ok(Answer::Cancelled));
        c.request_window_close();
        assert!(c.files.viewer.as_ref().unwrap().dirty && !c.quit);
        let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(copy.core.bookmarks, [0]);
        assert!(!c.quit);
        assert!(c.frame().0.texts().join(" ").contains("Quit game"));
        screen(&mut c, "close-saved");
        hit(&mut c, Hit::Leave);
        assert!(c.quit);
        let mut discard = open();
        hit(&mut discard, Hit::Leave);
        assert!(discard.quit);
    });
}

#[test]
fn all_compatibility_warnings_are_available_in_the_scrolling_review() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let save = export(&mut c, Hit::Save);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, save);
        let file = &mut c.files.review.as_mut().unwrap().file;
        Arc::make_mut(file).warnings = (1..=5).map(|i| format!("Warning {i}")).collect();
        let text = c.frame().0.texts().join(" ");
        for i in 1..=5 {
            assert!(text.contains(&format!("Warning {i}")), "{text}");
        }
        c.resize((360, 320));
        for _ in 0..5 {
            let _ = c.frame();
            key(&mut c, Key::PageDown);
        }
        assert!(c.frame().0.texts().join(" ").contains("Warning 5"));
        hit(&mut c, Hit::Load);
        assert!(c.session.as_ref().unwrap().paused);
    });
}

#[test]
fn save_after_restart_and_watch_from_a_paused_game() {
    on_stack(|| round_trip(false));
}

#[test]
#[ignore = "requires GLASNOST_FREE_PACK"]
fn portable_mod_after_restart() {
    on_stack(|| round_trip(true));
}

#[test]
fn replacing_a_match_or_leaving_a_replay_needs_a_fresh_zip_choice() {
    use crate::game::mod_package::ModPackage;
    on_stack(|| {
        let zip = terrain_zip("Estuary");
        let mut c = player(false);
        c.select_mod(ModChoice::Loaded(Arc::new(
            ModPackage::parse(&zip).unwrap(),
        )));
        settle(&mut c);
        start(&mut c, 80);
        panel(&mut c);
        hit(&mut c, Hit::Include);
        let bundled = export(&mut c, Hit::Save);
        assert!(c.files.include);
        read(&mut c, bundled);
        hit(&mut c, Hit::Watch);
        assert!(c.files.page == Some(Page::Replace(OpenAs::Watch)));
        assert!(!c.files.include, "a backup needs its own choice");
        hit(&mut c, Hit::Continue);
        assert!(c.files.viewer.is_some());
        hit(&mut c, Hit::More);
        hit(&mut c, Hit::Export);
        hit(&mut c, Hit::Include);
        hit(&mut c, Hit::Back);
        key(&mut c, Key::Char('b'));
        c.session_event(SessionEvent::Leave);
        assert!(c.files.page == Some(Page::Leave));
        assert!(!c.files.include, "an annotated copy needs its own choice");
        screen(&mut c, "export-default");
        let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(copy.zips, [None]);
        assert_eq!(copy.core.mods.len(), 1);
        assert_eq!(copy.core.bookmarks, [0]);
        hit(&mut c, Hit::Include);
        let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(copy.zips, [Some(zip)]);
    });
}

// spec: S-0414 Formulas. The active clock survives a speed change and
// differs from replay time, which always uses the opening pace.
#[test]
fn save_review_shows_the_restored_clock_and_labels_replay_time() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        let s = c.session.as_mut().unwrap();
        assert!(s.play.change_speed(1));
        s.step();
        s.play.clock_units = 60 * 3735;
        panel(&mut c);
        let save = export(&mut c, Hit::Save);
        let replay = export(&mut c, Hit::Export);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, replay);
        let text = c.frame().0.texts().join(" ");
        assert!(
            text.contains("Replay time") && !text.contains("1:02:15"),
            "{text}"
        );
        hit(&mut c, Hit::Back);
        read(&mut c, save);
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains("Played 1:02:15"), "{text}");
        screen(&mut c, "played-time");
        hit(&mut c, Hit::Load);
        assert_eq!(c.session.as_ref().unwrap().play.clock_units, 60 * 3735);
    });
}

#[test]
fn exporting_a_watched_save_keeps_time_and_bookmarks_but_drops_the_private_view() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let mut source = MatchFile::decode(export(&mut c, Hit::Save)).unwrap();
        source.core.view.selection = vec![3, 4];
        source.core.view.groups = vec![(3, 1, glasnost_sim::world::HouseId(0))];
        assert!(source.core.view.centre.is_some());
        let tick_clock = source.core.view.clock_units;
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, source.encode(false, false).unwrap().into());
        hit(&mut c, Hit::Watch);
        hit(&mut c, Hit::Timeline);
        let marked = c.session.as_ref().unwrap().play.game.replay().ticks;
        key(&mut c, Key::Char('b'));
        panel(&mut c);
        let replay = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(replay.core.kind, Kind::Replay);
        assert!(replay.snapshot.is_none());
        assert_eq!(replay.core.journal, source.core.journal);
        assert_eq!(replay.core.bookmarks, [marked]);
        assert_eq!(replay.core.view.clock_units, tick_clock);
        assert!(replay.core.view.centre.is_none());
        assert!(replay.core.view.selection.is_empty());
        assert!(replay.core.view.groups.is_empty());
    });
}

#[test]
fn retry_a_picker_after_cancel_or_bad_zip_from_the_same_keyboard_action() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 48);
        panel(&mut c);
        let mut file = MatchFile::decode(export(&mut c, Hit::Save)).unwrap();
        for i in 1..=7 {
            let manifest = serde_json::json!({
                "schema":1,"name":format!("Island {i}"),
                "generators":[{"name":"Lagoon","file":"design.lua"}],
            });
            let bytes = crate::game::mod_package::tests::zip(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("design.lua", b"map.require_version(1)"),
            ]);
            let package = crate::game::mod_package::ModPackage::parse(&bytes).unwrap();
            file.core.mods.push(package.info());
        }
        read(&mut c, file.encode(false, false).unwrap().into());
        c.resize((690, 266));
        let _ = c.frame();
        for _ in 0..10 {
            if c.files.focus.target(&c.files.targets) == Some(Hit::Add) {
                break;
            }
            key(&mut c, Key::Tab);
        }
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Add));
        key(&mut c, Key::PageDown);
        let _ = c.frame();
        let scroll = c.files.scroll;
        assert!(scroll > 0);
        for answer in [
            Answer::Cancelled,
            Answer::Read(Bytes::from_static(b"bad ZIP")),
        ] {
            key(&mut c, Key::Enter);
            let request = c
                .take_file_request()
                .expect("keyboard opened the file picker");
            c.files.blur();
            let _ = c.frame();
            assert!(matches!(request.dialog, FileDialog::Zip));
            c.file_answer(request.ticket, Ok(answer));
            settle(&mut c);
            let _ = c.frame();
            assert!(c.files.focus.shown);
            assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Add));
            if !c.files.error {
                assert_eq!(c.files.scroll, scroll);
            }
        }
        assert!(c.files.error);
        key(&mut c, Key::Enter);
        assert!(c.take_file_request().is_some());
        key(&mut c, Key::Escape);
        let _ = c.frame();
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Add));
    });
}

#[test]
fn retry_opening_from_review_without_losing_the_selected_action() {
    on_stack(|| {
        let mut source = player(false);
        start(&mut source, 80);
        panel(&mut source);
        let mut file = MatchFile::decode(export(&mut source, Hit::Save)).unwrap();
        file.core.journal.rules_hash = "a".repeat(64);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, file.encode(false, false).unwrap().into());
        let _ = c.frame();
        key(&mut c, Key::Tab);
        key(&mut c, Key::Tab);
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Watch));
        key(&mut c, Key::Enter);
        assert!(c.files.waiting());
        key(&mut c, Key::Escape);
        let _ = c.frame();
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Watch));
        key(&mut c, Key::Enter);
        settle(&mut c);
        assert!(
            c.files.error && c.files.note.contains("differ"),
            "{}",
            c.files.note
        );
        let _ = c.frame();
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Watch));
    });
}

#[test]
fn cancel_during_reconstruction_keeps_load_selected() {
    on_stack(|| {
        let mut source = player(false);
        start(&mut source, 80);
        panel(&mut source);
        let mut file = MatchFile::decode(export(&mut source, Hit::Save)).unwrap();
        file.snapshot = None;
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, file.encode(false, false).unwrap().into());
        let _ = c.frame();
        key(&mut c, Key::Tab);
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Load));
        key(&mut c, Key::Enter);
        finish_jobs(&mut c);
        assert!(c.files.rebuilding(), "{}", c.files.note);
        let _ = c.frame();
        key(&mut c, Key::Escape);
        let _ = c.frame();
        assert_eq!(c.files.focus.target(&c.files.targets), Some(Hit::Load));
        key(&mut c, Key::Enter);
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.replay().ticks, 80);
    });
}

#[test]
fn errors_cancellation_and_stale_dialog_answers_preserve_live_game() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 48);
        panel(&mut c);
        let before = c.session.as_ref().unwrap().play.game.state_hash();
        let data = export(&mut c, Hit::Save);
        hit(&mut c, Hit::Open);
        let stale = c.take_file_request().unwrap();
        key(&mut c, Key::Escape);
        hit(&mut c, Hit::Open);
        let current = c.take_file_request().unwrap();
        c.file_answer(stale.ticket.clone(), Ok(Answer::Chosen));
        assert!(!c.files.chosen);
        c.file_answer(current.ticket.clone(), Ok(Answer::Chosen));
        assert!(c.files.chosen && c.files.waiting());
        c.file_answer(stale.ticket, Ok(Answer::Read(data.clone())));
        assert!(c.files.waiting() && c.job.is_none());
        c.file_answer(
            current.ticket,
            Ok(Answer::Read(Bytes::from_static(b"bad file"))),
        );
        settle(&mut c);
        assert!(c.files.error);
        read(&mut c, data);
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::SaveFirst);
        let write = c.take_file_request().unwrap();
        c.file_answer(write.ticket, Ok(Answer::Cancelled));
        assert!(c.files.page == Some(Page::Replace(OpenAs::Load)));
        hit(&mut c, Hit::SaveFirst);
        let retry = c.take_file_request().unwrap();
        c.file_answer(retry.ticket, Err("Destination is full.".into()));
        assert!(c.files.error && c.files.note.contains("full"));
        assert!(c.files.page == Some(Page::Replace(OpenAs::Load)));
        let backup = export(&mut c, Hit::SaveFirst);
        assert!(MatchFile::decode(backup).is_ok());
        assert!(c.files.page == Some(Page::SavedFirst(OpenAs::Load)));
        key(&mut c, Key::Escape);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), before);
        assert!(c.session.as_ref().unwrap().paused);
    });
}

#[path = "tests/performance.rs"]
mod performance;

#[test]
fn long_installed_titles_preserve_map_identity_on_save_and_legacy_export() {
    on_stack(|| {
        // The second name crosses the truncation boundary mid-character.
        for title in [
            format!("North Pass - {}2026", "0123456789".repeat(24)),
            format!("{}島島", "b".repeat(252)),
        ] {
            let mount = || {
                let mut c = Client::new();
                c.cpu_map = false;
                c.resize((960, 600));
                c.mount(generation_tests::files_with_title(CART, false, &title));
                settle(&mut c);
                assert!(c.install.is_some(), "{} / {} bytes", c.status, title.len());
                assert_eq!(c.install.as_ref().unwrap().maps[0].1.label, title);
                c
            };
            let mut c = mount();
            start(&mut c, 30);
            let game = &c.session.as_ref().unwrap().play.game;
            let hash = game.state_hash();
            let mut old = game.replay().clone();
            let map = old.map.clone();
            panel(&mut c);
            for kind in [Hit::Save, Hit::Export] {
                let data = export(&mut c, kind);
                let f = MatchFile::decode(data.clone()).unwrap();
                if title.is_ascii() && kind == Hit::Save {
                    screen(&mut c, "long-title");
                }
                assert_eq!(f.core.map.hash, map);
                assert_eq!(f.core.hash, hash);
                assert!(f.core.map.label.len() <= 256);
                assert_eq!(
                    f.core.map.label.trim_end_matches("...").len(),
                    if title.is_ascii() { 253 } else { 252 }
                );
                if kind == Hit::Save {
                    let mut loaded = mount();
                    panel(&mut loaded);
                    read(&mut loaded, data);
                    hit(&mut loaded, Hit::Load);
                    assert_eq!(loaded.session.unwrap().play.game.state_hash(), hash);
                }
            }
            for (is_explicit, input) in [(false, map.clone()), (true, "install map 0".into())] {
                old.map = input;
                let mut c = mount();
                panel(&mut c);
                read(&mut c, old.to_bytes().into());
                // UI display label remains human-readable in both cases.
                assert!(
                    c.files
                        .review
                        .as_ref()
                        .unwrap()
                        .map()
                        .label
                        .ends_with("...")
                );
                hit(&mut c, Hit::Watch);
                key(&mut c, Key::PageDown);
                settle(&mut c);
                assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
                panel(&mut c);
                let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
                assert_eq!(copy.core.map.hash, map);
                if is_explicit {
                    assert!(copy.core.map.label.ends_with("..."));
                } else {
                    // FingerprintOnly preserves the hash sentinel verbatim in exports.
                    assert_eq!(copy.core.map.label, map);
                }
                if title.is_ascii() {
                    screen(&mut c, "long-title-legacy");
                }
            }
        }
    });
}

#[test]
fn legacy_install_numbers_include_maps_filtered_out_of_the_lobby() {
    on_stack(|| {
        let player = || {
            let mut c = Client::new();
            c.cpu_map = false;
            c.resize((960, 600));
            c.mount(generation_tests::files_with_listings(CART, true));
            settle(&mut c);
            assert_eq!(c.install.as_ref().unwrap().maps.len(), 1);
            c
        };
        let open = |data: Bytes, label: &str| {
            let mut c = player();
            panel(&mut c);
            read(&mut c, data);
            let f = &c.files.review.as_ref().expect("legacy file").file;
            assert_eq!(f.core.map.label, label);
            assert!(c.frame().0.texts().join(" ").contains("Unverified"));
            hit(&mut c, Hit::Watch);
            assert!(c.files.viewer.is_some(), "{}", c.files.note);
            key(&mut c, Key::PageDown);
            settle(&mut c);
            c
        };
        let mut source = player();
        start(&mut source, 72);
        let setup = source
            .session
            .as_ref()
            .unwrap()
            .play
            .game
            .replay()
            .setup
            .clone();
        let cursor = &source.install.as_ref().unwrap().cursor_palette;
        let mut vfs = source.vfs.clone().unwrap();
        let options = *vfs.game_options();
        pollster::block_on(vfs.mount_startup(options));
        let maps = pollster::block_on(glasnost_convert::find::find_maps(&vfs));
        // Tools can use a map with a missing start marker even though
        // the lobby omits it (S-0009 claims 17 and 18).
        for (index, label) in [(1, "North"), (0, "Solo")] {
            let mut s = pollster::block_on(Box::pin(Session::start(
                &mut vfs,
                maps[index].file.into(),
                &|_| Ok(setup.clone()),
                None,
                cursor,
                None,
                false,
                false,
                Default::default(),
            )))
            .unwrap();
            for _ in 0..72 {
                s.step();
            }
            let hash = s.play.game.state_hash();
            let mut r = s.play.game.replay().clone();
            r.map = format!("install map {index}");
            let mut c = open(r.to_bytes().into(), label);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
            panel(&mut c);
            let data = export(&mut c, Hit::Export);
            drop(c);
            let copy = MatchFile::decode(data.clone()).unwrap();
            assert_eq!(copy.core.origin, Origin::Unverified);
            assert!(copy.core.map.hash.starts_with("map-"));
            let c = open(data, label);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        }
    });
}

#[test]
fn watch_and_deathmatch_keep_their_roles_on_load_and_are_read_only_in_replays() {
    on_stack(|| {
        for mode in [SetupHit::Kind(0, 1), SetupHit::Deathmatch] {
            let mut c = player(false);
            c.menu_press(MenuHit::Skirmish);
            c.update(0);
            c.setup_press(mode);
            c.setup_press(SetupHit::Start_);
            settle(&mut c);
            let session = c.session.as_mut().expect("started");
            let watch = !matches!(mode, SetupHit::Deathmatch);
            assert_eq!(session.play.watching(), watch);
            for _ in 0..48 {
                session.step();
            }
            let hash = session.play.game.state_hash();
            if watch {
                let unit = session
                    .play
                    .world()
                    .objects
                    .values()
                    .find(|o| o.owner.is_some() && o.on_map)
                    .expect("starting unit");
                session.play.selection = vec![unit.id];
            }
            let selected = session.play.selection.clone();
            panel(&mut c);
            let data = export(&mut c, Hit::Save);
            read(&mut c, data.clone());
            hit(&mut c, Hit::Load);
            hit(&mut c, Hit::Continue);
            let session = c.session.as_ref().unwrap();
            assert!(session.paused);
            assert_eq!(session.play.selection, selected);
            assert_eq!(session.play.watching(), watch);
            assert_eq!(session.play.game.state_hash(), hash);
            panel(&mut c);
            read(&mut c, data);
            hit(&mut c, Hit::Watch);
            hit(&mut c, Hit::Continue);
            let session = c.session.as_mut().unwrap();
            assert!(session.play.watching() && session.play.replaying);
            assert_eq!(
                session
                    .play
                    .issue(vec![glasnost_sim::orders::Order::GameSpeed { speed: 1 }]),
                0
            );
            for k in ['1', 'f', 's', 'b'] {
                key(&mut c, Key::Char(k));
            }
            key(&mut c, Key::PageDown);
            settle(&mut c);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
            assert!(c.files.viewer.as_ref().unwrap().verified());
        }
    });
}

#[test]
fn results_export_reaches_the_final_score_and_stays_in_the_viewer() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        let s = c.session.as_mut().unwrap();
        s.play.surrender();
        for _ in 0..900 {
            if s.play.outcome.is_some() {
                break;
            }
            s.step();
        }
        let hash = s.play.game.state_hash();
        let end = s.play.game.replay().ticks;
        assert!(s.play.outcome.is_some());
        c.update(100);
        assert!(matches!(c.shell.screen, Screen::End(_)));
        let _ = c.frame();
        let r = c
            .end_targets
            .rect_of(&glasnost_ui::end::EndHit::Export)
            .unwrap();
        click(&mut c, r);
        let data = export(&mut c, Hit::Export);
        drop(c);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, data);
        hit(&mut c, Hit::Watch);
        key(&mut c, Key::Space);
        for i in 1..=end + 10 {
            c.update(i64::from(i) * 1000);
            if !c.files.viewer.as_ref().unwrap().playing {
                break;
            }
        }
        assert_eq!(c.shell.screen, Screen::Game);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        let viewer = c.files.viewer.as_ref().unwrap();
        assert!(!viewer.playing && viewer.verified(), "{}", viewer.message);
        key(&mut c, Key::Char('a'));
        settle(&mut c);
        assert_eq!(
            c.session.as_ref().unwrap().play.game.replay().ticks,
            end - 1
        );
        key(&mut c, Key::Char('d'));
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
    });
}
#[test]
fn closing_the_session_cancels_an_export_without_clearing_a_new_job() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 32);
        panel(&mut c);
        c.file_action(Hit::Export);
        let done = pollster::block_on(Box::pin(run_job(c.job.take().unwrap())));
        assert!(c.busy);
        c.close_session();
        c.shell.leave_game();
        assert!(c.idle_menu());
        c.mount(generation_tests::files_with_rules(CART));
        c.done(done);
        assert!(c.busy && c.take_file_request().is_none());
        settle(&mut c);
        assert!(c.idle_menu());
    });
}

#[test]
fn recovered_copy_requires_confirmation_and_a_mismatch_keeps_the_old_game() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let mut file = MatchFile::decode(export(&mut c, Hit::Save)).unwrap();
        let wanted = file.core.hash.clone();
        file.core.formats = Some((1, 1));
        file.core.hash = "0".repeat(64);
        file.core.writer = "Older test build".into();
        let data = || Bytes::from(file.encode(false, false).unwrap());
        drop(c);
        let mut c = player(false);
        start(&mut c, 32);
        panel(&mut c);
        let original = c.session.as_ref().unwrap().play.game.state_hash();
        read(&mut c, data());
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert!(c.files.page == Some(Page::Recovery), "{}", c.files.note);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), original);
        screen(&mut c, "recovery");
        hit(&mut c, Hit::Back);
        assert!(c.files.staged.is_none());
        hit(&mut c, Hit::Back);
        let mut changed = file.clone();
        changed.core.receipt_v1 = Some([255; 32]);
        read(&mut c, changed.encode(false, false).unwrap().into());
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert!(c.files.error && c.files.note.contains("Older test build"));
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), original);
        hit(&mut c, Hit::Back);
        read(&mut c, data());
        hit(&mut c, Hit::Load);
        let _ = export(&mut c, Hit::SaveFirst);
        assert!(matches!(c.files.page, Some(Page::SavedFirst(_))));
        hit(&mut c, Hit::Continue);
        hit(&mut c, Hit::Continue);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
        assert_eq!(c.files.active.as_ref().unwrap().origin, Origin::Recovered);
        panel(&mut c);
        let bytes = export(&mut c, Hit::Save);
        let copy = MatchFile::decode(bytes.clone()).unwrap();
        assert_eq!(copy.core.origin, Origin::Recovered);
        assert_eq!(copy.core.hash, wanted);
        drop(c);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, bytes);
        hit(&mut c, Hit::Load);
        assert!(c.files.page == Some(Page::Recovery));
        assert!(c.session.is_none());
        hit(&mut c, Hit::Continue);
        assert_eq!(c.files.active.as_ref().unwrap().origin, Origin::Recovered);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
    });
}

fn scripted_map(name: &str, script: &[u8], note: &[u8]) -> Bytes {
    use crate::game::mod_package::tests::{tiny, zip};
    let manifest = serde_json::json!({
        "schema": 1, "name": name,
        "maps": [{"name": "Lagoon", "file": "lagoon.map"}],
        "scripts": [{"file":"game.lua","events":["start"]}]
    });
    let map = tiny().text();
    zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        ("lagoon.map", map.as_bytes()),
        ("game.lua", script),
        ("notes", note),
    ])
    .into()
}

fn locate(c: &mut Client, action: Hit, bytes: Bytes) {
    hit(c, action);
    let req = c.take_file_request().unwrap();
    assert!(matches!(req.dialog, FileDialog::Zip));
    c.file_answer(req.ticket, Ok(Answer::Read(bytes)));
    settle(c);
}

#[test]
fn base_save_and_replay_bind_sounds_independently_of_the_menu() {
    use crate::game::mod_package::{ModPackage, tests::zip};
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        assert_eq!(
            c.audio.as_ref().unwrap().names().sell.as_deref(),
            Some("TestChime")
        );
        panel(&mut c);
        let save = export(&mut c, Hit::Save);
        let replay = export(&mut c, Hit::Export);
        let changes = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Economy","rules":["setup.jsonc"]}"#,
            ),
            (
                "setup.jsonc",
                br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":4100}}}}"#,
            ),
        ]);
        for (file, action) in [(save, Hit::Load), (replay, Hit::Watch)] {
            let mut c = player(false);
            c.select_mod(ModChoice::Loaded(Arc::new(
                ModPackage::parse(&changes).unwrap(),
            )));
            settle(&mut c);
            assert!(c.install.as_ref().unwrap().names.sell.is_none());
            panel(&mut c);
            read(&mut c, file);
            hit(&mut c, action);
            assert!(c.session.is_some(), "{}", c.files.note);
            assert_eq!(
                c.audio.as_ref().unwrap().names().sell.as_deref(),
                Some("TestChime")
            );
            assert!(c.install.as_ref().unwrap().names.sell.is_none());
            assert_eq!(c.active_mod().unwrap().name(), "Economy");
        }
    });
}

#[test]
fn paused_replay_pans_with_the_mouse_and_arrows_then_allows_unit_tips() {
    use crate::game::{client::Modifiers, name_tip, play::Button, status_font::StatusFont};
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let recording = export(&mut c, Hit::Export);
        drop(c);
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, recording);
        hit(&mut c, Hit::Watch);
        let _ = c.frame();
        let s = c.session.as_mut().unwrap();
        s.play.status_font = Some(StatusFont::new(glasnost_fmt::fnt::synthetic_font()).unwrap());
        s.set_centre((-1_000_000, -1_000_000));
        let low = s.centre();
        s.set_centre((1_000_000, 1_000_000));
        let high = s.centre();
        s.set_centre(((low.0 + high.0) / 2, (low.1 + high.1) / 2));
        let centre = |c: &Client| c.session.as_ref().unwrap().centre();
        let at = s.map_rect().centre();
        let to = Point::new(at.x + 120, at.y + 70);
        let before = centre(&c);
        c.pointer_down(Button::Right, at);
        c.pointer_moved(to);
        assert!(
            c.sp_tick_deadline_ms().is_some(),
            "drag needs a camera update"
        );
        c.update(c.clock + 20);
        assert_ne!(before, centre(&c), "right drag");
        let panned = centre(&c);
        assert_eq!(c.sp_tick_deadline_ms(), Some(c.clock + 16));
        c.update(c.clock + 20);
        assert_ne!(panned, centre(&c), "held drag");
        c.pointer_up(Button::Right, to, Modifiers::default());
        let panned = centre(&c);
        c.pointer_moved(Point::new(0, at.y));
        assert!(c.sp_tick_deadline_ms().is_some());
        c.update(c.clock + 20);
        assert_ne!(panned, centre(&c), "edge");
        c.pointer_moved(at);
        for _ in 0..10 {
            c.update(c.clock + 20);
        }
        assert_eq!(c.sp_tick_deadline_ms(), None, "momentum has stopped");
        let before = centre(&c);
        c.key(Key::Right, true);
        c.update(c.clock + 20);
        assert_ne!(before, centre(&c), "arrow");
        c.key(Key::Right, false);
        c.update(c.clock + 20);
        assert_eq!(c.sp_tick_deadline_ms(), None);
        let s = c.session.as_mut().unwrap();
        let (_, p) = starting_unit(s);
        let (cell, id) = s.under(p);
        let label = s.name_tip_text(cell, id);
        assert!(!label.is_empty());
        let _ = c.frame();
        c.pointer_moved(p);
        let _ = c.frame();
        c.update(c.clock + name_tip::WAIT_MS);
        let _ = c.frame();
        let s = c.session.as_ref().unwrap();
        assert_eq!(s.play.game.replay().ticks, 0);
        assert_eq!(
            s.name_tip_shown()
                .expect("tip after arrow release")
                .lines
                .concat(),
            label
        );
    });
}

#[test]
fn continuous_legacy_playback_indexes_backward_jumps_and_re_exports() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        let s = c.session.as_mut().unwrap();
        let stride = crate::game::capture::spacing(s.play.game.replay().setup.game_speed);
        let anchor = stride * 2;
        let target = anchor + 7;
        for _ in 80..target {
            s.step();
        }
        let wanted = s.play.game.state_hash();
        // Keep watching past the short frame cache, without a single seek.
        for _ in 0..500 {
            s.step();
        }
        let legacy = s.play.game.replay().to_bytes();
        drop(c);

        let open = |bytes| {
            let mut c = player(false);
            panel(&mut c);
            read(&mut c, bytes);
            hit(&mut c, Hit::Watch);
            assert!(c.files.viewer.is_some(), "{}", c.files.note);
            c
        };
        let mut c = open(legacy.into());
        let v = c.files.viewer.as_mut().unwrap();
        let s = c.session.as_mut().unwrap();
        assert!(v.file.index.points().is_empty());
        v.playing = true;
        for frame in 1..=v.end() {
            if !v.playing {
                break;
            }
            v.update(s, i64::from(frame) * 10_000).unwrap();
        }
        assert_eq!(s.play.game.replay().ticks, target + 500);
        let check_jump = |c: &mut Client| {
            let v = c.files.viewer.as_mut().unwrap();
            assert!(v.file.core.formats.is_none());
            assert_eq!(v.file.core.origin, Origin::Unverified);
            v.seek_to(&c.session.as_ref().unwrap().play.game, target)
                .unwrap();
            assert_eq!(v.seek.as_ref().unwrap().progress(), (anchor, target));
            settle(c);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
        };
        check_jump(&mut c);
        panel(&mut c);
        let copy = export(&mut c, Hit::Export);
        drop(c);
        check_jump(&mut open(copy));
    });
}

fn generated_save() -> (Bytes, String) {
    use crate::game::mod_package::{ModPackage, tests::zip};
    use glasnost_ui::mapgen::GenHit;
    let design = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Islands","generators":[{"name":"Build","file":"design.lua"}]}"#,
        ),
        (
            "design.lua",
            include_bytes!("../../../examples/signal_reach/content/crosscurrent.lua"),
        ),
    ]);
    let mut c = player(false);
    c.select_mod(ModChoice::Loaded(Arc::new(
        ModPackage::parse(&design).unwrap(),
    )));
    settle(&mut c);
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    generation_tests::press(&mut c, GenHit::Open);
    generation_tests::press(&mut c, GenHit::Use);
    c.setup_press(SetupHit::Start_);
    settle(&mut c);
    let s = c.session.as_mut().expect("started");
    for _ in 0..80 {
        s.step();
    }
    let hash = s.play.game.state_hash();
    panel(&mut c);
    (export(&mut c, Hit::Save), hash)
}

#[test]
fn unsupported_included_generator_allows_repair_without_losing_other_picks() {
    use crate::game::mod_package::{ModLibrary, ModPackage, tests::zip};
    use glasnost_net::lobby::content::FileInfo;
    on_stack(|| {
        let (save, hash) = generated_save();
        let mut file = MatchFile::decode(save).unwrap();
        let future: Bytes = zip(&[
            ("mod.json", br#"{"schema":99,"name":"Islands","generators":[{"name":"Build","file":"design.lua"}]}"#),
            ("design.lua", b"map.require_version(1)"),
        ]).into();
        file.core.mods[0].zip = FileInfo::of(&future);
        file.zips[0] = Some(future);
        let bytes: Bytes = file.encode(true, false).unwrap().into();
        let current = terrain_zip("Islands");
        let extra = terrain_zip("Other");
        for (action, local) in [(Hit::Load, false), (Hit::Watch, true), (Hit::Watch, false)] {
            let mut c = player(false);
            if local {
                c.library = ModLibrary::single(Arc::new(ModPackage::parse(&current).unwrap()));
                c.library.entries[0].enabled = false;
            }
            panel(&mut c);
            read(&mut c, bytes.clone());
            assert!(c.files.review.as_ref().unwrap().deps.exact());
            locate(&mut c, Hit::Add, extra.clone());
            hit(&mut c, action);
            assert!(
                c.files.error && c.files.note.contains("schema 1"),
                "{}",
                c.files.note
            );
            assert!(c.session.is_none());
            let text = c.frame().0.texts().join(" ");
            assert!(
                text.contains("Skipped") && text.contains("Locate ZIP"),
                "{text}"
            );
            if local {
                hit(&mut c, Hit::ToggleChanged(0));
            } else if action == Hit::Watch {
                locate(&mut c, Hit::Locate, current.clone());
                assert!(!c.files.error, "{}", c.files.note);
            } else {
                screen(&mut c, "unsupported-zip");
                hit(&mut c, Hit::RetryIncluded);
                assert!(c.files.review.as_ref().unwrap().deps.rows[0].exact());
                hit(&mut c, Hit::Load);
                assert!(c.files.error && c.files.note.contains("schema 1"));
            }
            assert!(c.session.is_none());
            hit(&mut c, action);
            if action == Hit::Watch {
                key(&mut c, Key::PageDown);
                settle(&mut c);
                assert!(c.files.viewer.as_ref().unwrap().verified());
            }
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
            let packages = c.files.active.as_ref().unwrap().zips();
            let expected = if action == Hit::Load {
                vec![Some(extra.clone())]
            } else {
                vec![Some(current.clone()), Some(extra.clone())]
            };
            assert_eq!(packages, expected);
            assert!(c.library.entries.iter().all(|e| !e.enabled));
        }
    });
}

#[test]
fn match_files_disclose_lua_entry_points_and_cross_zip_modules() {
    use crate::game::mod_package::tests::libraries::chain;

    fn check(c: &mut Client) {
        let text = c.frame().0.texts().join(" ");
        assert_eq!(text.matches("No Lua entry points").count(), 2, "{text}");
        for label in [
            "Lua AI",
            "Gameplay Lua (1)",
            "Lua map generator (not run)",
            "Lua modules from other selected ZIPs",
        ] {
            assert!(text.contains(label), "{text}");
        }
    }

    on_stack(|| {
        let mut source = player(false);
        source.open_mod_manager(chain(b"return {n=7}"));
        source.apply_mods();
        settle(&mut source);
        start(&mut source, 15);
        panel(&mut source);
        check(&mut source);
        let save = export(&mut source, Hit::Save);
        hit(&mut source, Hit::Include);
        check(&mut source);
        let replay = export(&mut source, Hit::Export);
        drop(source);

        for bytes in [save.clone(), replay] {
            let mut c = player(false);
            panel(&mut c);
            read(&mut c, bytes);
            check(&mut c);
        }

        // A network recording without shared scripts still lists the ZIPs'
        // capabilities, even though its match cannot run those programs.
        let mut file = MatchFile::decode(save).unwrap();
        file.core.journal.setup.skirmish.network = true;
        let mut c = player(false);
        let mut setup = glasnost_ui::setup::Setup::new(&c.install.as_ref().unwrap().setup);
        setup.fixes = file.core.layers.play_fixes;
        setup.resolve_colours(file.core.journal.setup.seed);
        file.core.roster = Some(Roster {
            option_source: None,
            setup,
            names: vec!["A".into(), "B".into()],
            shared_scripts: false,
        });
        panel(&mut c);
        read(&mut c, file.encode(false, false).unwrap().into());
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains("Gameplay Lua (1)"), "{text}");
        assert!(text.contains("scripts stay off"), "{text}");
        assert!(!text.contains("can run Lua modules"), "{text}");
    });
}

#[test]
fn a_changed_disabled_generator_can_be_skipped_for_a_finished_layout() {
    use crate::game::mod_package::{ModLibrary, ModPackage};
    on_stack(|| {
        let (save, hash) = generated_save();
        let mut c = player(false);
        let changed = scripted_map("Islands", b"memory.started = true", b"new");
        c.library = ModLibrary::single(Arc::new(ModPackage::parse(&changed).unwrap()));
        c.library.entries[0].enabled = false;
        panel(&mut c);
        read(&mut c, save);
        assert!(c.files.review.as_ref().unwrap().file.layout.is_some());
        let text = c.frame().0.texts().join(" ");
        for label in [
            "Changed",
            "Lua map generator (not run)",
            "Using instead",
            "Gameplay Lua (1)",
            "Lua modules from other selected ZIPs",
        ] {
            assert!(text.contains(label), "{text}");
        }
        hit(&mut c, Hit::Load);
        assert!(
            c.files.error && c.files.note.contains("scripts differ"),
            "{}",
            c.files.note
        );
        screen(&mut c, "changed-generator");
        hit(&mut c, Hit::ToggleChanged(0));
        assert!(c.frame().0.texts().join(" ").contains("Skipped"));
        assert!(!c.files.error);
        hit(&mut c, Hit::ToggleChanged(0));
        assert!(c.frame().0.texts().join(" ").contains("Changed"));
        hit(&mut c, Hit::ToggleChanged(0));
        screen(&mut c, "skipped-generator");
        hit(&mut c, Hit::Load);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        assert!(!c.library.entries[0].enabled && c.active_mod().is_none());
        assert!(c.files.active.as_ref().unwrap().package.is_none());
        panel(&mut c);
        let saved = MatchFile::decode(export(&mut c, Hit::Save)).unwrap();
        assert!(saved.core.mods.is_empty() && saved.layout.is_some());
    });
}

fn terrain_zip(name: &str) -> Bytes {
    use crate::game::mod_package::tests::zip;
    let manifest = serde_json::json!({
        "schema": 1, "name": name,
        "generators": [{"name": "Design", "file": "design.lua"}],
    });
    zip(&[
        ("mod.json", manifest.to_string().as_bytes()),
        ("design.lua", b"map.require_version(1)"),
    ])
    .into()
}

#[test]
fn forget_a_skipped_pick_to_repair_the_last_slot_without_restarting() {
    use crate::game::mod_package::ModPackage;
    use glasnost_net::lobby::content::MAX_MODS;
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let mut file = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        let picks: Vec<_> = (0..MAX_MODS)
            .map(|i| terrain_zip(&format!("Terrain {i}")))
            .collect();
        file.core.mods = picks
            .iter()
            .map(|b| ModPackage::parse(b).unwrap().info())
            .collect();
        file.core.mods[0].zip.digest[0] ^= 1;
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, file.encode(false, false).unwrap().into());
        for zip in picks {
            locate(&mut c, Hit::Locate, zip);
            assert!(!c.files.error, "{}", c.files.note);
        }
        hit(&mut c, Hit::ToggleChanged(0));
        let renamed = terrain_zip("Renamed");
        locate(&mut c, Hit::Add, renamed.clone());
        assert!(c.files.error);
        assert!(
            c.frame().0.texts().join(" ").contains("Forget skipped"),
            "{}",
            c.files.note
        );
        screen(&mut c, "skipped-pick");
        hit(&mut c, Hit::ForgetSkipped);
        let deps = &c.files.review.as_ref().unwrap().deps;
        assert!(matches!(
            deps.rows[0],
            crate::game::recording::Source::Missing
        ));
        assert!(deps.rows[1..].iter().all(|row| row.exact()));
        locate(&mut c, Hit::Add, renamed);
        assert!(!c.files.error, "{}", c.files.note);
        hit(&mut c, Hit::Position);
        hit(&mut c, Hit::Place(Some(0)));
        hit(&mut c, Hit::Watch);
        assert!(c.files.viewer.is_some(), "{}", c.files.note);
        let mods = c.files.active.as_ref().unwrap().mods();
        assert_eq!(mods.len(), MAX_MODS);
        assert_eq!(mods[0].name, "Renamed");
        assert_eq!(mods[1..], file.core.mods[1..]);
        key(&mut c, Key::PageDown);
        settle(&mut c);
        assert_eq!(
            c.session.as_ref().unwrap().play.game.state_hash(),
            file.core.hash
        );
        assert!(c.library.entries.is_empty());
    });
}

#[test]
fn choose_each_replacement_on_a_full_list_without_changing_the_library() {
    use crate::game::mod_package::ModPackage;
    use glasnost_net::lobby::content::MAX_MODS;
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let mut recording = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        let mut c = player(false);
        for i in 0..MAX_MODS {
            let data = terrain_zip(&format!("Terrain {}", i + 1));
            let package = Arc::new(ModPackage::parse(&data).unwrap());
            let mut older = package.info();
            older.zip.digest[0] ^= 1;
            recording.core.mods.push(older);
            c.library.add(package).unwrap();
            c.library.entries[i].enabled = false;
        }
        panel(&mut c);
        read(&mut c, recording.encode(false, false).unwrap().into());
        hit(&mut c, Hit::Changes);
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains("Lua map generator (not run)"), "{text}");
        assert!(!text.contains("can run Lua modules"), "{text}");
        key(&mut c, Key::Enter);
        key(&mut c, Key::Enter);
        assert!(c.files.focus.shown && c.files.focus.at == Some(Hit::ToggleChanged(0)));
        assert!(matches!(
            c.files.review.as_ref().unwrap().deps.rows[0],
            crate::game::recording::Source::Changed {
                selected: false,
                ..
            }
        ));
        screen(&mut c, "choose-versions");
        for size in [(360, 700), (690, 266), (960, 600)] {
            c.resize(size);
            let _ = c.frame();
            let targets = &c.files.targets;
            for i in 0..MAX_MODS {
                let action = Hit::ToggleChanged(i);
                let r = targets.rect_of(&action).unwrap();
                assert!(r.y >= 0 && r.bottom() <= size.1);
                assert_eq!(targets.hit(r.centre()), Some(action));
            }
        }
        for i in 1..MAX_MODS - 1 {
            hit(&mut c, Hit::ToggleChanged(i));
        }
        hit(&mut c, Hit::Back);
        let package = scripted_map("Renamed", b"return 1", b"");
        locate(&mut c, Hit::Add, package);
        hit(&mut c, Hit::Position);
        for size in [(360, 700), (690, 266), (960, 600)] {
            c.resize(size);
            let _ = c.frame();
            let targets = &c.files.targets;
            for i in 0..MAX_MODS - 1 {
                let action = Hit::Place(Some(i));
                let r = targets.rect_of(&action).unwrap();
                assert!(r.y >= 0 && r.bottom() <= size.1);
                assert_eq!(targets.hit(r.centre()), Some(action));
            }
            assert!(targets.rect_of(&Hit::Place(Some(MAX_MODS - 1))).is_none());
        }
        hit(&mut c, Hit::Place(Some(1)));
        assert_eq!(
            c.files.review.as_ref().unwrap().deps.at(1).unwrap().name(),
            "Renamed"
        );
        hit(&mut c, Hit::Position);
        hit(&mut c, Hit::Place(None));
        assert!(c.files.review.as_ref().unwrap().deps.at(1).is_none());
        hit(&mut c, Hit::Undo);
        hit(&mut c, Hit::Watch);
        assert!(c.files.viewer.is_some(), "{}", c.files.note);
        let selected = c.files.active.as_ref().unwrap().mods();
        assert_eq!(selected, [c.library.entries[MAX_MODS - 1].package.info()]);
        assert!(c.library.entries.iter().all(|e| !e.enabled));
    });
}

// spec: S-0213 claim 1 (the opening blocks commands), S-0414 claim 8
// (a final outcome stops the simulation). A different build can disagree
// with either limit even when the map and original rules still match.
#[test]
fn refused_orders_and_early_endings_stay_unverified_on_export() {
    use glasnost_sim::{orders::Order, world::HouseId};
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let original = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        for action in [Key::Char('d'), Key::Space, Key::PageDown] {
            for early in [false, true] {
                if early && !matches!(action, Key::PageDown) {
                    continue;
                }
                let mut file = original.clone();
                let journal = &mut file.core.journal;
                let reason = if early {
                    journal.orders.push((76, HouseId(0), Order::Surrender));
                    journal.ticks = 1500;
                    "ended early"
                } else {
                    journal.orders.push((0, HouseId(0), Order::Cheer));
                    "order no longer applies"
                };
                let mut c = player(false);
                panel(&mut c);
                read(&mut c, file.encode(false, false).unwrap().into());
                hit(&mut c, Hit::Watch);
                key(&mut c, action);
                c.update(1);
                settle(&mut c);
                let viewer = c.files.viewer.as_ref().unwrap();
                assert!(viewer.message.contains(reason), "{}", viewer.message);
                assert!(!viewer.playing && viewer.seek.is_none());
                key(&mut c, Key::Char('b'));
                let text = c.frame().0.texts().join(" ");
                assert!(
                    text.contains("Unverified") && text.contains("Bookmark"),
                    "{text}"
                );
                if early {
                    key(&mut c, Key::Char('d'));
                    settle(&mut c);
                    assert_eq!(c.session.as_ref().unwrap().play.game.replay().ticks, 1);
                    assert!(c.frame().0.texts().join(" ").contains("Unverified"));
                    screen(&mut c, "early-ending");
                }
                panel(&mut c);
                assert!(c.frame().0.texts().join(" ").contains("Unverified replay"));
                let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
                assert_eq!(copy.core.origin, Origin::Unverified);
                assert_eq!(copy.core.journal, file.core.journal);
                assert_eq!(copy.core.bookmarks, [0]);
            }
        }
    });
}

#[test]
fn verification_survives_play_seek_and_bookmarks() {
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 80);
        panel(&mut c);
        let original = export(&mut c, Hit::Export);
        for (origin, different_hash, label) in [
            (Origin::Exact, false, "State verified"),
            (Origin::Exact, true, "Unverified"),
            (Origin::Unverified, false, "Unverified"),
            (Origin::Recovered, false, "Recovered copy"),
        ] {
            let mut file = MatchFile::decode(original.clone()).unwrap();
            file.core.origin = origin;
            if different_hash {
                file.core.hash = "0".repeat(64);
            }
            let mut c = player(false);
            panel(&mut c);
            read(&mut c, file.encode(false, false).unwrap().into());
            hit(&mut c, Hit::Watch);
            key(&mut c, Key::Space);
            assert!(c.files.viewer.as_ref().unwrap().playing);
            assert_eq!(
                c.frame().0.texts().join(" ").contains(label),
                origin != Origin::Exact
            );
            key(&mut c, Key::PageDown);
            settle(&mut c);
            for size in [(960, 600), (390, 770), (718, 324)] {
                c.resize(size);
                key(&mut c, Key::Char('b'));
                let text = c.frame().0.texts().join(" ");
                assert!(text.contains(label) && text.contains("Bookmark"), "{text}");
                if origin == Origin::Unverified && size.0 == 960 {
                    screen(&mut c, "status-after-mark");
                }
                c.files.preview = Some(20);
                let text = c.frame().0.texts().join(" ");
                assert!(text.contains(label) && text.contains("Jump to"), "{text}");
                c.files.preview = None;
            }
            key(&mut c, Key::Char('a'));
            settle(&mut c);
            assert_eq!(
                c.frame().0.texts().join(" ").contains(label),
                different_hash || origin != Origin::Exact
            );
        }
    });
}

#[test]
fn an_opening_only_replay_verifies_without_a_play_button() {
    on_stack(|| {
        let mut c = player(false);
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Start_);
        settle(&mut c);
        let session = c.session.as_ref().unwrap();
        assert_eq!(session.play.game.replay().ticks, 0);
        let initial = MatchFile::capture(
            &session.play.game,
            &session.play.capture,
            &c.match_inputs(session).unwrap(),
            Kind::Replay,
            View::default(),
            session.speed,
        );
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, initial.encode(false, false).unwrap().into());
        hit(&mut c, Hit::Watch);
        for k in [Key::Space, Key::PageDown, Key::Char('d')] {
            key(&mut c, k);
            settle(&mut c);
            let player = c.files.viewer.as_ref().unwrap();
            assert!(player.verified(), "{}", player.message);
            assert!(!player.playing && player.seek.is_none());
        }
        let _ = c.frame();
        assert!(c.files.targets.rect_of(&Hit::Play).is_none());
        assert!(c.files.targets.rect_of(&Hit::Timeline).is_none());
        assert!(c.files.targets.rect_of(&Hit::Export).is_some());
        screen(&mut c, "opening-only");
        hit(&mut c, Hit::Leave);
        assert!(c.idle_menu());
    });
}

#[test]
fn repair_a_missing_map_and_changed_script_with_explicit_consent() {
    use crate::game::mod_package::ModPackage;
    on_stack(|| {
        let script = b"memory.started = true";
        let zip = scripted_map("Lagoon", script, b"original");
        let mut c = player(false);
        c.select_mod(ModChoice::Loaded(Arc::new(
            ModPackage::parse(&zip).unwrap(),
        )));
        settle(&mut c);
        assert!(c.active_mod().is_some(), "{}", c.status);
        c.menu_press(MenuHit::Skirmish);
        c.shell.setup.as_mut().unwrap().map = c.install.as_ref().unwrap().maps.len();
        c.setup_press(SetupHit::Start_);
        settle(&mut c);
        let s = c.session.as_mut().unwrap();
        assert_eq!(s.play.game.gameplay_script_count(), 1);
        for _ in 0..96 {
            s.step();
        }
        let hash = s.play.game.state_hash();
        panel(&mut c);
        let save = export(&mut c, Hit::Save);
        hit(&mut c, Hit::Include);
        let replay = export(&mut c, Hit::Export);
        drop(c);

        let mut c = player(false);
        panel(&mut c);
        read(&mut c, save.clone());
        assert!(c.frame().0.texts().join(" ").contains("Missing"));
        hit(&mut c, Hit::Load);
        assert!(c.files.note.contains("Missing map"), "{}", c.files.note);
        locate(&mut c, Hit::Locate, scripted_map("Other", script, b"wrong"));
        assert!(c.files.error && c.files.note.contains("Other"));
        locate(
            &mut c,
            Hit::Locate,
            scripted_map("Lagoon", b"memory.started = false", b"changed"),
        );
        assert!(c.frame().0.texts().join(" ").contains("Changed"));
        assert!(c.session.is_none());
        hit(&mut c, Hit::Load);
        assert!(
            c.files.error && c.files.note.contains("scripts differ"),
            "{}",
            c.files.note
        );
        assert!(c.library.entries.is_empty() && c.active_mod().is_none());
        locate(&mut c, Hit::Locate, zip.clone());
        assert!(c.files.review.as_ref().unwrap().deps.exact());
        hit(&mut c, Hit::Load);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        assert!(c.active_mod().is_none());

        // A temporary package is already in use, even though this
        // profile has no library entries. A new reference can reuse it
        // with consent while replacing the game.
        panel(&mut c);
        let temp_reference = export(&mut c, Hit::Save);
        read(&mut c, temp_reference.clone());
        assert!(c.files.review.as_ref().unwrap().deps.exact());
        assert!(c.frame().0.texts().join(" ").contains("In use"));
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        assert!(c.library.entries.is_empty() && c.active_mod().is_none());

        // A save written after loading the script has fresh counters.
        // An older representation must still recover from the opening,
        // with the active game untouched until the player accepts.
        let mut older = MatchFile::decode(temp_reference.clone()).unwrap();
        older.core.formats = Some((1, 1));
        older.core.hash = "0".repeat(64);
        older.core.writer = "Earlier scripted build".into();
        c.session.as_mut().unwrap().step();
        let original = c.session.as_ref().unwrap().play.game.state_hash();
        assert_ne!(original, hash);
        panel(&mut c);
        read(&mut c, older.encode(false, false).unwrap().into());
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert!(c.files.page == Some(Page::Recovery), "{}", c.files.note);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), original);
        screen(&mut c, "scripted-recovery");
        hit(&mut c, Hit::Continue);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);

        // Repacking without changing any input may be used explicitly.
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, save);
        let newer = scripted_map("Lagoon", script, b"repacked");
        locate(&mut c, Hit::Locate, newer.clone());
        assert!(!c.files.review.as_ref().unwrap().deps.exact());
        hit(&mut c, Hit::Load);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        panel(&mut c);
        hit(&mut c, Hit::Include);
        let again = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(again.zips[0].as_ref(), Some(&newer));

        // Trying a file over an existing game must leave the fix for
        // missing inputs next to the error, and retain the old match.
        let mut c = player(false);
        start(&mut c, 51);
        panel(&mut c);
        let kept = c.session.as_ref().unwrap().play.game.state_hash();
        read(&mut c, temp_reference);
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert!(c.files.page == Some(Page::Review));
        assert!(c.files.error && c.files.note.contains("Missing map"));
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), kept);
        locate(&mut c, Hit::Locate, zip);
        hit(&mut c, Hit::Load);
        hit(&mut c, Hit::Continue);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);

        // Embedded mod maps work without installing anything in the menu.
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, replay);
        assert!(c.frame().0.texts().join(" ").contains("Gameplay Lua"));
        assert!(c.files.active.is_none());
        hit(&mut c, Hit::Watch);
        key(&mut c, Key::PageDown);
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        assert!(c.library.entries.is_empty());
    });
}
#[test]
fn legacy_recording_can_opt_in_to_enabled_mods_and_play_with_the_keyboard() {
    use crate::game::mod_package::ModPackage;
    on_stack(|| {
        let zip = scripted_map("Lagoon", b"memory.started = true", b"original");
        let mut c = player(false);
        c.select_mod(ModChoice::Loaded(Arc::new(
            ModPackage::parse(&zip).unwrap(),
        )));
        settle(&mut c);
        start(&mut c, 101);
        let source = &c.session.as_ref().unwrap().play.game;
        let old = source.replay().to_bytes();
        let wanted = source.state_hash();
        c.session_event(SessionEvent::Leave);
        let _ = c.frame();
        // Desktop includes Quit after Files. The browser has no Quit.
        for _ in 0..10 {
            key(&mut c, Key::Tab);
            if c.menu_focus.target(&c.menu_targets) == Some(MenuHit::Files) {
                break;
            }
        }
        assert_eq!(c.menu_focus.target(&c.menu_targets), Some(MenuHit::Files));
        key(&mut c, Key::Enter);
        assert!(c.files.page == Some(Page::Files));
        let press = |c: &mut Client, action| {
            let _ = c.frame();
            for _ in 0..16 {
                key(c, Key::Tab);
                if c.files.focus.target(&c.files.targets) == Some(action) {
                    key(c, Key::Enter);
                    settle(c);
                    return;
                }
            }
            panic!("Keyboard could not reach {action:?} from {}", c.files.note);
        };
        press(&mut c, Hit::Open);
        let req = c.take_file_request().unwrap();
        c.file_answer(req.ticket, Ok(Answer::Read(old.into())));
        settle(&mut c);
        assert!(c.files.review.as_ref().unwrap().deps.extra.is_empty());
        press(&mut c, Hit::Enabled);
        assert_ne!(
            c.files.review.as_ref().unwrap().map().label,
            c.files.review.as_ref().unwrap().map().hash
        );
        screen(&mut c, "legacy-mods");
        assert!(c.frame().0.texts().join(" ").contains("Gameplay Lua"));
        press(&mut c, Hit::Undo);
        press(&mut c, Hit::Enabled);
        press(&mut c, Hit::Watch);
        assert!(c.files.viewer.is_some(), "{}", c.files.note);
        key(&mut c, Key::Char('h'));
        assert!(c.files.page == Some(Page::Help));
        press(&mut c, Hit::Back);
        key(&mut c, Key::Char('f'));
        key(&mut c, Key::Space);
        assert!(c.files.viewer.as_ref().unwrap().playing);
        c.focus(false);
        let before = c.session.as_ref().unwrap().play.game.replay().ticks;
        c.update(900);
        c.focus(true);
        assert!(!c.files.viewer.as_ref().unwrap().playing);
        assert_eq!(c.session.as_ref().unwrap().play.game.replay().ticks, before);
        key(&mut c, Key::PageDown);
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
        assert_eq!(
            c.files.viewer.as_ref().unwrap().file.core.origin,
            Origin::Unverified
        );
        key(&mut c, Key::Space);
        settle(&mut c);
        assert!(c.files.viewer.as_ref().unwrap().playing);
        key(&mut c, Key::Space);
        key(&mut c, Key::Char('b'));
        c.session_event(SessionEvent::Leave);
        assert!(c.files.page == Some(Page::Leave));
        press(&mut c, Hit::Leave);
        assert_eq!(c.shell.screen, Screen::Menu);
        assert!(c.active_mod().is_some());
    });
}

#[test]
fn coalesce_touch_drags_and_cancel_a_seek_with_the_original_frame_visible() {
    use crate::game::{client::Modifiers, touch::Phase};
    on_stack(|| {
        let mut c = player(false);
        start(&mut c, 540);
        panel(&mut c);
        let data = export(&mut c, Hit::Export);
        drop(c);
        let mut c = player(false);
        c.resize((390, 780));
        panel(&mut c);
        read(&mut c, data);
        hit(&mut c, Hit::Watch);
        let _ = c.frame();
        let track = c.files.targets.rect_of(&Hit::Timeline).unwrap();
        let centre = track.centre();
        let end = Point::new(track.right() - 1, centre.y);
        let touch = |c: &mut Client, phase, point| {
            c.touch(phase, 1, point, 0, Modifiers::default());
            let _ = c.frame();
        };
        let start = c.session.as_ref().unwrap().play.game.state_hash();
        touch(&mut c, Phase::Start, centre);
        touch(&mut c, Phase::Move, end);
        assert_eq!(c.files.preview, Some(540));
        assert!(c.files.viewer.as_ref().unwrap().seek.is_none());
        touch(&mut c, Phase::Cancel, end);
        assert!(c.files.preview.is_none() && c.files.viewer.as_ref().unwrap().seek.is_none());
        touch(&mut c, Phase::Start, centre);
        touch(&mut c, Phase::Move, end);
        touch(&mut c, Phase::End, end);
        assert_eq!(
            c.files
                .viewer
                .as_ref()
                .unwrap()
                .seek
                .as_ref()
                .unwrap()
                .progress()
                .1,
            540
        );
        key(&mut c, Key::Escape);
        settle(&mut c);
        assert!(c.files.viewer.as_ref().unwrap().seek.is_none());
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), start);
        assert!(c.frame().0.texts().join(" ").contains("cancelled"));
    });
}

#[test]
fn legacy_lua_uses_a_matching_local_strategy_only_when_needed() {
    use glasnost_ai::lua::{ID, Program};
    on_stack(|| {
        let custom = Program::compile("memory.calls = (memory.calls or 0) + 1").unwrap();
        for supplied in [false, true] {
            let mut source = player(false);
            source.lua_ai = supplied.then(|| custom.clone());
            source.menu_press(MenuHit::Skirmish);
            source.update(0);
            source.shell.setup.as_mut().unwrap().slots[1].ai.script = ID;
            source.setup_press(SetupHit::Start_);
            settle(&mut source);
            let session = source.session.as_mut().unwrap();
            for _ in 0..101 {
                session.step();
            }
            let game = &session.play.game;
            let bytes = game.replay().to_bytes();
            let wanted = game.state_hash();
            drop(source);

            let mut c = player(false);
            panel(&mut c);
            read(&mut c, bytes.into());
            if supplied {
                hit(&mut c, Hit::Watch);
                assert!(
                    c.files.error && c.files.note.contains("--lua-ai"),
                    "{}",
                    c.files.note
                );
                assert!(c.session.is_none());
            }
            // A custom --lua-ai must not override a match played by
            // the bundled strategy, even with a Lua seat on the map.
            c.lua_ai = Some(custom.clone());
            hit(&mut c, Hit::Watch);
            assert!(c.files.viewer.is_some(), "{}", c.files.note);
            key(&mut c, Key::PageDown);
            settle(&mut c);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
            panel(&mut c);
            let copy = export(&mut c, Hit::Export);
            let viewer = c.files.viewer.as_deref().unwrap();
            assert!(viewer.message.contains("No original state hash"));
            let core = MatchFile::decode(copy.clone()).unwrap().core;
            assert_eq!(core.origin, Origin::Unverified);
            assert_eq!(core.loose_ai, supplied);
            drop(c);
            let mut c = player(false);
            c.lua_ai = Some(custom.clone());
            panel(&mut c);
            read(&mut c, copy);
            hit(&mut c, Hit::Watch);
            assert!(c.files.viewer.is_some(), "{}", c.files.note);
            key(&mut c, Key::PageDown);
            settle(&mut c);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
        }
    });
}

#[test]
fn opening_a_recording_enforces_target_game_compatibility() {
    use crate::game::mod_package::{ModPackage, tests::zip};
    on_stack(|| {
        let mut source = player(false);
        start(&mut source, 20);
        panel(&mut source);
        let raw = export(&mut source, Hit::Save);
        drop(source);

        let free_zip = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Free Save Mod","target_game":"free","ai":"bot.lua"}"#,
            ),
            ("bot.lua", b"memory.n = 1"),
        ]);
        let pkg = ModPackage::parse(&free_zip).unwrap();
        let mut file = MatchFile::decode(raw).unwrap();
        file.core.mods = vec![pkg.info()];
        file.zips = vec![Some(free_zip.into())];
        let encoded: Bytes = file.encode(true, false).unwrap().into();

        // Synthetic `player(false)` is classified as Yuri's Revenge, so opening a save
        // whose mod targets Free Pack must fail cleanly through `Open::new` -> `Dependencies::prepare`.
        let mut c = player(false);
        panel(&mut c);
        read(&mut c, encoded);
        assert!(c.files.page == Some(Page::Review), "{}", c.files.note);
        hit(&mut c, Hit::Load);
        assert!(
            c.files.error
                && c.files
                    .note
                    .contains("Free Save Mod targets Free Pack, not Yuri's Revenge."),
            "{}",
            c.files.note
        );
        assert!(c.session.is_none());
    });
}

#[test]
fn combined_loose_lua_ai_and_named_mod_ai_preserves_loose_ai_and_reopens() {
    use crate::game::mod_package::{ModPackage, tests::zip};
    use glasnost_ai::{
        lua::{ID as LUA_ID, Program},
        scripts::MOD_ID_BASE,
    };
    use glasnost_ui::setup::SlotKind;

    on_stack(|| {
        let custom = Program::compile("memory.custom = (memory.custom or 0) + 1").unwrap();
        let mod_zip = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"NamedBot","ais":[{"name":"Rusher","file":"rusher.lua"}]}"#,
            ),
            ("rusher.lua", b"memory.rusher = (memory.rusher or 0) + 1"),
        ]);
        let pkg = Arc::new(ModPackage::parse(&mod_zip).unwrap());

        for supplied in [false, true] {
            let mut source = player(false);
            source.select_mod(crate::game::client::ModChoice::Apply(
                crate::game::mod_package::ModLibrary::single(pkg.clone())
                    .resolve()
                    .unwrap()
                    .unwrap(),
            ));
            settle(&mut source);
            source.lua_ai = supplied.then(|| custom.clone());
            source.menu_press(MenuHit::Skirmish);
            source.update(0);
            {
                let setup = source.shell.setup.as_mut().unwrap();
                setup.slots[0].kind = SlotKind::Ai;
                setup.slots[0].ai.script = LUA_ID;
                setup.slots[1].kind = SlotKind::Ai;
                setup.slots[1].ai.script = MOD_ID_BASE;
            }
            source.setup_press(SetupHit::Start_);
            settle(&mut source);
            let session = source.session.as_mut().unwrap();
            assert!(
                session.play.game.replay().rules_hash.contains(":luas:"),
                "{}",
                session.play.game.replay().rules_hash
            );
            for _ in 0..45 {
                session.step();
            }
            let wanted = session.play.game.state_hash();
            let raw_replay = session.play.game.replay().to_bytes();

            // 1. Exported MatchFile must detect `loose_ai == supplied` even on `:luas:`.
            panel(&mut source);
            hit(&mut source, Hit::Include);
            let saved = export(&mut source, Hit::Save);
            let decoded = MatchFile::decode(saved.clone()).unwrap();
            assert_eq!(decoded.core.loose_ai, supplied);
            drop(source);

            // Reopen the MatchFile: requires `--lua-ai` iff `supplied`.
            let mut c = player(false);
            panel(&mut c);
            read(&mut c, saved.clone());
            if supplied {
                hit(&mut c, Hit::Load);
                assert!(
                    c.files.error && c.files.note.contains("--lua-ai"),
                    "{}",
                    c.files.note
                );
                assert!(c.session.is_none());
            }
            c.lua_ai = Some(custom.clone());
            hit(&mut c, Hit::Load);
            assert!(c.session.is_some(), "{}", c.files.note);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
            drop(c);

            // 2. Reopen the raw headless `:luas:` replay with the mod ZIP and `--lua-ai`:
            //    `legacy_lua()` must not override a bundled `lua::ID` seat, and must
            //    apply `--lua-ai` when the original match used it.
            let mut c = player(false);
            c.lua_ai = Some(custom.clone());
            panel(&mut c);
            read(&mut c, raw_replay.into());
            // Attach the mod ZIP needed for the named mod AI.
            hit(&mut c, Hit::Add);
            let ticket = c.take_file_request().unwrap().ticket;
            c.file_answer(ticket, Ok(Answer::Read(mod_zip.clone().into())));
            settle(&mut c);
            hit(&mut c, Hit::Watch);
            assert!(c.files.viewer.is_some(), "{}", c.files.note);
            key(&mut c, Key::PageDown);
            settle(&mut c);
            assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), wanted);
        }
    });
}

#[test]
fn opening_network_recording_with_named_mod_ai_and_no_shared_scripts_fails_closed() {
    use crate::game::recording::Roster;
    use glasnost_ai::scripts::MOD_ID_BASE;

    on_stack(|| {
        let mut source = player(false);
        start(&mut source, 15);
        panel(&mut source);
        let raw = export(&mut source, Hit::Save);
        drop(source);

        // Craft a network recording whose setup has a named mod AI seat while
        // `roster.shared_scripts` is false.
        let mut file = MatchFile::decode(raw).unwrap();
        file.core.journal.setup.skirmish.network = true;
        file.core
            .journal
            .setup
            .ai
            .resize(2, glasnost_sim::world::AiSeat::DEFAULT);
        file.core.journal.setup.ai[1].script = MOD_ID_BASE;
        let mut roster_setup =
            glasnost_ui::setup::Setup::new(&player(false).install.unwrap().setup);
        roster_setup.fixes = file.core.layers.play_fixes;
        roster_setup.slots[1].ai.script = MOD_ID_BASE;
        roster_setup.resolve_colours(file.core.journal.setup.seed);
        file.core.roster = Some(Roster {
            setup: roster_setup,
            names: vec!["A".into(), "B".into()],
            shared_scripts: false,
            option_source: None,
        });
        let encoded: Bytes = file.encode(false, false).unwrap().into();

        let mut c = player(false);
        panel(&mut c);
        read(&mut c, encoded);
        assert!(c.files.page == Some(Page::Review), "{}", c.files.note);
        hit(&mut c, Hit::Watch);
        assert!(
            c.files.error
                && c.files
                    .note
                    .contains("Named mod AI requires shared mod scripts."),
            "{}",
            c.files.note
        );
        assert!(c.session.is_none());
    });
}

#[test]
fn option_only_zip_is_required_for_raw_replay_and_try_available_uses_recorded_values() {
    use crate::game::mod_package::{ModPackage, tests::zip};
    on_stack(|| {
        let options_zip = |option: serde_json::Value| -> Bytes {
            let manifest = serde_json::json!({
                "schema":1,"id":"rules","name":"Rules","options":[option]
            });
            zip(&[("mod.json", manifest.to_string().as_bytes())]).into()
        };
        let boolean = |value| {
            options_zip(serde_json::json!({
                "key":"fog","label":"Fog","type":"bool","default":value
            }))
        };
        let original = boolean(true);
        let mut source = player(false);
        source.select_mod(ModChoice::Loaded(Arc::new(
            ModPackage::parse(&original).unwrap(),
        )));
        settle(&mut source);
        start(&mut source, 24);
        let game = &source.session.as_ref().unwrap().play.game;
        let values = game.replay().mod_options.clone();
        assert_eq!(values.len(), 1);
        let hash = game.state_hash();
        let raw = game.replay().to_bytes();
        panel(&mut source);
        let save = export(&mut source, Hit::Save);
        drop(source);

        let mut c = player(false);
        panel(&mut c);
        read(&mut c, raw.into());
        hit(&mut c, Hit::Watch);
        assert!(
            c.files.error && c.files.note.contains("mod options"),
            "{}",
            c.files.note
        );
        assert!(c.session.is_none());
        locate(&mut c, Hit::Add, original);
        hit(&mut c, Hit::Watch);
        assert!(c.files.viewer.is_some(), "{}", c.files.note);
        key(&mut c, Key::PageDown);
        settle(&mut c);
        assert_eq!(c.session.as_ref().unwrap().play.game.state_hash(), hash);
        panel(&mut c);
        let copy = MatchFile::decode(export(&mut c, Hit::Export)).unwrap();
        assert_eq!(copy.core.journal.mod_options, values);
        drop(c);

        let mut c = player(false);
        panel(&mut c);
        read(&mut c, save);
        // Same owner and key with a different type cannot supply a missing ZIP.
        let incompatible = options_zip(serde_json::json!({
            "key":"fog","label":"Fog","type":"int","default":0,"min":0,"max":2,"step":1
        }));
        locate(&mut c, Hit::Locate, incompatible);
        hit(&mut c, Hit::Load);
        assert!(
            c.files.error && c.files.note.contains("mod options"),
            "{}",
            c.files.note
        );
        assert!(c.session.is_none());
        locate(&mut c, Hit::Locate, boolean(false));
        hit(&mut c, Hit::Load);
        let game = &c
            .session
            .as_ref()
            .expect("compatible replacement")
            .play
            .game;
        assert_eq!(game.replay().mod_options, values);
        assert_eq!(game.state_hash(), hash);
        assert!(c.active_mod().is_none());
    });
}

#[test]
fn deathmatch_save_discloses_inactive_package_scripts() {
    on_stack(|| {
        let mut c = player(false);
        c.open_mod_manager(crate::game::mod_package::tests::libraries::chain(
            b"return {n=7}",
        ));
        c.apply_mods();
        settle(&mut c);
        c.menu_press(MenuHit::Skirmish);
        c.update(0);
        c.setup_press(SetupHit::Deathmatch);
        c.setup_press(SetupHit::Start_);
        settle(&mut c);
        let session = c.session.as_mut().expect("started");
        assert_eq!(session.play.game.gameplay_script_count(), 0);
        session.step();
        panel(&mut c);
        let check = |c: &mut Client| {
            let text = c.frame().0.texts().join(" ");
            assert!(text.contains("scripts stay off"), "{text}");
            assert!(!text.contains("can run Lua modules"), "{text}");
        };
        check(&mut c);
        let bytes = export(&mut c, Hit::Save);
        read(&mut c, bytes);
        check(&mut c);
    });
}

#[test]
fn cosmetic_only_mods_cannot_fill_required_replay_dependency_slots() {
    use crate::game::mod_package::tests::zip;
    use crate::game::mod_package::{ModPackage, Work};

    on_stack(|| {
        let cosmetic_bytes = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Cosmetic Sidecar","client_only":true,"vfx":"vfx.json"}"#,
            ),
            (
                "vfx.json",
                br#"{"schema":1,"beams":{"ray":{"duration_ms":150,"color":[255,100,0,255]}},"hooks":[{"on":"weapon","target":"LASER","beams":["ray"]}]}"#,
            ),
        ]);
        let cosmetic_pkg = Arc::new(ModPackage::parse(&cosmetic_bytes).unwrap());
        assert!(!cosmetic_pkg.is_shared_eligible());

        // Dependencies::locate rejects client-only cosmetic ZIPs.
        let locate_err = pollster::block_on(Box::pin(Dependencies::locate(
            Bytes::from(cosmetic_bytes.clone()),
            &mut Work::default(),
        )))
        .unwrap_err();
        assert!(
            locate_err.contains("Client-only visual mods"),
            "{locate_err}"
        );

        // Hit::Enabled skips cosmetic-only enabled mods and leaves deps.extra empty.
        let mut source = player(false);
        start(&mut source, 10);
        let mut old = source.session.as_ref().unwrap().play.game.replay().clone();
        old.map = source.session.as_ref().unwrap().map_id.clone();

        let mut c = player(false);
        c.select_mod(crate::game::client::ModChoice::Loaded(cosmetic_pkg.clone()));
        settle(&mut c);
        assert!(c.active_mod().is_some());
        panel(&mut c);
        read(&mut c, old.to_bytes().into());
        let review = c.files.review.as_mut().unwrap();
        let accept_err = review
            .deps
            .accept(&review.file, cosmetic_pkg, true)
            .unwrap_err();
        assert!(
            accept_err.contains("Client-only visual mods"),
            "{accept_err}"
        );
        assert!(review.deps.extra.is_empty());

        hit(&mut c, Hit::Enabled);
        assert!(c.files.review.as_ref().unwrap().deps.extra.is_empty());
        assert!(
            c.files.note.contains("client-only visuals"),
            "{}",
            c.files.note
        );
    });
}
