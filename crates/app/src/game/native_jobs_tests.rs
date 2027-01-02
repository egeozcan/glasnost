//! Native loader tests on synthetic data. A blocked source gives the test
//! complete control over when a job can finish, independent of CPU speed.

use super::*;
use crate::game::client::Key;
use glasnost_fmt::csf::{Csf, CsfLabel, CsfString};
use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
use glasnost_sim::targeting::Modifiers;
use glasnost_ui::shell::Screen;
use glasnost_vfs::source::SharedSource;
use glasnost_vfs::{ByteSource, MemSource, ReadFuture, Vfs};
use std::sync::Mutex;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(30);

pub(in crate::game) fn loader() -> (Loader, mpsc::Receiver<Finished>) {
    let (tx, rx) = mpsc::channel();
    (
        Loader::new(move |f| {
            let _ = tx.send(f);
        }),
        rx,
    )
}

struct Pause {
    entered: mpsc::Sender<ThreadId>,
    release: mpsc::Receiver<()>,
}

#[derive(Default, Clone)]
pub(in crate::game) struct Gate(Arc<Mutex<Option<Pause>>>);

impl Gate {
    pub(in crate::game) fn arm(&self) -> (mpsc::Receiver<ThreadId>, mpsc::Sender<()>) {
        let (entered, rx) = mpsc::channel();
        let (tx, release) = mpsc::channel();
        *self.0.lock().unwrap() = Some(Pause { entered, release });
        (rx, tx)
    }
}

struct Source(MemSource, Gate);

impl ByteSource for Source {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, len: usize) -> ReadFuture<'_> {
        let pause = self.1.0.lock().unwrap().take();
        if let Some(p) = pause {
            p.entered.send(thread::current().id()).unwrap();
            p.release.recv_timeout(WAIT).unwrap();
        }
        self.0.read_at(offset, len)
    }
}

/// spec: S-0005, S-0009, S-0015, S-0412, S-0703. Two invented countries,
/// a map with two starts, a string table and a synthetic track.
pub(in crate::game) fn files(gate: &Gate, count: usize) -> Vec<PickedFile> {
    files_with_theme(gate, count, "Tone", 100)
}

fn files_with_theme(gate: &Gate, count: usize, theme: &str, frames: usize) -> Vec<PickedFile> {
    fixture(gate, count, theme, frames, "", "")
}

// spec: S-0004, S-0006, S-0701. A type added by the first map
// changes the index that a player's next registration will receive.
fn files_with_map_unit(count: usize) -> Vec<PickedFile> {
    fixture(
        &Gate::default(),
        count,
        "Tone",
        100,
        "[InfantryTypes]\n0=Scout\n[Scout]\nVoiceMove=Hop\nPrimary=ABCDEFGHIJKLMNOPQRSTUVWXY\n\
         [BuildingTypes]\n1=Plant\n[Plant]\nDock=Ba, Bc\n\
         [Animations]\n1=Gleam\n2=Halo\n\
         [MultiplayerDialogSettings]\nMoneyIncrement=0\nUnitCount=0\nMinUnitCount=1\n\
         [SuperWeaponTypes]\n0=Pulse\n1=Wave\n[Pulse]\nRechargeTime=3\n[Wave]\nSidebarImage=Beacon\n",
        "[InfantryTypes]\n1=Courier\n[Courier]\nVoiceMove=Rush\n",
    )
}

pub(in crate::game) fn fixture(
    gate: &Gate,
    count: usize,
    theme: &str,
    frames: usize,
    base: &str,
    first_map: &str,
) -> Vec<PickedFile> {
    let archive = |path: &str, mut files: Vec<(u32, Vec<u8>)>| {
        files.sort_by_key(|e| e.0);
        let bytes = MixWriter {
            layout: WriteLayout::Plain,
            files,
        }
        .write();
        let source: SharedSource = Arc::new(Source(MemSource(bytes), gate.clone()));
        PickedFile {
            path: path.into(),
            source: Rc::new(source),
        }
    };
    let csf = Csf {
        version: 3,
        language: 0,
        unused: 0,
        labels: vec![CsfLabel {
            name: b"North".to_vec(),
            strings: vec![CsfString {
                units: "North".encode_utf16().collect(),
                extra: None,
            }],
        }],
    }
    .write();
    let mut entries = vec![
        (
            id_hash("rulesmd.ini"),
            format!(
                "[Countries]\n0=East\n1=West\n[East]\nMultiplay=yes\n[West]\nMultiplay=yes\n{base}"
            )
            .into_bytes(),
        ),
        (
            id_hash("temperatmd.ini"),
            b"[General]\nClearTile=0\n".to_vec(),
        ),
        (
            id_hash("thememd.ini"),
            format!("[Themes]\n0={theme}\n[{theme}]\nSound=tone\n").into_bytes(),
        ),
        (
            id_hash("tone.wav"),
            glasnost_fmt::pcm::Pcm::synthetic_tone(8000, 1, frames, 40, 1000, 1).to_wav(),
        ),
    ];
    if base.contains("[Pulse]") {
        use glasnost_fmt::image::IndexedImage;
        use glasnost_fmt::shp::{ShpWriter, WriteFrame};
        let icon = |colour| {
            ShpWriter {
                width: 2,
                height: 2,
                frames: vec![WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(2, 2, vec![colour, 2, 3, 4]).unwrap(),
                    compression: 1,
                }],
            }
            .write()
        };
        entries.push((id_hash("Pulse.shp"), icon(1)));
        entries.push((id_hash("Beacon.shp"), icon(8)));
        entries.push((
            id_hash("artmd.ini"),
            b"[Gleam]\nStartSound=Tick\nStopSound=Tock\n[HALO]\nReport=Up\nStopSound=Down\n"
                .to_vec(),
        ));
    }
    use glasnost_convert::map::synth::{MapText, Record, record_bytes};
    let terrain = record_bytes(&[Record {
        x: 30,
        y: 30,
        tile: 0,
        sub_tile: 0,
        level: 0,
        ice: 0,
    }]);
    for n in 0..count {
        let extra = if n == 0 { first_map } else { "" };
        let map = MapText {
            ini: format!("[Basic]\nName=North {n}\nNewINIFormat=4\n[Map]\nTheater=TEMPERATE\nSize=0,0,40,40\nLocalSize=2,4,36,32\n[Waypoints]\n0=30030\n1=50050\n{extra}"),
            terrain: Some(terrain.clone()),
            ..Default::default()
        }.text();
        entries.push((id_hash(&format!("north{n}.map")), map.into_bytes()));
    }
    vec![
        archive("langmd.mix", vec![(id_hash("ra2md.csf"), csf)]),
        archive("ra2md.mix", entries),
    ]
}

fn start(c: &mut Client) {
    let _ = c.frame();
    c.key(Key::Enter, true);
    c.key(Key::Enter, true);
    assert_eq!(c.shell.screen, Screen::Setup);
    let _ = c.frame();
    c.modifiers(Modifiers {
        force_select: true,
        ..Default::default()
    });
    c.key(Key::Tab, true);
    c.modifiers(Modifiers::default());
    c.key(Key::Space, true);
    assert!(matches!(c.job, Some(Job::Start { .. })));
}

#[test]
fn mount_prepare_and_start_leave_the_client_free_until_delivery() {
    let gate = Gate::default();
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files(&gate, 3));
    for stage in ["mount", "prepare", "start"] {
        let (entered, release) = gate.arm();
        loader.dispatch(&mut c);
        assert_ne!(entered.recv_timeout(WAIT).unwrap(), thread::current().id());
        for t in 0..3 {
            loader.dispatch(&mut c);
            c.resize((900 + t, 700));
            c.focus(t == 2);
            c.update(i64::from(t));
            assert!(!c.frame().0.prims.is_empty());
            assert!(c.busy() && c.job.is_none() && c.session.is_none());
            assert!(rx.try_recv().is_err());
        }
        if stage == "start" {
            c.update(5_000);
            c.pointer_moved(glasnost_ui::geom::Point::new(120, 180));
            c.modifiers(Modifiers {
                force_move: true,
                ..Default::default()
            });
        }
        release.send(()).unwrap();
        let event = rx.recv_timeout(WAIT).unwrap();
        assert!(c.busy(), "only the event loop applies the result");
        loader.finish(&mut c, event);
        match stage {
            "mount" => assert!(matches!(c.job, Some(Job::Prepare(..))), "{}", c.status),
            "prepare" => {
                let i = c.install.as_ref().unwrap_or_else(|| panic!("{}", c.status));
                assert_eq!(i.maps.len(), 3);
                assert_eq!(i.music.as_ref().unwrap().present_count(), 1);
                start(&mut c);
            }
            _ => {
                assert!(!c.busy() && c.vfs.is_some());
                assert!(c.session.is_some(), "{}", c.status);
                assert_eq!(c.shell.screen, Screen::Game);
                // spec: S-0214 claim 35 (e), S-0201 claim 14. After the
                // block ends the stationary pointer needs no new event.
                let s = c.session.as_mut().unwrap();
                assert_eq!(s.clock_ms, 5_000);
                let w = &mut s.play.game.world;
                w.orders_blocked_through = w.tick - 1;
                s.set_test_cursor(504, (8, 8));
                s.update_cursor(&mut c.painter);
                assert!(s.cursor_frame().is_some());
                assert!(s.mods.force_move);
            }
        }
    }
}

#[test]
fn the_loading_player_receives_the_track_on_a_later_frame() {
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files_with_theme(&Gate::default(), 1, "LOADING", 100));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    }
    let mut player = loading_player(c.install.as_ref().unwrap().music.as_ref().unwrap());
    assert!(player.loading_track(8000).is_none());
    let deadline = Instant::now() + WAIT;
    while player.poll(8000).is_none() {
        assert_eq!(player.playing(), Some(0), "the track failed to open");
        assert!(Instant::now() < deadline, "the track did not arrive");
        thread::yield_now();
    }
}

#[test]
fn a_slow_loading_track_does_not_hold_up_the_match_or_the_window() {
    use glasnost_audio::music::Phase;
    let gate = Gate::default();
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files_with_theme(&gate, 1, "LOADING", 100));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    }

    let (entered, release) = gate.arm();
    start(&mut c);
    assert_ne!(entered.recv_timeout(WAIT).unwrap(), thread::current().id());
    loader.dispatch(&mut c);
    c.update(1);
    assert!(!c.frame().0.prims.is_empty());
    let music = c.audio.as_ref().unwrap().music().unwrap();
    assert_eq!(music.phase(), Phase::Loading);
    assert_eq!(music.playing(), Some(0));
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(c.session.is_some(), "{}", c.status);
    release.send(()).unwrap();
    let music = c.audio.as_ref().unwrap().music().unwrap();
    assert_eq!(music.phase(), Phase::Armed);
    assert_eq!(music.playing(), None);
}

#[test]
fn a_native_folder_can_be_opened_and_read_across_jobs() {
    let dir = std::env::temp_dir().join(format!("glasnost-loader-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    // spec: S-0703 claims 8, 10 and 11. Use a MIX member larger than
    // the native playback window, both for the player and the loading job.
    for file in files_with_theme(&Gate::default(), 1, "LOADING", 100_000) {
        let bytes = pollster::block_on(file.source.read_at(0, file.source.len() as usize)).unwrap();
        std::fs::write(dir.join(file.path), bytes).unwrap();
    }
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.begin_job(Job::Folder(dir.join("missing")));
    loader.dispatch(&mut c);
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(!c.busy() && c.status.contains("cannot list"));
    c.begin_job(Job::Folder(dir.clone()));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    }
    assert!(c.install.is_some(), "{}", c.status);
    {
        let files = &c.install.as_ref().unwrap().music.as_ref().unwrap().files;
        let mut loading = LoadingTrack {
            files: files.clone(),
            pending: None,
        };
        assert!(matches!(loading.open(0), Load::Pending));
        let delivered = loading.pending.take().unwrap().recv_timeout(WAIT).unwrap();
        let regular = files.clone().open(0);
        assert!(matches!(regular, Load::Stream(..)), "game track buffered");
        assert!(
            matches!(delivered, Load::Stream(..)),
            "loading track buffered"
        );
    }
    start(&mut c);
    loader.dispatch(&mut c);
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(c.session.is_some(), "{}", c.status);
    drop(c);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_old_completion_cannot_replace_the_new_job() {
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files(&Gate::default(), 1));
    loader.dispatch(&mut c);
    let old = rx.recv_timeout(WAIT).unwrap();
    c.mount(Vec::new());
    loader.dispatch(&mut c);
    loader.finish(&mut c, old);
    assert!(c.busy() && c.job.is_none());
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(!c.busy() && c.install.is_none() && c.job.is_none());
    assert!(c.status.contains("no archives"));
}

#[test]
fn closing_the_window_abandons_a_blocked_read_and_queued_work() {
    let gate = Gate::default();
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files(&gate, 1));
    let (entered, release) = gate.arm();
    loader.dispatch(&mut c);
    entered.recv_timeout(WAIT).unwrap();
    c.mount(Vec::new());
    loader.dispatch(&mut c);
    drop(loader);
    release.send(()).unwrap();
    assert!(matches!(
        rx.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn a_missing_worker_ends_the_window_benchmark() {
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut loader = Loader { tx, active: None };
    let mut c = Client::new();
    let mut bench = crate::game::bench::Bench::new(Default::default(), "native-window");
    bench.before_frame(&mut c);
    assert!(!bench.finished(), "still waiting for the folder");
    c.begin_job(Job::Folder("synthetic".into()));
    loader.dispatch(&mut c);
    bench.before_frame(&mut c);
    assert!(bench.finished());
    assert!(bench.failure().unwrap().contains("could not start"));
}

#[test]
fn a_missing_worker_clears_busy_and_returns_the_mount() {
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut loader = Loader { tx, active: None };
    let mut c = Client::new();
    c.begin_job(Job::Prepare(Vfs::default(), Default::default()));
    loader.dispatch(&mut c);
    assert!(!c.busy() && c.vfs.is_some() && c.job.is_none());
    assert!(c.status.contains("could not start"));
}

#[test]
fn a_failed_rescan_preserves_the_previous_install_and_file_references() {
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files(&Gate::default(), 1));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    }
    c.begin_job(Job::Prepare(Vfs::default(), Default::default()));
    loader.dispatch(&mut c);
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(!c.busy() && c.status.contains("cannot start"));
    let file = c.install.as_ref().unwrap().maps[0].0.file;
    assert!(pollster::block_on(c.vfs.as_ref().unwrap().read(&file)).is_ok());
}

#[test]
fn a_failed_start_returns_the_mount_and_accepts_a_retry() {
    let (mut loader, rx) = loader();
    let mut c = Client::new();
    c.mount(files(&Gate::default(), 1));
    for _ in 0..2 {
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    }
    start(&mut c);
    let Some(Job::Start {
        file: crate::game::session::MapSource::Installed(file),
        ..
    }) = &mut c.job
    else {
        unreachable!()
    };
    file.archive = glasnost_vfs::ArchiveId(u32::MAX);
    loader.dispatch(&mut c);
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert_eq!(c.shell.screen, Screen::Setup);
    assert!(!c.busy() && c.vfs.is_some() && c.session.is_none());
    assert!(c.status.contains("could not be read"), "{}", c.status);
    c.key(Key::Escape, true);
    start(&mut c);
    loader.dispatch(&mut c);
    loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
    assert!(c.session.is_some(), "{}", c.status);
}

/// Compare the previous in-frame runner with the work the frame now does.
/// The same jobs and inputs run both ways. No GPU or installed data.
#[test]
#[ignore = "timing probe"]
fn native_dispatch_cost() {
    let mut expected = None;
    for inline in [true, false] {
        let mut c = Client::new();
        let (mut loader, rx) = loader();
        c.mount(files(&Gate::default(), 300));
        for stage in ["mount", "prepare", "start"] {
            let frame = Instant::now();
            c.update(0);
            std::hint::black_box(c.frame());
            let at = Instant::now();
            let (dispatch, redraw, completion) = if inline {
                let d = pollster::block_on(run_job(c.job.take().unwrap()));
                c.done(d);
                (at.elapsed(), frame.elapsed(), Duration::ZERO)
            } else {
                loader.dispatch(&mut c);
                let dispatch = at.elapsed();
                let redraw = frame.elapsed();
                let event = rx.recv_timeout(WAIT).unwrap();
                let done = Instant::now();
                loader.finish(&mut c, event);
                (dispatch, redraw, done.elapsed())
            };
            eprintln!(
                "{stage}, inline={inline}, dispatch={dispatch:?}, redraw={redraw:?}, completion={completion:?}, total={:?}",
                at.elapsed()
            );
            if stage == "prepare" {
                assert_eq!(c.install.as_ref().unwrap().maps.len(), 300);
                start(&mut c);
            }
        }
        let game = &c.session.as_ref().unwrap().play.game;
        eprintln!("hash={}", game.state_hash());
        assert_eq!(&game.save(), expected.get_or_insert_with(|| game.save()));
    }
}

// spec: S-0005, S-0009, S-0412. The same chosen files must reach
// preparation, the loader thread, the lobby identity and the replay.
#[test]
fn user_rules_reach_the_worker_and_repeated_games_have_the_same_hash() {
    let patch = include_str!("../../../../data/synthetic/user-rules/setup.jsonc");
    let play = |name: Option<&str>| {
        let mut rules = crate::game::RuleFiles::default();
        if let Some(name) = name {
            rules.push(name, patch.to_owned()).unwrap();
        }
        let mut c = Client::with_rules(rules);
        let (mut loader, rx) = loader();
        c.mount(files(&Gate::default(), 1));
        for _ in 0..2 {
            loader.dispatch(&mut c);
            loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
        }
        let install = c.install.as_ref().unwrap();
        if name.is_some() {
            assert_eq!(install.setup.money, 13500);
            assert!(c.status.contains("custom rules"));
        }
        let hash = install.rules_hash.clone();
        start(&mut c);
        loader.dispatch(&mut c);
        loader.finish(&mut c, rx.recv_timeout(WAIT).unwrap());
        let game = &mut c.session.as_mut().unwrap().play.game;
        assert_eq!(game.replay().rules_hash, game.world.rules().hash);
        if name.is_some() {
            assert_eq!(game.world.houses[0].credits, 13500);
            assert!(!glasnost_sim::econ::setup::crates(&game.world));
        }
        for _ in 0..10 {
            game.step();
        }
        let saved = game.save();
        let other = glasnost_ai::game::Game::load(
            &saved,
            game.world.rules_arc(),
            game.world.catalogue.clone().unwrap(),
        )
        .unwrap();
        assert_eq!(other.state_hash(), game.state_hash());
        (hash, game.replay().rules_hash.clone(), game.state_hash())
    };
    let default = play(None);
    let custom = play(Some("local.jsonc"));
    assert_ne!(default.0, custom.0);
    assert_ne!(default.1, custom.1);
    assert_eq!(custom, play(Some("different.jsonc")));
}

#[test]
fn user_rules_keep_voices_after_a_map_registration_and_superweapon_icons() {
    use glasnost_sim::rules::Kind;
    let mut files = crate::game::RuleFiles::default();
    files
        .push(
            "patch.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{
        "infantry":{"Zed":{"$copy":"Scout"}},
        "superweapons":{
            "Echo":{"$copy":"Pulse"},
            "Flash":{"$new":true,"$art":"Wave"},
            "Light":{"$new":true,"$art":"Wave","sidebar_image":"Pulse"}
        }
    }}"#
            .into(),
        )
        .unwrap();
    let mut c = Client::with_rules(files);
    c.mount(files_with_map_unit(1));
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    start(&mut c);
    let job = c.job.take().unwrap();
    c.done(pollster::block_on(run_job(job)));
    let session = c.session.as_ref().unwrap();
    // spec: S-0007 claim 31. Without an explicit image the copy
    // should use its original type's sidebar icon.
    assert!(session.sw_icon(0).is_some());
    assert!(session.sw_icon(1).is_some());
    assert_ne!(session.sw_icon(0), session.sw_icon(1));
    assert_eq!(session.sw_icon(0), session.sw_icon(2));
    assert_eq!(session.sw_icon(1), session.sw_icon(3));
    assert_eq!(session.sw_icon(0), session.sw_icon(4));
    let game = &session.play.game;
    let sounds = c.audio.as_ref().unwrap().names();
    let ids = &game.world.rules().infantry;
    assert_eq!(
        ids.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["Scout", "Courier", "Zed"]
    );
    for (i, voice) in [(0, "Hop"), (1, "Rush"), (2, "Hop")] {
        assert_eq!(
            sounds.of_type(Kind::Infantry, i).unwrap().voice_move,
            [voice]
        );
    }
}

#[test]
fn user_rules_animation_cues_follow_swapped_art_and_keep_gameplay_names() {
    // spec: S-0109 claim 13, S-0701 claim 22. Resolve art keys against
    // the selected pack section, then look up sounds by gameplay name.
    let mut rules = crate::game::RuleFiles::default();
    rules
        .push(
            "swap.jsonc",
            r#"{"schema":1,"mode":"replace","sim":{
        "countries":{"East":{"econ":{"multiplay":true}},"West":{"econ":{"multiplay":true}}},
        "animations":{"Gleam":{"$art":"Halo"},"Halo":{"$art":"Gleam"},"Ring":{"$art":"Halo"}}
    }}"#
            .into(),
        )
        .unwrap();
    let mut c = Client::with_rules(rules);
    c.mount(files_with_map_unit(1));
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    start(&mut c);
    let job = c.job.take().unwrap();
    c.done(pollster::block_on(run_job(job)));
    assert!(c.session.is_some(), "{}", c.status);
    let sounds = c.audio.as_ref().unwrap().names();
    for (name, start, stop) in [
        ("Gleam", "Up", "Down"),
        ("Halo", "Tick", "Tock"),
        ("Ring", "Up", "Down"),
    ] {
        assert_eq!(sounds.anim_report(name), Some(start), "{name}");
        assert_eq!(sounds.anim_stop(name), Some(stop), "{name}");
    }
}

#[test]
fn user_rules_rejected_at_map_load_show_the_reason_on_setup() {
    let mut rules = crate::game::RuleFiles::default();
    rules
        .push(
            "menu.jsonc",
            include_str!("../../../../data/synthetic/user-rules/setup.jsonc").into(),
        )
        .unwrap();
    let mut c = Client::with_rules(rules);
    c.resize((1024, 768));
    c.mount(files(&Gate::default(), 1));
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    start(&mut c);
    // Inject a conflict at the map stage, after a successful preparation.
    let Some(Job::Start { rule_files, .. }) = &mut c.job else {
        unreachable!()
    };
    rule_files
        .push(
            "conflict.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{"vehicles":{"NotHere":{"cost":45}}}}"#.into(),
        )
        .unwrap();
    let job = c.job.take().unwrap();
    c.done(pollster::block_on(run_job(job)));
    assert_eq!(c.shell.screen, Screen::Setup);
    assert!(c.session.is_none());
    assert!(
        c.frame().0.prims.iter().any(|prim| matches!(prim,
            glasnost_ui::draw::Prim::Text { text, .. } if text.contains("NotHere")
        )),
        "{}",
        c.status
    );
}

#[test]
fn user_rules_show_a_map_media_error_before_a_long_file_list() {
    let mut rules = crate::game::RuleFiles::default();
    for i in 0..8 {
        rules
            .push(
                &format!("{i}-{}.jsonc", "a".repeat(80)),
                r#"{"schema":1,"mode":"patch"}"#.into(),
            )
            .unwrap();
    }
    rules
        .push(
            "variant.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{
        "infantry":{"NoIcon":{"$new":true,"$art":"MissingScout"}}
    }}"#
            .into(),
        )
        .unwrap();
    let mut c = Client::with_rules(rules);
    c.resize((640, 480));
    c.mount(files(&Gate::default(), 1));
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    start(&mut c);
    let job = c.job.take().unwrap();
    c.done(pollster::block_on(run_job(job)));
    assert_eq!(c.shell.screen, Screen::Setup);
    assert!(c.session.is_none());
    let display = c.frame().0.texts().join(" ");
    assert!(
        display.contains("NoIcon") && display.contains("MissingScout"),
        "{display}"
    );
}

#[test]
fn user_rules_errors_keep_the_install_closed() {
    for (fields, reason) in [
        (r#""infantry":{"Ghost":{"cost":42}}"#, "Ghost"),
        (r#""general":{"economy":{"max_money":10}}"#, "max_money"),
        (
            r#""general":{"economy":{"money_increment":0}}"#,
            "money_increment",
        ),
        (r#""general":{"lobby_game_speed":7}"#, "lobby_game_speed"),
        (r#""general":{"lobby_game_speed":-1}"#, "lobby_game_speed"),
        (
            r#""general":{"economy":{"unit_count":2000000000}}"#,
            "unit_count",
        ),
        (
            r#""countries":{"East":{"econ":{"multiplay":false}}}"#,
            "two countries",
        ),
    ] {
        let mut rules = crate::game::RuleFiles::default();
        if reason == "max_money" {
            rules
                .push(
                    "private/start.jsonc",
                    r#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":13500}}}}"#
                        .into(),
                )
                .unwrap();
        }
        rules
            .push(
                "input.jsonc",
                format!(r#"{{"schema":1,"mode":"patch","sim":{{{fields}}}}}"#),
            )
            .unwrap();
        let mut c = Client::with_rules(rules);
        c.mount(files(&Gate::default(), 1));
        while let Some(job) = c.job.take() {
            c.done(pollster::block_on(run_job(job)));
        }
        assert!(c.install.is_none() && c.session.is_none());
        assert!(c.status.contains(reason), "{}", c.status);
        assert!(c.status.contains("input.jsonc"), "{}", c.status);
        if reason == "max_money" {
            assert!(
                c.status.contains("start.jsonc") && !c.status.contains("private"),
                "{}",
                c.status
            );
        }
    }
}

// spec: S-0005, S-0009, S-0412. Exercise the headless commands with
// the same synthetic MIX archives as the native worker.
#[test]
fn user_rules_check_and_export_are_local_and_never_overwrite() {
    use crate::game::{RuleFiles, rules_tool};
    let dir = std::env::temp_dir().join(format!("glasnost-export-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for file in files_with_map_unit(2) {
        let bytes = pollster::block_on(file.source.read_at(0, file.source.len() as usize)).unwrap();
        std::fs::write(dir.join(file.path), bytes).unwrap();
    }
    let dir = dir.to_str().unwrap();
    let dest = std::path::Path::new(dir).join("snapshot.jsonc");
    let path = dest.to_str().unwrap();
    // nocite: design #632. Neither headless entry point can supply a
    // listener for a custom action in loose rules.
    let mut custom = RuleFiles::default();
    custom
        .push(
            "radio.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{"general":{"mod_actions":{"actions":[
                {"id":"radio","label":"Radio","kind":"ability","target":"none","effect":"custom"}
            ]}}}}"#
                .into(),
        )
        .unwrap();
    for export in [None, Some(path)] {
        let why = rules_tool::check(dir, &custom, Some("north 0"), export).unwrap_err();
        assert!(why.contains("subscribed to mod_action"), "{why}");
        assert!(!dest.exists());
    }
    // spec: S-0412. An unrelated edit keeps the imported default unit
    // count even when below the slider, and the effective credits step.
    let mut files = RuleFiles::default();
    files
        .push(
            "price.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{"infantry":{"Scout":{"cost":135}}}}"#.into(),
        )
        .unwrap();
    assert!(rules_tool::check(dir, &files, Some("absent"), Some(path)).is_err());
    assert!(!dest.exists());
    let result = rules_tool::check(dir, &files, Some("NORTH 0"), Some(path)).unwrap();
    assert!(result.contains("Rules OK"));
    let bytes = std::fs::read(&dest).unwrap();
    let selected = rules_tool::read(&[path.into()]).unwrap();
    assert!(std::str::from_utf8(&bytes).unwrap().contains("Courier"));
    let tree = glasnost_rules::jsonc::parse(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let economy = tree
        .get("sim")
        .unwrap()
        .get("general")
        .unwrap()
        .get("economy")
        .unwrap();
    for (field, expected) in [
        ("unit_count", 0),
        ("min_unit_count", 1),
        ("money_increment", 1),
    ] {
        assert_eq!(
            glasnost_rules::de::from_node::<i32>(economy.get(field).unwrap()).unwrap(),
            expected
        );
    }
    rules_tool::check(dir, &selected, Some("north 0"), None).unwrap();
    let conflict = rules_tool::check(dir, &selected, Some("north 1"), None).unwrap_err();
    assert!(conflict.contains("Courier"), "{conflict}");
    assert!(rules_tool::check(dir, &selected, Some("north 0"), Some(path)).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    std::fs::remove_dir_all(dir).unwrap();
}
