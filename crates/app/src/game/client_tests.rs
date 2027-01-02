//! The client's screens without a window or an install: the menu, the
//! setup and the start job, on a synthetic install.

use super::*;
use glasnost_convert::find::Listing;
use glasnost_fmt::mix::MixEntry;
use glasnost_ui::settings::{Row, SettingsHit};
use glasnost_ui::setup::{MapEntry, SetupRules};
use glasnost_vfs::ArchiveId;

/// Clicks the middle of a target laid out in the interface's logical
/// pixels: the middle of its scaled rectangle on the screen.
fn click(c: &mut Client, r: Rect) {
    let r = c.ui_scale().rect(r);
    let p = Point::new(r.x + r.w / 2, r.y + r.h / 2);
    c.pointer_down(Button::Left, p);
    c.pointer_up(Button::Left, p, Modifiers::default());
}

fn synthetic_install() -> Install {
    let file = FileRef {
        archive: ArchiveId(0),
        entry: MixEntry {
            id: 1,
            offset: 0,
            size: 0,
        },
    };
    Install {
        setup: SetupRules {
            money: 5000,
            money_range: (1000, 9000, 500),
            units: 3,
            units_range: (1, 9),
            bases: true,
            flags: [false, true, true, true, true],
            game_speed: 3,
            countries: vec!["Alphaland".into(), "Betaland".into()],
            country_names: Vec::new(),
            mod_ais: Vec::new(),
            colours: vec![[200, 0, 0, 255], [0, 0, 200, 255]],
        },
        maps: vec![(
            Listing {
                file,
                archive: "synthetic".into(),
                name: "Two".into(),
                theater: "x".into(),
                multiplayer: true,
            },
            MapEntry {
                label: "Two (2)".into(),
                starts: 2,
            },
        )],
        map_hashes: vec!["map-synthetic-two".into()],
        map_info: Vec::new(),
        rules_hash: "rules-synthetic".into(),
        names: Default::default(),
        sounds: None,
        speech: None,
        bank: Default::default(),
        cursor_palette: Default::default(),
        strings: None,
        music: None,
        summary: "synthetic".into(),
    }
}

/// The menu offers the install picker before an install is read, and the
/// setup's Start hands out a start job with the lobby's choices.
/// spec: S-0412 claim 1 (the setup screen's values from the rules)
#[test]
fn menu_setup_and_start_hand_out_jobs() {
    let mut c = Client::new();
    let _ = c.frame_rgba();
    let install = c.menu_targets.rect_of(&MenuHit::Install).unwrap();
    assert!(
        c.menu_targets.rect_of(&MenuHit::Skirmish).is_none(),
        "no skirmish without an install"
    );
    click(&mut c, install);
    assert!(c.pick_install);

    c.done(Done::Prepared(
        Vfs::default(),
        Ok(Box::new(synthetic_install())),
    ));
    assert!(c.status.contains("synthetic"));
    let _ = c.frame_rgba();
    let skirmish = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, skirmish);
    assert_eq!(c.shell.screen, Screen::Setup);
    let _ = c.frame_rgba();
    let go = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    c.next_seed = 42;
    click(&mut c, go);
    match c.job.take() {
        Some(Job::Start {
            lobby,
            seed,
            offered,
            ..
        }) => {
            assert_eq!(seed, 42);
            assert_eq!(lobby.map, 0);
            assert_eq!(offered.len(), 2);
            // Our own fixes layer is on in a new setup (M8 step C7).
            assert_eq!(lobby.layers, glasnost_rules::layers::Layers::PLAY_FIXES);
        }
        _ => panic!("Start hands out a start job"),
    }
    assert!(c.vfs.is_none(), "the job holds the file system");
    let px = c.frame_rgba();
    assert_eq!(px.len(), (c.size.0 * c.size.1 * 4) as usize);
    // The map does not load: back to the setup, the file system kept.
    c.done(Done::Started(
        Vfs::default(),
        Box::new(Err("no map".into())),
        glasnost_audio::bank::SoundBank::new(),
    ));
    assert_eq!(c.shell.screen, Screen::Setup);
    assert!(c.vfs.is_some());
    assert_eq!(c.status, "no map");
}

/// The setup's *Pathing and other fixes* box (M8 step C7) turns our own
/// layer off for the game the start job loads.
#[test]
fn the_fixes_box_turns_the_layer_off() {
    let mut c = Client::new();
    c.done(Done::Prepared(
        Vfs::default(),
        Ok(Box::new(synthetic_install())),
    ));
    let _ = c.frame_rgba();
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    let _ = c.frame_rgba();
    let r = c.setup_targets.rect_of(&SetupHit::Fixes).unwrap();
    click(&mut c, r);
    let _ = c.frame_rgba();
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    click(&mut c, r);
    match c.job.take() {
        Some(Job::Start { lobby, .. }) => {
            assert_eq!(lobby.layers, glasnost_rules::layers::Layers::REFERENCE);
        }
        _ => panic!("Start hands out a start job"),
    }
}

/// The setup's *Dummy mode* box and the native `--dummy` flag (#439) turn
/// dummy mode on for the game the start job loads; it is off at first.
// design: #439 (the dummy-mode box and flag reach the game's setup)
#[test]
fn the_dummy_box_and_flag_set_the_game_setup() {
    let start = |c: &mut Client, click_box: bool| {
        c.done(Done::Prepared(
            Vfs::default(),
            Ok(Box::new(synthetic_install())),
        ));
        let _ = c.frame_rgba();
        let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
        click(c, r);
        let _ = c.frame_rgba();
        if click_box {
            let r = c.setup_targets.rect_of(&SetupHit::Dummy).unwrap();
            click(c, r);
            let _ = c.frame_rgba();
        }
        let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
        click(c, r);
        match c.job.take() {
            // The job's game setup takes the lobby's mode (`ui_setup::game_setup`; its own test).
            Some(Job::Start { lobby, .. }) => lobby.dummy,
            _ => panic!("Start hands out a start job"),
        }
    };
    let mut c = Client::new();
    assert!(!start(&mut c, false), "off at first");
    let mut c = Client::new();
    assert!(start(&mut c, true), "the box turns it on");
    // `--dummy`: `run_game` sets the shell's mode from `GameOptions::dummy`.
    let mut c = Client::new();
    c.shell.dummy = true;
    assert!(start(&mut c, false), "the flag turns it on");
}

/// The start job hands the session's palette state to the next game, and
/// another install's first game starts from none (#152).
/// spec: S-0103 claim 3 (the palettes are reloaded only when a game starts in a different theater
/// from the previous game of the session; the first game of a session always loads them)
#[test]
fn claim_3_the_start_job_carries_the_session_palettes() {
    use glasnost_render::palette::{PaletteQuirks, PaletteState};
    let mut c = Client::new();
    c.done(Done::Prepared(
        Vfs::default(),
        Ok(Box::new(synthetic_install())),
    ));
    assert!(c.palettes.is_none(), "no game yet");
    let mut kept = PaletteState::at_program_start(None, None, PaletteQuirks::default());
    kept.start_game(glasnost_vfs::theater::Theater::Snow, |_| None);
    c.palettes = Some(Box::new(kept.clone()));
    let _ = c.frame_rgba();
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    let _ = c.frame_rgba();
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    click(&mut c, r);
    match c.job.take() {
        Some(Job::Start { palettes, .. }) => assert_eq!(palettes.as_deref(), Some(&kept)),
        _ => panic!("Start hands out a start job"),
    }
    // A failed start keeps the session's palettes.
    c.done(Done::Started(
        Vfs::default(),
        Box::new(Err("no map".into())),
        glasnost_audio::bank::SoundBank::new(),
    ));
    assert!(c.palettes.is_some());
    // Another install read: its first game starts from none.
    c.done(Done::Prepared(
        Vfs::default(),
        Ok(Box::new(synthetic_install())),
    ));
    assert!(c.palettes.is_none());
}

/// spec: S-0213 claim 22 (fresh-profile bindings: S stop, X scatter, G guard, D deploy, C cheer) and claim 23 (Escape opens the options menu; the arrows are view keys, not commands)
#[test]
fn claims_22_23_default_keys() {
    use glasnost_sim::targeting::KeyCommand;
    assert_eq!(
        bound(Key::Char('s')),
        Some(Bound::Command(KeyCommand::Stop))
    );
    assert_eq!(
        bound(Key::Char('x')),
        Some(Bound::Command(KeyCommand::Scatter))
    );
    assert_eq!(
        bound(Key::Char('g')),
        Some(Bound::Command(KeyCommand::Guard))
    );
    assert_eq!(
        bound(Key::Char('d')),
        Some(Bound::Command(KeyCommand::Deploy))
    );
    assert_eq!(bound(Key::Char('c')), Some(Bound::Cheer));
    assert_eq!(bound(Key::Escape), Some(Bound::Options));
    for k in [Key::Left, Key::Right, Key::Up, Key::Down] {
        assert_eq!(bound(k), None);
    }
}

/// A settings store the test can look into.
#[derive(Clone, Default)]
struct Shared(std::rc::Rc<std::cell::RefCell<Option<String>>>);

impl Store for Shared {
    fn read(&self) -> Option<String> {
        self.0.borrow().clone()
    }

    fn write(&self, text: &str) -> Result<(), String> {
        *self.0.borrow_mut() = Some(text.into());
        Ok(())
    }
}

fn open_settings(c: &mut Client) {
    let _ = c.frame_rgba();
    let r = c.menu_targets.rect_of(&MenuHit::Settings).unwrap();
    click(c, r);
    assert_eq!(c.shell.screen, Screen::Settings);
    let _ = c.frame_rgba();
}

/// Settings open from the main menu without an install, change, persist
/// and load again in a new client.
#[test]
fn settings_screen_changes_persist_to_the_store() {
    let store = Shared::default();
    let mut c = Client::new();
    c.attach_store(Box::new(store.clone()));
    c.set_window((1280, 720), 1.0);
    assert_eq!(c.ui_scale().percent, 150);
    open_settings(&mut c);
    let r = c
        .settings_targets
        .rect_of(&SettingsHit::Step(Row::Sound, -1))
        .unwrap();
    click(&mut c, r);
    click(&mut c, r);
    assert_eq!(c.settings.sound, 80);
    let r = c
        .settings_targets
        .rect_of(&SettingsHit::Step(Row::Scroll, 1))
        .unwrap();
    click(&mut c, r);
    assert_eq!(c.settings.scroll_index, 2);
    let r = c
        .settings_targets
        .rect_of(&SettingsHit::Step(Row::Scale, 1))
        .unwrap();
    click(&mut c, r);
    let _ = c.frame_rgba();
    let kept = store.read().unwrap();
    assert!(kept.contains("sound=80") && kept.contains("scroll=2") && kept.contains("scale=100"));

    // Back to the menu.
    let r = c.settings_targets.rect_of(&SettingsHit::Back).unwrap();
    click(&mut c, r);
    assert_eq!(c.shell.screen, Screen::Menu);

    let mut again = Client::new();
    again.attach_store(Box::new(store.clone()));
    again.set_window((1920, 1080), 1.0);
    assert_eq!(again.settings, c.settings);
    assert_eq!(again.ui_scale().percent, 100);

    // Reset restores the defaults and keeps them.
    open_settings(&mut c);
    let r = c.settings_targets.rect_of(&SettingsHit::Reset).unwrap();
    click(&mut c, r);
    assert_eq!(c.settings, Settings::default());
    assert_eq!(c.ui_scale().percent, 150);
    assert!(store.read().unwrap().contains("scale=auto"));
    assert!(store.read().unwrap().contains("sound=100"));
}

/// An output that plays (a stand-in for a device).
struct Playing;

impl glasnost_audio::output::Output for Playing {
    fn rate(&self) -> u32 {
        48_000
    }
    fn pump(&mut self, mixer: &mut glasnost_audio::mixer::Mixer) {
        mixer.clear();
    }
    fn state(&self) -> glasnost_audio::output::OutputState {
        glasnost_audio::output::OutputState::Running
    }
}

/// The settings screen says when nothing is heard, and why (design: native
/// audio): before a game, what is known without a device; then the
/// output's own reason; nothing while an output plays.
#[test]
fn the_settings_screen_says_when_there_is_no_sound() {
    use glasnost_audio::output::{NullOutput, known_silent};
    let mut c = Client::new();
    assert_eq!(c.no_sound().as_deref(), known_silent());
    open_settings(&mut c);
    c.audio = Some(Audio::new(Box::new(NullOutput::new(
        48_000,
        "no device here",
    ))));
    assert_eq!(c.no_sound().as_deref(), Some("no device here"));
    let _ = c.frame_rgba();
    c.audio = Some(Audio::new(Box::new(Playing)));
    assert_eq!(c.no_sound(), None);
    let _ = c.frame_rgba();
}

/// Rebinding refuses a key another action has, accepts a free one, and the
/// game then takes the new key.
#[test]
fn rebinding_checks_conflicts_and_changes_what_a_key_does() {
    let mut c = Client::new();
    open_settings(&mut c);
    let r = c.settings_targets.rect_of(&SettingsHit::Rebind(0)).unwrap();
    click(&mut c, r);
    assert_eq!(c.rebinding, Some(0));
    c.key(Key::Char('x'), true);
    assert_eq!(c.rebinding, Some(0), "refused, still waiting");
    assert!(c.settings_note.contains("scatter"), "{}", c.settings_note);
    assert_eq!(c.settings.bindings.key(Action::Stop), 's');
    c.key(Key::Char('q'), true);
    assert_eq!(c.rebinding, None);
    assert_eq!(c.settings.bindings.key(Action::Stop), 'q');
    assert_eq!(
        bound_with(&c.settings.bindings, Key::Char('q')),
        Some(Bound::Command(KeyCommand::Stop))
    );
    assert_eq!(bound_with(&c.settings.bindings, Key::Char('s')), None);
    assert_eq!(
        bound_with(&c.settings.bindings, Key::Escape),
        Some(Bound::Options)
    );
    // Escape cancels a rebinding, then leaves the screen.
    let _ = c.frame_rgba();
    let r = c.settings_targets.rect_of(&SettingsHit::Rebind(1)).unwrap();
    click(&mut c, r);
    c.key(Key::Escape, true);
    assert_eq!(c.rebinding, None);
    assert_eq!(c.shell.screen, Screen::Settings);
    c.key(Key::Escape, true);
    assert_eq!(c.shell.screen, Screen::Menu);
}

/// The relay address last tried is kept and comes back.
#[test]
fn the_last_relay_is_remembered() {
    let store = Shared::default();
    let mut c = Client::new();
    c.attach_store(Box::new(store.clone()));
    assert_eq!(c.netform.relay, DEFAULT_RELAY);
    c.netform.relay = " ws://relay.example:1234/ ".into();
    c.remember_relay();
    let mut again = Client::new();
    again.attach_store(Box::new(store.clone()));
    assert_eq!(again.netform.relay, "ws://relay.example:1234/");
    // Reset does not forget the relay.
    open_settings(&mut again);
    let r = again.settings_targets.rect_of(&SettingsHit::Reset).unwrap();
    click(&mut again, r);
    assert_eq!(again.settings.relay, "ws://relay.example:1234/");
}

/// A store that refuses writes leaves the screen working and says so.
#[test]
fn a_refusing_store_gives_a_note_not_a_failure() {
    struct Refuses;
    impl Store for Refuses {
        fn read(&self) -> Option<String> {
            None
        }
        fn write(&self, _: &str) -> Result<(), String> {
            Err("blocked".into())
        }
    }
    let mut c = Client::new();
    c.attach_store(Box::new(Refuses));
    assert_eq!(c.settings, Settings::default());
    open_settings(&mut c);
    let r = c
        .settings_targets
        .rect_of(&SettingsHit::Step(Row::Music, -1))
        .unwrap();
    click(&mut c, r);
    assert_eq!(c.settings.music, 20);
    assert!(c.settings_note.contains("blocked"));
    let _ = c.frame_rgba();
}

/// Settings never reach the simulation: the same game played under two very
/// different settings has the same state hash at every tick.
#[test]
fn state_hash_is_the_same_under_any_settings() {
    use glasnost_ai::fixture;
    use glasnost_ai::game::Game;
    use glasnost_sim::econ::setup::{self as econ, Player};
    let play = |extreme: bool| {
        let mut c = Client::new();
        if extreme {
            let mut b = Bindings::default();
            b.rebind(Action::Stop, 'q').unwrap();
            c.settings = Settings {
                sound: 0,
                voices: 0,
                music: 0,
                scroll_index: 0,
                ui_scale: 300,
                // design: readable text and display scale (lead's request 2026-11-10): no setting reaches the hash
                display_scale: 3,
                enhanced_visuals: true,
                sprite_filter: crate::settings::SpriteFilter::Xbrz,
                vfx_quality: crate::settings::VfxQuality::Low,
                captions: false,
                colour_blind: true,
                bindings: b,
                relay: "ws://elsewhere/".into(),
                rejoin: None,
                direct: false,
                ice: "stun:elsewhere:3478".into(),
                tool_tips: false,
                // design: touch and touchpad scrolling (lead's request 2026-11-10): no setting reaches the hash
                touchpad_scroll: false,
                // design: map picker (lead's request 2026-11-13): no setting reaches the hash
                maps: glasnost_ui::mappick::MapQuery {
                    search: "ridge".into(),
                    players: 4,
                    sort: glasnost_ui::mappick::Sort::Name,
                    ..Default::default()
                },
                catalog_feeds: vec!["https://mods.example.com/catalog.json".into()],
                catalog_active: "https://mods.example.com/catalog.json".into(),
                mod_options: Default::default(),
                campaign_progress: Default::default(),
                rejoin_mission: None,
            };
            c.settings_changed();
        }
        let rules = fixture::rules();
        let players = [
            Player {
                name: "Person".into(),
                country: "Alphaland".into(),
                ..Default::default()
            },
            Player {
                name: "Machine".into(),
                country: "Betaland".into(),
                ai: true,
                ..Default::default()
            },
        ];
        let s = econ::skirmish(&rules, &players, econ::Settings::default(), 0, 7);
        let mut g = Game::new(rules, &fixture::map(), "synthetic", fixture::catalogue(), s)
            .expect("the synthetic skirmish loads");
        let mut hashes = Vec::new();
        for _ in 0..120 {
            g.step();
            hashes.push(g.state_hash());
        }
        hashes
    };
    assert_eq!(play(false), play(true));
}

/// The edge-scroll cursor's frames (S-0213 table E: the allowed and the
/// blocked variant of the eight directions).
const EDGE_FRAMES: std::ops::RangeInclusive<u16> = 2..=17; // spec: S-0213 table E (frames 2 to 9 allowed, 10 to 17 blocked)

/// A started game past the order block of its first ticks, with a
/// synthetic cursor image of every battlefield frame, and the client
/// focused.
fn cursor_game() -> Client {
    let mut c = super::access_tests::client((800, 600), 100);
    super::access_tests::start_by_keyboard(&mut c);
    c.focused = true;
    let s = c.session.as_mut().expect("a game");
    // Frames up to the last of S-0214 table CS (503).
    s.set_test_cursor(504, (8, 8));
    while s.play.game.world.tick <= s.play.game.world.orders_blocked_through {
        s.step();
    }
    c
}

/// One unfrozen cycle's scrolling at real time `t`, then the frame's cursor.
fn cursor_cycle(c: &mut Client, t: i64) -> Option<u16> {
    let s = c.session.as_mut().expect("a game");
    s.clock_ms = t;
    s.scroll_cycle(t as u64, [false; 4], true);
    s.update_cursor(&mut c.painter);
    s.cursor_frame()
}

/// #86. spec: S-0101 claim 12 (edge scrolling only without a mouse button held), S-0213 claim 24
/// (the edge-scroll cursor shows during edge scrolling)
///
/// A button pressed on the battlefield and held while the pointer moves onto the screen's edge
/// neither scrolls the view nor shows the edge-scroll cursor; released there, both follow.
#[test]
fn a_held_button_shows_no_edge_cursor() {
    let mut c = cursor_game();
    let s = c.session.as_ref().expect("a game");
    let m = s.map_rect();
    let inside = Point::new(m.x + m.w / 2, m.y + m.h / 2);
    let edge = Point::new(m.x + m.w / 2, 0);
    let centre = s.view().origin;
    c.pointer_down(Button::Left, inside);
    c.pointer_moved(edge);
    let held = cursor_cycle(&mut c, 20_000);
    assert_eq!(
        c.session.as_ref().unwrap().view().origin,
        centre,
        "a held button: no edge scroll"
    );
    assert!(
        !held.is_some_and(|f| EDGE_FRAMES.contains(&f)),
        "a held button: no edge-scroll cursor, got {held:?}"
    );
    c.pointer_up(Button::Left, edge, Modifiers::default());
    let released = cursor_cycle(&mut c, 20_016);
    assert!(
        released.is_some_and(|f| EDGE_FRAMES.contains(&f)),
        "released at the edge: the edge-scroll cursor, got {released:?}"
    );
}

/// #83. spec: S-0101 F8 (the cursor probe reads each cell's height level) and F1 (a cell's
/// level lifts it by the terrain lift per level)
///
/// With every cell of the world raised by 4 levels in play, the cell under a point is the one
/// the load-time map gives 4 terrain lifts lower on the screen.
#[test]
fn the_cursor_cell_follows_the_world_levels() {
    let mut c = super::access_tests::client((800, 600), 100);
    super::access_tests::start_by_keyboard(&mut c);
    let s = c.session.as_mut().expect("a game");
    let m = s.map_rect();
    let lift = glasnost_render::projection::TERRAIN_LIFT * 4;
    let p = Point::new(m.x + m.w / 2, m.y + m.h / 2 - lift);
    let lower = s.under(Point::new(p.x, p.y + lift)).0;
    let grid = &mut s.play.game.world.cells.grid;
    let all: Vec<_> = grid.iter().map(|(xy, _)| xy).collect();
    for xy in all {
        grid.get_mut(xy).expect("a legal cell").level += 4;
    }
    assert_eq!(s.under(p).0, lower);
}

/// Animated cursors of at least four frames (S-0214 table C).
const ANIMATED: [std::ops::RangeInclusive<u16>; 3] = [
    18..=30,   // spec: S-0214 table C (select, toggle select: 18–30)
    31..=40,   // spec: S-0214 table C (move frames 31–40)
    110..=118, // spec: S-0214 table C (deploy, area attack: 110–118)
];

/// A point on the battlefield, away from the screen's edges, where an
/// animated cursor shows, and that cursor's first frame.
fn animated_point(c: &mut Client, t: i64) -> (Point, u16) {
    let m = c.session.as_ref().expect("a game").map_rect();
    for dy in (40..m.h - 40).step_by(4) {
        for dx in (40..m.w - 40).step_by(4) {
            let p = Point::new(m.x + dx, m.y + dy);
            c.pointer_moved(p);
            let s = c.session.as_mut().expect("a game");
            s.clock_ms = t;
            s.update_cursor(&mut c.painter);
            if let Some(r) = s
                .cursor_frame()
                .and_then(|f| ANIMATED.iter().find(|r| r.contains(&f)))
            {
                return (p, *r.start());
            }
        }
    }
    let s = c.session.as_ref().unwrap();
    panic!(
        "no point shows an animated cursor; selection {:?}, map {m:?}",
        s.play.selection
    );
}

/// The frame's cursor at real time `t`, without a scroll cycle.
fn cursor_at(c: &mut Client, t: i64) -> Option<u16> {
    let s = c.session.as_mut().expect("a game");
    s.clock_ms = t;
    s.update_cursor(&mut c.painter);
    s.cursor_frame()
}

/// #85. spec: S-0214 claim 22 (changing cursor kind starts at its first frame and restarts the
/// interval; the clock advances a frame every 4 units of 16 milliseconds)
///
/// An animated action cursor that gave way to the system pointer (over the sidebar) or to the
/// edge-scroll cursor starts again at its first frame when the pointer comes back.
#[test]
fn a_cursor_shown_again_starts_at_its_first_frame() {
    let mut c = cursor_game();
    // An own vehicle selected: the ground offers a move.
    let unit = super::access_tests::own(&c, glasnost_sim::rules::Kind::Vehicle)[0];
    c.session.as_mut().unwrap().play.selection = vec![unit];
    let (p, first) = animated_point(&mut c, 30_000);
    // Restart at a known time: away from the map, then back.
    c.pointer_left();
    let _ = cursor_at(&mut c, 30_000);
    c.pointer_moved(p);
    assert_eq!(cursor_at(&mut c, 40_000), Some(first));
    // Three advances, 64 ms apart.
    let advance = |c: &mut Client, t: i64| {
        for k in 1..=3 {
            assert_eq!(cursor_at(c, t + 64 * k), Some(first + k as u16));
        }
    };
    advance(&mut c, 40_000);
    // Over the sidebar the system pointer shows; back on the map, the
    // select cursor starts again.
    let m = c.session.as_ref().unwrap().map_rect();
    c.pointer_moved(Point::new(m.x + m.w + 20, m.y + m.h / 2));
    assert_eq!(cursor_at(&mut c, 40_208), None, "the system pointer");
    c.pointer_moved(p);
    assert_eq!(
        cursor_at(&mut c, 40_272),
        Some(first),
        "after the system pointer"
    );
    // The edge-scroll cursor, then back to the same place.
    advance(&mut c, 40_272);
    let centre = c.session.as_ref().unwrap().centre();
    c.pointer_moved(Point::new(m.x + m.w / 2, 0));
    let edge = cursor_cycle(&mut c, 40_480);
    assert!(edge.is_some_and(|f| EDGE_FRAMES.contains(&f)), "{edge:?}");
    c.pointer_moved(p);
    // While the edge momentum runs out the retained direction's cursor
    // shows; the view is put back before each frame's cursor, so that `p`
    // keeps its object.
    let mut t = 40_496;
    let back = loop {
        let s = c.session.as_mut().unwrap();
        s.clock_ms = t;
        s.scroll_cycle(t as u64, [false; 4], true);
        s.set_centre(centre);
        s.update_cursor(&mut c.painter);
        let f = s.cursor_frame();
        if !f.is_some_and(|f| EDGE_FRAMES.contains(&f)) {
            break f;
        }
        t += 16;
        assert!(t < 50_000, "the edge momentum runs out");
    };
    assert_eq!(back, Some(first), "after the edge-scroll cursor");
}

/// #103. design: render (#103): the painter's atlas takes the device's
/// side; the running game's art and its cursor frames are registered again
/// in it, so the frame is the same picture.
#[test]
fn the_painter_atlas_takes_the_device_side() {
    let mut c = cursor_game();
    let m = c.session.as_ref().unwrap().map_rect();
    c.pointer_moved(Point::new(m.x + m.w / 2, m.y + m.h / 2));
    let before = c.frame_rgba();
    assert!(c.session.as_ref().unwrap().draws_cursor());
    c.fit_atlas(1024);
    assert_eq!(c.painter.atlas.size(), 1024);
    let after = c.frame_rgba();
    assert!(c.session.as_ref().unwrap().draws_cursor());
    assert!(before == after, "the same picture in the smaller atlas");
}

/// #100. design: render (#100): a new device after a loss holds none of the
/// uploads, so the palettes, the whole atlas and the radar image go with the
/// next frame, with no tick between.
#[test]
fn a_new_device_gets_everything_again() {
    let mut c = cursor_game();
    let radar = |c: &mut Client| {
        let (_, images) = c.frame();
        images.changed.iter().any(|(id, ..)| *id == RADAR_IMAGE)
    };
    radar(&mut c);
    assert!(!radar(&mut c), "the radar goes once a tick");
    // What the old device's uploads left: nothing to send.
    c.painter.dirty = false;
    c.painter.atlas.uploaded();
    c.new_device();
    assert!(c.painter.dirty, "the palettes");
    assert!(c.painter.atlas.dirty(), "the atlas");
    assert!(radar(&mut c), "the radar, in the same tick");
}

/// Guard against unboxed fields or nested async state machines inflating
/// native debug stacks (`CARGO_PROFILE_DEV_DEBUG=0`, 2 MiB test thread stack)
/// or the 1 MiB `wasm32` stack.
#[test]
fn client_and_job_futures_stay_bounded_on_the_stack() {
    use std::mem::{size_of, size_of_val};

    assert!(
        size_of::<Client>() <= 24 * 1024,
        "Client grew to {} bytes",
        size_of::<Client>()
    );
    assert!(
        size_of::<Session>() <= 12 * 1024,
        "Session grew to {} bytes",
        size_of::<Session>()
    );
    assert!(
        size_of::<Painter>() <= 1024,
        "Painter grew to {} bytes",
        size_of::<Painter>()
    );
    assert!(
        size_of::<Job>() <= 1024,
        "Job grew to {} bytes",
        size_of::<Job>()
    );

    let f_run_job = run_job(Job::Mount(Vec::new()));
    assert!(
        size_of_val(&f_run_job) <= 4 * 1024,
        "run_job future grew to {} bytes",
        size_of_val(&f_run_job)
    );
    drop(f_run_job);

    let mut vfs = Vfs::default();
    let rules = crate::game::RuleFiles::default();
    let f_prepare = install::prepare_with_rules(&mut vfs, &rules);
    assert!(
        size_of_val(&f_prepare) <= 8 * 1024,
        "prepare_with_rules future grew to {} bytes",
        size_of_val(&f_prepare)
    );
    drop(f_prepare);

    let f_mod = ModChoice::Remove.run(Vfs::default(), None, false, Arc::new(()), None);
    assert!(
        size_of_val(&f_mod) <= 4 * 1024,
        "ModChoice::run future grew to {} bytes",
        size_of_val(&f_mod)
    );
    drop(f_mod);

    let mut lib = ModLibrary::default();
    let mut work = crate::game::mod_package::Work::default();
    let f_import = lib.import(bytes::Bytes::new(), None, &mut work);
    assert!(
        size_of_val(&f_import) <= 1024,
        "ModLibrary::import future grew to {} bytes",
        size_of_val(&f_import)
    );
    drop(f_import);
}

fn test_campaign_plan(is_coop: bool) -> campaign::MissionStartPlan {
    let bytes = crate::game::mod_package::tests::zip(&[
        (
            "mod.json",
            br#"{"schema":1,"id":"test.campaign","version":"1.0.0","name":"Test Campaign","rules":["setup.jsonc"]}"#,
        ),
        (
            "setup.jsonc",
            include_bytes!("../../../../data/synthetic/user-rules/setup.jsonc"),
        ),
    ]);
    let pkg = Arc::new(ModPackage::parse(&bytes).expect("valid minimal test mod"));
    let owner_zip_sha256 = pkg.zip_sha256();
    let set = ModLibrary::single(pkg)
        .resolve()
        .expect("resolve test mod")
        .expect("non-empty ModSet");
    let key = glasnost_sim::mission::MissionKey {
        owner_id: "test.campaign".into(),
        owner_version: "1.0.0".into(),
        owner_zip_sha256,
        mission_id: "m1".into(),
        map_name: "m1.map".into(),
        map_sha256: [1u8; 32],
        shared_inputs_digest: [2u8; 32],
    };
    let opening = glasnost_sim::mission::MissionOpening {
        houses: Vec::new(),
        forces: Vec::new(),
        waypoints: Vec::new(),
        zones: Vec::new(),
    };
    let mut houses = BTreeMap::new();
    houses.insert("crew".into(), 0);
    houses.insert("guard".into(), 1);
    let meta = glasnost_sim::mission::MissionRuntimeMeta {
        key: key.clone(),
        houses,
        human_count: 1,
        waypoints: BTreeMap::new(),
        zones: BTreeMap::new(),
        objective_ids: vec!["obj1".into()],
        transmission_ids: Vec::new(),
    };
    campaign::MissionStartPlan {
        owner_id: "test.campaign".into(),
        owner_version: "1.0.0".into(),
        owner_zip_sha256,
        mission_id: "m1".into(),
        map_name: "m1.map".into(),
        map_label: "Mission 1".into(),
        map_origin: crate::game::session::MapOrigin::MissionPackaged {
            owner_index: 0,
            map_index: 0,
        },
        opening,
        meta,
        key,
        programs: crate::game::mod_package::LaunchPrograms {
            scripts: Vec::new(),
            script_sources: Vec::new(),
            mission: None,
        },
        hud_lookup: glasnost_ui::mod_hud::MissionHudLookup::default(),
        mod_options: Default::default(),
        default_ai: None,
        named_ais: Vec::new(),
        package: set,
        is_coop,
        is_guest: false,
    }
}

fn test_campaign_end() -> End {
    End {
        ticks: 100,
        draw: false,
        units: 600,
        rows: Vec::new(),
        campaign: Some(Box::new(glasnost_ui::end::CampaignEnd {
            mission_title: "Mission 1".into(),
            succeeded: true,
            result_text: None,
            objectives: Vec::new(),
            agreement: glasnost_ui::end::CampaignAgreementView::Pending {
                seconds_left: 120,
                forfeit_warning: "Leaving forfeits credit.".into(),
            },
            can_retry: true,
            can_next: false,
            next_label: None,
            is_coop: true,
            cue_playing: None,
        })),
    }
}

fn test_mission_begin(
    instance: [u8; 16],
    content: glasnost_net::lobby::content::ContentId,
) -> glasnost_net::lobby::Begin {
    let install = synthetic_install();
    glasnost_net::lobby::Begin {
        content: Some(content),
        build: net::BUILD.into(),
        rules_hash: "rules".into(),
        map: glasnost_net::lobby::MapChoice {
            hash: "hash".into(),
            label: "Mission 1".into(),
            starts: 2,
        },
        seed: 77,
        setup: glasnost_ui::setup::Setup::new(&install.setup),
        slots: Vec::new(),
        rows: Vec::new(),
        names: vec!["P1".into(), "P2".into()],
        params: Default::default(),
        you: 0,
        ticket: [9u8; 16],
        mission: Some(glasnost_net::lobby::MissionBegin {
            instance,
            interruption_gen: 1,
            prior_abort: false,
        }),
    }
}

/// `#631` R6 P1.2 + R7 P1.2 + R8 P2.2: Free Pack / music-less briefing & result
/// cues pump cleanly to completion, `Stand::Menu` pumps only `CueBus::Music`,
/// `Stand::Play` pumps all cues, and `OutputState::Silent(_)` stops cues
/// immediately instead of spinning forever.
#[test]
fn campaign_cue_pumps_without_music_and_stops_on_silent_output() {
    use glasnost_audio::CueBus;
    use glasnost_audio::mixer::Mixer;
    use glasnost_audio::output::{NullOutput, Output, OutputState};
    use glasnost_fmt::pcm::Pcm;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct CountingOutput {
        samples: Rc<RefCell<Vec<i16>>>,
    }
    impl Output for CountingOutput {
        fn rate(&self) -> u32 {
            8_000
        }
        fn pump(&mut self, mixer: &mut Mixer) {
            let mut block = [0i16; 400 * 2];
            mixer.render(&mut block);
            self.samples.borrow_mut().extend_from_slice(&block);
        }
        fn resume(&mut self) {}
        fn state(&self) -> OutputState {
            OutputState::Running
        }
    }

    let wav = Arc::new(Pcm::synthetic_tone(8_000, 1, 600, 40, 8_000, 1).to_wav());

    // 1. Free Pack / music-less install on Screen::Campaigns and Screen::End.
    let out = CountingOutput::default();
    let samples = Rc::clone(&out.samples);
    let mut c = Client::new();
    c.audio = Some(Audio::new(Box::new(out)));
    assert!(c.audio.as_ref().unwrap().music().is_none());
    c.shell.screen = Screen::Campaigns;
    assert!(c.play_campaign_cue(wav.clone(), CueBus::Voice));
    assert!(
        c.audio_needs_pump(),
        "music-less Screen::Campaigns must pump active briefing cues"
    );
    for step in 0..8 {
        c.screen_music(step * 20);
    }
    assert!(
        !samples.borrow().is_empty(),
        "briefing cue should render samples on music-less install"
    );
    assert!(
        !c.audio_needs_pump(),
        "once the briefing cue finishes, pumping must stop"
    );

    // 2. In-game Stand::Menu vs Stand::Play cue gating (R7 P1.2).
    let mut setup = glasnost_ai::fixture::setup(7);
    setup.houses[0].ai = false;
    setup.bases = false;
    setup.unit_count = 0;
    setup.skirmish.short_game = Some(false);
    setup.skirmish.crates = Some(false);
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        glasnost_ai::fixture::rules(),
        glasnost_ai::fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let mut s = Session::bare(loaded, "cue-test".into(), None).unwrap();
    s.paused = true;
    c.session = Some(s);
    c.shell.screen = Screen::Game;
    c.focused = true;
    // Sync audio stand to Stand::Menu first.
    c.audio
        .as_mut()
        .unwrap()
        .frame_in(100, Stand::Menu, &mut c.unsync);
    assert!(c.play_campaign_cue(wav.clone(), CueBus::Voice));
    assert!(
        !c.audio_needs_pump(),
        "Stand::Menu must not wake for Voice cues while paused"
    );
    assert!(c.play_campaign_cue(wav.clone(), CueBus::Music));
    assert!(
        c.audio_needs_pump(),
        "Stand::Menu must wake for Music-bus cues"
    );
    c.session.as_mut().unwrap().paused = false;
    c.audio
        .as_mut()
        .unwrap()
        .frame_in(120, Stand::Play, &mut c.unsync);
    assert!(c.play_campaign_cue(wav.clone(), CueBus::Voice));
    assert!(
        c.audio_needs_pump(),
        "Stand::Play must wake for Voice transmission cues"
    );

    // 3. OutputState::Silent(_) must stop cues instead of spinning (R6 P1.2).
    let mut silent = Client::new();
    silent.shell.screen = Screen::End(test_campaign_end());
    let mut audio = Audio::new(Box::new(NullOutput::new(8_000, "no audio device")));
    audio.play_cue(wav, CueBus::Voice).unwrap();
    silent.audio = Some(audio);
    assert!(silent.audio_needs_pump());
    silent.screen_music(200);
    assert!(
        !silent.audio.as_ref().unwrap().has_cue(),
        "screen_music must stop cues on Silent output"
    );
    assert!(
        !silent.audio_needs_pump(),
        "Silent output must not keep audio_needs_pump armed forever"
    );
}

/// `#631` R6 P1.1 + R2 P2.3: `Origin::Disputed` is strictly read-only
/// (`is_loadable() == false`), disputed missions refuse `Kind::Save` in both
/// `write_match` and `Finished::Encoded`, cancelling any pending save write
/// immediately upon veto while still allowing read-only disputed replay export.
#[test]
fn disputed_origin_is_read_only_and_disputed_mission_vetoes_save_writes() {
    use crate::game::recording::{Kind, Origin};

    assert!(Origin::Exact.is_loadable());
    assert!(Origin::Recovered.is_loadable());
    assert!(!Origin::Unverified.is_loadable());
    assert!(!Origin::Disputed.is_loadable());
    assert!(Origin::Disputed.is_disputed());

    let mut setup = glasnost_ai::fixture::setup(7);
    setup.houses[0].ai = false;
    setup.bases = false;
    setup.unit_count = 0;
    setup.skirmish.short_game = Some(false);
    setup.skirmish.crates = Some(false);
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        glasnost_ai::fixture::rules(),
        glasnost_ai::fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let mut s = Session::bare(loaded, "disputed-test".into(), None).unwrap();
    let plan = test_campaign_plan(true);
    let controller = glasnost_ai::gameplay::Program::compile_with(
        "function on_start() end",
        &["start"],
        None,
        false,
        glasnost_ai::gameplay::ProgramOptions {
            api_version: Some(2),
            hud: true,
            ..Default::default()
        },
    )
    .unwrap()
    .bind_mission(&plan.meta)
    .unwrap();
    let map = glasnost_ai::fixture::map();
    let mut world = s.play.game.world.clone();
    world.activate_object_cap();
    let mission_game = glasnost_ai::game::Game::from_mission_start(
        world,
        &map,
        "disputed-test",
        s.play.game.replay().setup.clone(),
        plan.key.clone(),
        Default::default(),
        None,
        &[],
        &controller,
    )
    .unwrap();
    s.replace_game(mission_game);
    let mut c = Client::new();
    c.session = Some(s);
    c.shell.screen = Screen::Game;
    c.campaign.active = Some(campaign::ActiveMission {
        plan,
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Solo,
        disputed_reason: None,
        interruption: None,
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some([3u8; 32]),
        instance: Some([4u8; 16]),
        start_info_digest: Some([5u8; 32]),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: false,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });

    // Simulate an in-flight Kind::Save before the veto latches.
    let ticket = Arc::new(());
    c.files.ticket = Some(ticket.clone());
    c.files.writing = Some((Kind::Save, 10));

    // Latching a disputed veto must immediately cancel the pending save.
    c.latch_mission_disputed("Conflicting rejoin history.");
    assert!(c.is_mission_disputed());
    assert!(
        c.files.writing.is_none(),
        "pending Kind::Save must be cancelled on veto"
    );

    // Starting a new Kind::Save while disputed is rejected.
    c.write_match(Kind::Save);
    assert!(c.files.writing.is_none());
    assert!(c.job.is_none());
    assert!(c.files.error);

    // Even if a stale Finished::Encoded arrives for Kind::Save, it is rejected.
    let stale_ticket = Arc::new(());
    c.files.ticket = Some(stale_ticket.clone());
    c.files.writing = Some((Kind::Save, 10));
    c.match_done(MatchResult {
        ticket: Arc::downgrade(&stale_ticket),
        result: Ok(records::Finished::Encoded(
            "bad.glsave".into(),
            vec![1, 2, 3],
        )),
    });
    assert!(
        c.files.request.is_none(),
        "disputed Finished::Encoded for Kind::Save must never emit a save request"
    );
    assert!(c.files.error);

    // Diagnostic replay export remains allowed (via capture_disputed_replay).
    c.files.error = false;
    c.files.active = Some(crate::game::recording::Inputs {
        map: glasnost_net::lobby::MapChoice {
            hash: "hash".into(),
            label: "Mission 1".into(),
            starts: 2,
        },
        package: None,
        layout: None,
        roster: None,
        loose_rules: false,
        loose_ai: false,
        origin: Origin::Exact,
    });
    c.write_match(Kind::Replay);
    assert!(
        matches!(c.files.writing, Some((Kind::Replay, _))),
        "disputed missions must still allow read-only diagnostic replay export"
    );
    assert!(c.job.is_some());
}

/// `#631` R6 P2.2: `background_pump` on `Screen::End` tracks the 120 s local
/// decision deadline, redraws on timeout, and redraws + grants credit when a
/// matching `FromRelay::MissionDecision` arrives.
#[test]
fn coop_campaign_end_background_pump_tracks_decision_and_timeout() {
    use crate::game::link::{Link, LinkState};
    use glasnost_net::hub::MISSION_DECISION_TIMEOUT_MS;
    use glasnost_net::lobby::{
        FromRelay, MissionAgreed, MissionDecision, MissionReport, MissionResultKind,
        content::ContentId, wire as lobby_wire,
    };
    use std::collections::VecDeque;

    struct ScriptedLink {
        incoming: VecDeque<Vec<u8>>,
        state: LinkState,
    }
    impl Link for ScriptedLink {
        fn send(&mut self, _: Vec<u8>) {}
        fn recv(&mut self) -> Option<Vec<u8>> {
            self.incoming.pop_front()
        }
        fn state(&self) -> LinkState {
            self.state.clone()
        }
        fn close(&mut self) {
            self.state = LinkState::Closed("closed".into());
        }
    }

    let instance = [7u8; 16];
    let content: ContentId = [8u8; 32];
    let report = MissionReport {
        instance,
        content,
        seed: 77,
        match_digest: [3u8; 32],
        completed_ticks: 100,
        ran: 100,
        chain: [4u8; 32],
        state_hash: [5u8; 32],
        result: MissionResultKind::Success,
    };

    // Case A: 120 s timeout fires in background_pump and requests a redraw.
    let mut c = Client::new();
    c.shell.screen = Screen::End(test_campaign_end());
    c.settings.rejoin = Some(crate::settings::Rejoin {
        content: Some(content),
        options_digest: None,
        relay: "ws://relay.test/".into(),
        code: "ABCD".into(),
        slot: 0,
        ticket: [9u8; 16],
    });
    c.campaign.active = Some(campaign::ActiveMission {
        plan: test_campaign_plan(true),
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Pending {
            started_ms: 1_000,
            report,
        },
        disputed_reason: None,
        interruption: None,
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some(report.match_digest),
        instance: Some(instance),
        start_info_digest: Some([6u8; 32]),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: true,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });
    let expected_deadline = 1_000 + MISSION_DECISION_TIMEOUT_MS as i64;
    assert_eq!(
        c.next_background_deadline_ms(1_500),
        Some(expected_deadline)
    );
    assert!(
        c.background_pump(expected_deadline),
        "timeout transition on Screen::End must trigger a redraw"
    );
    assert!(matches!(
        c.campaign.active.as_ref().unwrap().agreement,
        campaign::MissionAgreement::Unconfirmed { .. }
    ));
    assert!(c.settings.rejoin.is_none(), "rejoin cleared on timeout");

    // Case B: Matching MissionDecision arrives in background_pump -> Confirmed + credit.
    let mut c2 = Client::new();
    c2.shell.screen = Screen::End(test_campaign_end());
    let plan = test_campaign_plan(true);
    let pkey = plan.progress_key().unwrap();
    let dec = MissionDecision {
        instance,
        content,
        seed: 77,
        match_digest: report.match_digest,
        agreed: Some(MissionAgreed::from_report(&report)),
        reason: None,
    };
    let mut incoming = VecDeque::new();
    incoming.push_back(lobby_wire::encode(&FromRelay::MissionDecision(dec)));
    let mut net_state = net::Net::new(
        Box::new(ScriptedLink {
            incoming,
            state: LinkState::Open,
        }),
        Some("ws://relay.test/".into()),
        net::Intent::Host,
    );
    net_state.begin = Some(test_mission_begin(instance, content));
    c2.net = Some(Box::new(net_state));
    c2.settings.rejoin = Some(crate::settings::Rejoin {
        content: Some(content),
        options_digest: None,
        relay: "ws://relay.test/".into(),
        code: "ABCD".into(),
        slot: 0,
        ticket: [9u8; 16],
    });
    c2.campaign.active = Some(campaign::ActiveMission {
        plan,
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Pending {
            started_ms: 1_000,
            report,
        },
        disputed_reason: None,
        interruption: None,
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some(report.match_digest),
        instance: Some(instance),
        start_info_digest: Some([6u8; 32]),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: true,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });
    assert!(
        c2.background_pump(2_000),
        "MissionDecision arrival on Screen::End must trigger a redraw"
    );
    assert_eq!(
        c2.campaign.active.as_ref().unwrap().agreement,
        campaign::MissionAgreement::Confirmed { unlocked: true }
    );
    assert!(
        c2.settings
            .campaign_progress
            .completed(&pkey)
            .iter()
            .any(|id| id == "m1")
    );
    assert!(
        c2.settings.rejoin.is_none(),
        "rejoin cleared on confirmation"
    );
}

/// `#631` R8 P2.1: On `Screen::End` with a pending co-op terminal agreement,
/// browser-hosted (`relay == None`) `LinkState::Closed` has `lost_game() == false`
/// and immediately transitions to `Unconfirmed` on `Screen::End`, whereas a
/// relay-hosted run with a rejoin ticket keeps `lost_game() == true`.
#[test]
fn browser_hosted_coop_end_closed_link_fails_immediately_while_relay_is_lost() {
    use crate::game::link::{Link, LinkState};
    use glasnost_net::lobby::{MissionReport, MissionResultKind, content::ContentId};

    struct ClosedLink(String);
    impl Link for ClosedLink {
        fn send(&mut self, _: Vec<u8>) {}
        fn recv(&mut self) -> Option<Vec<u8>> {
            None
        }
        fn state(&self) -> LinkState {
            LinkState::Closed(self.0.clone())
        }
        fn close(&mut self) {}
    }

    let instance = [11u8; 16];
    let content: ContentId = [12u8; 32];
    let report = MissionReport {
        instance,
        content,
        seed: 77,
        match_digest: [3u8; 32],
        completed_ticks: 100,
        ran: 100,
        chain: [4u8; 32],
        state_hash: [5u8; 32],
        result: MissionResultKind::Success,
    };

    // 1. Browser-hosted (relay == None): lost_game() is false, Closed transitions
    //    immediately to Unconfirmed while staying on Screen::End.
    let mut browser = Client::new();
    browser.shell.screen = Screen::End(test_campaign_end());
    let mut bnet = net::Net::new(
        Box::new(ClosedLink("Host closed the room.".into())),
        None,
        net::Intent::Host,
    );
    bnet.begin = Some(test_mission_begin(instance, content));
    browser.net = Some(Box::new(bnet));
    browser.campaign.active = Some(campaign::ActiveMission {
        plan: test_campaign_plan(true),
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Pending {
            started_ms: 1_000,
            report,
        },
        disputed_reason: None,
        interruption: None,
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some(report.match_digest),
        instance: Some(instance),
        start_info_digest: Some([6u8; 32]),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: true,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });
    assert!(
        !browser.lost_game(),
        "browser-hosted Screen::End must not take the relay rejoin-lost path"
    );
    assert!(browser.background_pump(1_500));
    assert!(
        matches!(browser.shell.screen, Screen::End(_)),
        "browser-hosted disconnect must keep the player on Screen::End"
    );
    assert!(
        matches!(
            browser.campaign.active.as_ref().unwrap().agreement,
            campaign::MissionAgreement::Unconfirmed { .. }
        ),
        "pending terminal agreement must immediately become Unconfirmed on Closed"
    );
    assert!(browser.net.is_none());

    // 2. Relay-hosted with rejoin ticket: lost_game() is true while pending.
    let mut relay = Client::new();
    relay.shell.screen = Screen::End(test_campaign_end());
    let mut rnet = net::Net::new(
        Box::new(ClosedLink("socket reset".into())),
        Some("ws://relay.test/".into()),
        net::Intent::Host,
    );
    rnet.begin = Some(test_mission_begin(instance, content));
    relay.net = Some(Box::new(rnet));
    relay.settings.rejoin = Some(crate::settings::Rejoin {
        content: Some(content),
        options_digest: None,
        relay: "ws://relay.test/".into(),
        code: "ABCD".into(),
        slot: 0,
        ticket: [9u8; 16],
    });
    relay.campaign.active = Some(campaign::ActiveMission {
        plan: test_campaign_plan(true),
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Pending {
            started_ms: 1_000,
            report,
        },
        disputed_reason: None,
        interruption: None,
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some(report.match_digest),
        instance: Some(instance),
        start_info_digest: Some([6u8; 32]),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: true,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });
    assert!(
        relay.lost_game(),
        "relay-hosted Screen::End with pending agreement and ticket keeps lost_game() true"
    );
}

/// `#631` CR1-B P0 #1: A second disconnect during rejoin map load (when
/// `net.lockstep.is_none()`) must never overwrite the rotated `interruption_gen`
/// or wipe a Hub-propagated `prior_abort = true` veto, and `net_lost_inner`
/// clears `campaign.active` after freezing.
#[test]
fn second_disconnect_during_rejoin_map_load_preserves_rotated_gen_and_prior_abort_veto() {
    use crate::game::link::{Link, LinkState};
    use glasnost_net::lobby::{MissionBegin, content::ContentId};

    struct DummyLink;
    impl Link for DummyLink {
        fn send(&mut self, _: Vec<u8>) {}
        fn recv(&mut self) -> Option<Vec<u8>> {
            None
        }
        fn state(&self) -> LinkState {
            LinkState::Open
        }
        fn close(&mut self) {}
    }

    let instance = [0x11; 16];
    let content: ContentId = [0x22; 32];
    let start_digest = [0x33; 32];

    let mut setup = glasnost_ai::fixture::setup(7);
    setup.houses[0].ai = false;
    setup.bases = false;
    setup.unit_count = 0;
    setup.skirmish.short_game = Some(false);
    setup.skirmish.crates = Some(false);
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        glasnost_ai::fixture::rules(),
        glasnost_ai::fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let s = Session::bare(loaded, "p0-1-test".into(), None).unwrap();
    let info = glasnost_net::StartInfo::for_game(
        net::BUILD,
        &s.play.game,
        &s.map_id,
        Default::default(),
        Some(content),
    );
    let ls = glasnost_net::Session::new(glasnost_net::Config::new(33), info, 0, 0)
        .expect("valid lockstep session");

    let mut c = Client::new();
    c.session = Some(s);
    c.shell.screen = Screen::Game;
    let rejoin = crate::settings::Rejoin {
        content: Some(content),
        options_digest: None,
        relay: "ws://relay.test/".into(),
        code: "ABCD".into(),
        slot: 0,
        ticket: [9u8; 16],
    };
    c.settings.rejoin = Some(rejoin.clone());

    let initial_inter = crate::settings::MissionInterruption {
        room_code: "ABCD".into(),
        instance,
        start_info_digest: start_digest,
        slot: 0,
        interruption_gen: 1,
        h: 0,
        checkpoint_count: 0,
        checkpoint_chain: [0x44; 32],
        surrender_mask: 0,
        surrender_digest: [0x55; 32],
        state_hash_at_h: Some([0x66; 32]),
        final_report: None,
        veto: false,
    };

    let mut net1 = net::Net::new(
        Box::new(DummyLink),
        Some("ws://relay.test/".into()),
        net::Intent::Host,
    );
    net1.begin = Some(test_mission_begin(instance, content));
    net1.lockstep = Some(ls);
    c.net = Some(Box::new(net1));
    c.campaign.active = Some(campaign::ActiveMission {
        plan: test_campaign_plan(true),
        launch_ticket: 1,
        credited: false,
        agreement: campaign::MissionAgreement::Solo,
        disputed_reason: None,
        interruption: Some(initial_inter.clone()),
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some([0x77; 32]),
        instance: Some(instance),
        start_info_digest: Some(start_digest),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: false,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });

    // 1. First disconnect while live lockstep is active freezes gen=1, veto=false
    //    and clears campaign.active.
    c.net_lost("link dropped");
    assert!(c.campaign.active.is_none());
    assert_eq!(
        c.campaign
            .in_memory_interruption
            .as_ref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((1, false))
    );
    assert_eq!(
        c.settings
            .rejoin_mission
            .as_deref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((1, false))
    );

    // 2. Rejoin accepted: FromRelay::Rejoined rotates interruption_gen=2 and sets
    //    prior_abort=true while map load is still in progress (lockstep.is_none()).
    let mut rejoined_begin = test_mission_begin(instance, content);
    rejoined_begin.mission = Some(MissionBegin {
        instance,
        interruption_gen: 2,
        prior_abort: true,
    });
    let mut net2 = net::Net::new(
        Box::new(DummyLink),
        Some("ws://relay.test/".into()),
        net::Intent::Rejoin(rejoin),
    );
    net2.begin = Some(rejoined_begin.clone());
    assert!(net2.lockstep.is_none());
    c.net = Some(Box::new(net2));
    c.note_mission_rejoined(&rejoined_begin, "ABCD");

    assert_eq!(
        c.campaign
            .in_memory_interruption
            .as_ref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((2, true))
    );
    assert_eq!(
        c.settings
            .rejoin_mission
            .as_deref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((2, true))
    );

    // Even if a stale ActiveMission with gen=1, veto=false were still attached
    // during rejoin map load, a second disconnect with lockstep.is_none() must
    // NOT overwrite gen=2 or clear veto=true.
    c.campaign.active = Some(campaign::ActiveMission {
        plan: test_campaign_plan(true),
        launch_ticket: 2,
        credited: false,
        agreement: campaign::MissionAgreement::Solo,
        disputed_reason: None,
        interruption: Some(initial_inter),
        base_ticks: 0,
        base_orders_len: 0,
        match_digest: Some([0x77; 32]),
        instance: Some(instance),
        start_info_digest: Some(start_digest),
        slot: Some(0),
        interruption_gen: 1,
        report_sent: false,
        abort_sent: false,
        early_decision: None,
        result_cue: None,
    });
    c.net_lost("socket reset during rejoin map load");

    assert!(c.campaign.active.is_none());
    assert_eq!(
        c.campaign
            .in_memory_interruption
            .as_ref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((2, true)),
        "second disconnect during rejoin map load must keep rotated gen=2 and veto=true"
    );
    assert_eq!(
        c.settings
            .rejoin_mission
            .as_deref()
            .map(|r| (r.interruption_gen, r.veto)),
        Some((2, true)),
        "persisted rejoin_mission must keep rotated gen=2 and veto=true"
    );
}

/// `#631` CR1-B P1 #2: `reconcile_mission_transfer` must latch a veto when
/// `!donor_terminal && donor_ran == rec.h` and `state_hash_at_h` is `None` or
/// disagrees with `t.hash`, and `MissionInterruption::is_valid()` rejects
/// nonterminal non-vetoed records with `state_hash_at_h: None`.
#[test]
fn reconcile_mission_transfer_vetoes_missing_or_mismatched_state_hash_at_h() {
    use glasnost_net::lobby::MissionBegin;
    use glasnost_net::rejoin::{MissionCheckpointHistory, Transfer, mission_chain_seed};
    use glasnost_net::session::Catchup;

    let mut setup = glasnost_ai::fixture::setup(7);
    setup.houses[0].ai = false;
    setup.bases = false;
    setup.unit_count = 0;
    setup.skirmish.short_game = Some(false);
    setup.skirmish.crates = Some(false);
    let loaded = crate::mapview::load::Loaded::bare(
        glasnost_ai::fixture::map(),
        glasnost_ai::fixture::rules(),
        glasnost_ai::fixture::catalogue(),
        &setup,
    )
    .unwrap();
    let s = Session::bare(loaded, "p1-2-test".into(), None).unwrap();
    let game = &s.play.game;
    assert!(game.outcome().is_none());

    let content = [0x22; 32];
    let instance = [0x11; 16];
    let info = glasnost_net::StartInfo::for_game(
        net::BUILD,
        game,
        &s.map_id,
        Default::default(),
        Some(content),
    );
    let match_digest = info.mission_match_digest(instance, content, 77);
    let seed_chain = mission_chain_seed(match_digest);
    let sdigest = campaign::start_info_digest(&info);
    let donor_hash = [0xAB; 32];

    let history = MissionCheckpointHistory {
        match_digest,
        count: 0,
        chain: seed_chain,
        prefix: seed_chain,
        tail: Vec::new(),
        integrity: [0; 32],
    }
    .with_integrity(donor_hash, 10);

    let transfer = Transfer {
        catchup: Catchup {
            ran: 10,
            delay: 2,
            slots: Vec::new(),
        },
        hash: donor_hash,
        save: Vec::new(),
        clock_units: 0,
        mission_history: Some(history),
    };
    let mb = MissionBegin {
        instance,
        interruption_gen: 2,
        prior_abort: false,
    };

    let base_rec = crate::settings::MissionInterruption {
        room_code: "ABCD".into(),
        instance,
        start_info_digest: sdigest,
        slot: 0,
        interruption_gen: 2,
        h: 10,
        checkpoint_count: 0,
        checkpoint_chain: seed_chain,
        surrender_mask: 0,
        surrender_digest: [0; 32],
        state_hash_at_h: None,
        final_report: None,
        veto: false,
    };
    assert!(
        !base_rec.is_valid(),
        "nonterminal non-vetoed MissionInterruption without state_hash_at_h must be invalid"
    );

    let mut c = Client::new();

    // 1. state_hash_at_h == None at donor_ran == rec.h -> veto!
    c.campaign.in_memory_interruption = Some(base_rec.clone());
    let res_none = c.reconcile_mission_transfer(&transfer, game, &info, 0, 0, mb, "ABCD", 0);
    assert!(
        matches!(
            res_none,
            campaign::MissionReconcile::Adopt { veto: Some(_) }
        ),
        "missing state_hash_at_h at donor_ran == rec.h must veto"
    );

    // 2. state_hash_at_h == Some(wrong) -> veto!
    let mut wrong_rec = base_rec.clone();
    wrong_rec.state_hash_at_h = Some([0xCD; 32]);
    assert!(wrong_rec.is_valid());
    c.campaign.in_memory_interruption = Some(wrong_rec);
    let res_wrong = c.reconcile_mission_transfer(&transfer, game, &info, 0, 0, mb, "ABCD", 0);
    assert!(
        matches!(
            res_wrong,
            campaign::MissionReconcile::Adopt { veto: Some(_) }
        ),
        "mismatched state_hash_at_h at donor_ran == rec.h must veto"
    );

    // 3. state_hash_at_h == Some(donor_hash) -> clean adopt (no veto)!
    let mut ok_rec = base_rec;
    ok_rec.state_hash_at_h = Some(donor_hash);
    assert!(ok_rec.is_valid());
    c.campaign.in_memory_interruption = Some(ok_rec);
    let res_ok = c.reconcile_mission_transfer(&transfer, game, &info, 0, 0, mb, "ABCD", 0);
    assert!(
        matches!(res_ok, campaign::MissionReconcile::Adopt { veto: None }),
        "matching state_hash_at_h at donor_ran == rec.h must adopt cleanly"
    );
}

/// `#631` CR1-B P1 #4: With `retry_override` active on a 2-mission campaign,
/// selecting mission 1 in `campaign.ui.selected_mission` makes
/// `selected_campaign_and_mission()` return mission 1 (matching
/// `build_campaign_model()`), rather than pinning to mission 0.
#[test]
fn selected_campaign_and_mission_follows_ui_selection_under_retry_override() {
    let map = crate::game::mod_package::tests::tiny().text();
    let scenario = serde_json::json!({
        "houses": [
            {"id": "crew", "role": "human", "country": "West", "team": 1, "start": 0, "credits": 500},
            {"id": "guard", "role": "ai", "country": "East", "team": 2, "start": 1, "credits": 300}
        ],
        "forces": [
            {"kind": "unit", "type": "Cart", "owner": "crew", "x": 10, "y": 9},
            {"kind": "unit", "type": "Cart", "owner": "guard", "x": 12, "y": 11}
        ],
        "waypoints": [],
        "zones": []
    })
    .to_string();
    let locale = serde_json::json!({
        "story": "Two Mission Story",
        "m0_title": "First Sortie",
        "m0_intel": "Hold the bay.",
        "m1_title": "Second Sortie",
        "m1_intel": "Push inland.",
        "obj_win": "Complete mission"
    })
    .to_string();
    let manifest = serde_json::json!({
        "schema": 1,
        "id": "two-mission-camp",
        "version": "1.0.0",
        "name": "Two Mission Campaign",
        "maps": [
            {"name": "Bay", "file": "bay.map"}
        ],
        "scripts": [
            {
                "file": "mission.lua",
                "api_version": 2,
                "hud": true,
                "events": ["start"],
                "mission": true
            }
        ],
        "campaign": {
            "title": "story",
            "default_locale": "en",
            "locales": [{"id": "en", "file": "en.json"}],
            "missions": [
                {
                    "id": "m0",
                    "mode": "solo",
                    "map": "Bay",
                    "scenario": "s0.json",
                    "title": "m0_title",
                    "intel": "m0_intel",
                    "objectives": [{"id": "win", "text": "obj_win"}]
                },
                {
                    "id": "m1",
                    "mode": "solo",
                    "map": "Bay",
                    "scenario": "s1.json",
                    "title": "m1_title",
                    "intel": "m1_intel",
                    "objectives": [{"id": "win", "text": "obj_win"}]
                }
            ]
        }
    })
    .to_string();
    let bytes = crate::game::mod_package::tests::zip(&[
        ("mod.json", manifest.as_bytes()),
        ("bay.map", map.as_bytes()),
        ("s0.json", scenario.as_bytes()),
        ("s1.json", scenario.as_bytes()),
        ("en.json", locale.as_bytes()),
        ("mission.lua", b"function on_start() end"),
    ]);
    let pkg = Arc::new(ModPackage::parse(&bytes).expect("valid 2-mission campaign ZIP"));
    let set = ModLibrary::single(pkg)
        .resolve()
        .expect("resolve 2-mission campaign")
        .expect("non-empty ModSet");

    let mut c = Client::new();
    // Guest has no local active mod; retry_override carries the accepted package for m0.
    assert!(c.package.is_none());
    c.campaign.retry_override = Some(campaign::RetryOverride {
        package: set,
        owner_id: "two-mission-camp".into(),
        mission_id: "m0".into(),
        mod_options: Default::default(),
    });
    c.campaign.ui.selected_campaign = 0;
    c.campaign.ui.selected_mission = 1;

    let (_, camp, mission) = c
        .selected_campaign_and_mission()
        .expect("selected mission under retry_override");
    assert_eq!(camp.owner_id(), "two-mission-camp");
    assert_eq!(
        mission.id, "m1",
        "selected_campaign_and_mission must follow campaign.ui.selected_mission under retry_override"
    );

    c.campaign.ui.selected_mission = 0;
    let (_, _, mission0) = c
        .selected_campaign_and_mission()
        .expect("mission 0 under retry_override");
    assert_eq!(mission0.id, "m0");
}
