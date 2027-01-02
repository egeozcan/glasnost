use super::*;
use glasnost_ai::fixture;
use glasnost_sim::{orders::Order, world::HouseId};

fn selected_point(v: &mut Playback) -> Box<Seek> {
    let Some(playback::Jump::Run(seek)) = v.seek.take() else {
        panic!("no checkpoint restored");
    };
    seek
}

fn opening() -> Game {
    let mut setup = fixture::setup(5);
    setup.houses[0].ai = false;
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "map-0123456789abcdef",
        fixture::catalogue(),
        setup,
    )
    .unwrap()
}

fn inputs(g: &Game) -> Inputs {
    Inputs {
        map: MapChoice {
            hash: g.replay().map.clone(),
            label: "Test map".into(),
            starts: 2,
        },
        loose_rules: false,
        loose_ai: false,
        layout: None,
        package: None,
        roster: None,
        origin: Origin::Exact,
    }
}

fn capture(g: &Game, ring: &capture::Ring, kind: Kind) -> MatchFile {
    MatchFile::capture(
        g,
        ring,
        &inputs(g),
        kind,
        View::default(),
        g.world.game_speed,
    )
}

fn decoded(f: &MatchFile) -> MatchFile {
    MatchFile::decode(f.encode(true, false).unwrap().into()).unwrap()
}

#[test]
fn portable_receipt_survives_a_scripted_resave() {
    use glasnost_ai::gameplay::Program;
    let programs = [
        Program::compile(
            "memory.pulses = (memory.pulses or 0) + 1",
            &["start"],
            Some(3),
            false,
        )
        .unwrap(),
        Program::compile("missing()", &[], Some(5), true).unwrap(),
    ];
    let initial = || {
        let mut g = opening();
        g.set_gameplay_scripts(&programs).unwrap();
        g
    };
    let mut g = initial();
    for _ in 0..7 {
        g.step();
    }
    let save = decoded(&capture(&g, &capture::Ring::new(&g), Kind::Save));
    let mut restored = save.restore(&initial()).unwrap();
    assert_ne!(restored.gameplay_activations(), g.gameplay_activations());
    for _ in 0..15 {
        restored.step();
        g.step();
    }
    assert_eq!(g.state_hash(), restored.state_hash());
    let mut later = decoded(&capture(
        &restored,
        &capture::Ring::new(&restored),
        Kind::Save,
    ));
    later.core.formats = Some((1, 1));
    later.core.hash = "0".repeat(64);
    let mut rebuilt = Seek::rebuild(&initial(), &later.core.journal).unwrap();
    while !rebuilt.advance(&later.core.journal).unwrap() {}
    assert_ne!(
        restored.gameplay_activations(),
        rebuilt.game.gameplay_activations()
    );
    assert_eq!(restored.gameplay_faults().count(), 1);
    assert_eq!(restored.state_hash(), rebuilt.game.state_hash());
    assert_eq!(later.core.verify(&rebuilt.game), Origin::Recovered);
}

fn repair_zip(name: &str, count: usize) -> std::sync::Arc<crate::game::mod_package::ModPackage> {
    use crate::game::mod_package::{ModPackage, tests::zip};
    use std::sync::Arc;
    let manifest = format!(r#"{{"schema":1,"name":"{name}","ai":"test.lua"}}"#);
    let names = (0..count).map(|i| format!("extra{i}")).collect::<Vec<_>>();
    let mut entries = vec![
        ("mod.json", manifest.as_bytes()),
        ("test.lua", &b"return 1"[..]),
    ];
    entries.extend(names.iter().map(|s| (s.as_str(), &b"x"[..])));
    Arc::new(ModPackage::parse(&zip(&entries)).unwrap())
}

#[test]
fn mod_repairs_only_retain_a_combined_library_within_budget() {
    use crate::game::mod_package::ModLibrary;
    use std::sync::Arc;
    let g = opening();
    let mut f = capture(&g, &capture::Ring::new(&g), Kind::Save);
    f.core.mods.push(repair_zip("First", 1).info());
    f.zips.push(None);
    let mut d = Dependencies::new(&f, &ModLibrary::default(), None);
    let first = repair_zip("First", 254);
    let second = repair_zip("Second", 254);
    d.accept(&f, first.clone(), false).unwrap();
    d.accept(&f, second.clone(), true).unwrap();
    // Exactly 512 entries fit. Neither an extra nor a replacement that
    // would exceed the joint budget can displace an accepted archive.
    for name in ["First", "Second", "Third"] {
        let err = d.accept(&f, repair_zip(name, 255), true).unwrap_err();
        assert!(err.contains("512"), "{err}");
        assert_eq!(d.extra.len(), 1);
        assert!(Arc::ptr_eq(&d.extra[0].package, &second));
        assert!(
            matches!(&d.rows[0], inputs::Source::Changed {package:p, selected:true, ..} if Arc::ptr_eq(p, &first))
        );
    }
    // Even while switched off, a manually chosen alternative still uses
    // the repair window's memory. Replacing it frees that space.
    d.toggle(&f, 0).unwrap();
    assert!(d.accept(&f, repair_zip("Third", 2), true).is_err());
    d.accept(&f, repair_zip("First", 1), false).unwrap();
    assert!(d.rows[0].exact());
    d.accept(&f, repair_zip("Third", 2), true).unwrap();
}

#[test]
fn retry_a_bundled_zip_after_skipping_an_oversized_alternative() {
    use crate::game::mod_package::{ModLibrary, Work};
    let g = opening();
    let mut file = capture(&g, &capture::Ring::new(&g), Kind::Save);
    let bundled = repair_zip("Second", 254);
    file.core.mods = vec![repair_zip("First", 1).info(), bundled.info()];
    file.zips = vec![None, Some(bundled.archive.clone())];
    let library = ModLibrary::default();
    let mut d = Dependencies::new(&file, &library, None);
    d.accept(&file, repair_zip("First", 255), false).unwrap();
    let result = pollster::block_on(d.prepare(&file, true, None, &mut Work::default()));
    assert!(matches!(result, Err(InputError::Included(1, _))));
    d.skip_included(&file, &library, 1);
    assert!(d.retryable(&file, 1));
    d.toggle(&file, 0).unwrap();
    d.retry_included(&file).unwrap();
    assert!(!d.retryable(&file, 1));
    let result = pollster::block_on(d.prepare(&file, true, None, &mut Work::default())).unwrap();
    assert_eq!(result.mods(), [bundled.info()]);
    assert!(d.has_skipped_picks());
}

#[test]
fn skipped_library_files_leave_room_for_manual_repairs() {
    use crate::game::mod_package::{ModLibrary, Work};
    let g = opening();
    let mut f = capture(&g, &capture::Ring::new(&g), Kind::Save);
    let needed = repair_zip("Required", 2);
    f.core.mods = vec![repair_zip("Old", 0).info(), needed.info()];
    f.zips = vec![None; 2];
    let mut local = ModLibrary::single(repair_zip("Old", 508));
    local.entries[0].enabled = false;
    let mut d = Dependencies::new(&f, &local, None);
    assert!(d.accept(&f, needed.clone(), false).is_err());
    d.toggle(&f, 0).unwrap();
    d.accept(&f, needed.clone(), false).unwrap();
    assert!(d.toggle(&f, 0).is_err());
    assert!(!d.rows[0].alternative().unwrap().1);
    let result = pollster::block_on(d.prepare(&f, true, None, &mut Work::default())).unwrap();
    assert_eq!(result.mods(), [needed.info()]);
    assert!(!local.entries[0].enabled);
}

#[test]
fn missing_references_leave_slots_for_renamed_mods() {
    use crate::game::mod_package::{ModLibrary, Work};
    use glasnost_net::lobby::content::MAX_MODS;
    let g = opening();
    let mut f = capture(&g, &capture::Ring::new(&g), Kind::Replay);
    let mut local = ModLibrary::default();
    for i in 0..MAX_MODS {
        let p = repair_zip(&format!("Original {i}"), 0);
        f.core.mods.push(p.info());
        f.zips.push(None);
        if i + 1 < MAX_MODS {
            local.add(p).unwrap();
        }
    }
    let mut d = Dependencies::new(&f, &local, None);
    let renamed = repair_zip("Renamed", 0);
    d.accept(&f, renamed.clone(), true).unwrap();
    assert!(
        d.accept(
            &f,
            repair_zip(&format!("Original {}", MAX_MODS - 1), 0),
            false
        )
        .is_err()
    );
    assert!(d.accept(&f, repair_zip("Extra", 0), true).is_err());
    let result = pollster::block_on(d.prepare(&f, true, None, &mut Work::default())).unwrap();
    let mods = result.mods();
    assert_eq!(mods.len(), MAX_MODS);
    assert_eq!(mods.last().unwrap(), &renamed.info());
}

#[test]
fn a_renamed_dependency_can_go_before_the_original_overrides() {
    use crate::game::mod_package::{ModLibrary, Work};
    let g = opening();
    let mut f = capture(&g, &capture::Ring::new(&g), Kind::Save);
    let mut local = ModLibrary::default();
    let first = repair_zip("First", 1);
    let patch = repair_zip("Patch", 1);
    let last = repair_zip("Last", 1);
    let renamed = repair_zip("Renamed", 1);
    let second = repair_zip("Second", 1);
    f.core.mods = vec![first.info(), patch.info(), last.info()];
    f.zips = vec![None; 3];
    local.add(patch.clone()).unwrap();
    local.add(repair_zip("Last", 2)).unwrap();
    let mut d = Dependencies::new(&f, &local, None);
    let selected = |d: &Dependencies| {
        pollster::block_on(d.prepare(&f, true, None, &mut Work::default()))
            .unwrap()
            .mods()
    };
    d.toggle(&f, 2).unwrap();
    d.accept(&f, renamed.clone(), true).unwrap();
    assert_eq!(selected(&d), [patch.info(), renamed.info()]);
    assert!(!d.can_place(1));
    d.place(Some(0));
    assert!(!d.exact());
    assert_eq!(selected(&d), [renamed.info(), patch.info()]);
    d.place(None);
    assert_eq!(selected(&d), [patch.info(), renamed.info()]);
    d.place(Some(0));
    d.accept(&f, second.clone(), true).unwrap();
    assert!(!d.can_place(0));
    assert!(d.can_place(2));
    d.place(Some(2));
    assert_eq!(selected(&d), [renamed.info(), patch.info(), second.info()]);
    d.extra.pop();
    assert_eq!(selected(&d), [renamed.info(), patch.info()]);
    d.accept(&f, first.clone(), false).unwrap();
    d.accept(&f, last.clone(), false).unwrap();
    assert!(d.exact());
    assert_eq!(selected(&d), f.core.mods);
}

#[test]
fn save_restores_a_pending_order_and_replays_both_sides_of_the_boundary() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..96 {
        g.step();
        ring.after_tick(&g);
    }
    assert!(g.issue(HouseId(0), Order::Cheer));
    let file = decoded(&capture(&g, &ring, Kind::Save));
    let mut loaded = file.restore(&opening()).unwrap();
    assert_eq!(loaded.save(), g.save());
    let saved = g.replay().ticks;
    ring.restart(&loaded, true);
    for game in [&mut loaded, &mut g] {
        assert!(game.issue(HouseId(0), Order::GameSpeed { speed: 4 }));
        for _ in 0..72 {
            game.step();
        }
    }
    assert_eq!(loaded.save(), g.save());
    let file = decoded(&capture(&loaded, &ring, Kind::Replay));
    let mut start = opening();
    let mut player = Playback::new(file, &mut start).unwrap();
    player.seek_to(&start, player.end()).unwrap();
    let mut seek = selected_point(&mut player);
    assert_eq!(seek.start, saved);
    while !seek.advance(&player.file.core.journal).unwrap() {}
    assert_eq!(seek.game.save(), loaded.save());
    assert_eq!(player.file.core.verify(&seek.game), Origin::Exact);
    player.seek_to(&seek.game, saved).unwrap();
    let mut back = selected_point(&mut player);
    while !back.advance(&player.file.core.journal).unwrap() {}
    assert_eq!(back.game.replay().ticks, saved);
    assert!(back.game.replay().orders.is_empty());
}

// Raw format 228 emitted by the pre-feature replay writer. Independent
// of the current simulation version and client encoder.
const LEGACY: &[u8] = &[
    228, 1, 18, 115, 121, 110, 116, 104, 101, 116, 105, 99, 45, 115, 107, 105, 114, 109, 105, 115,
    104, 13, 105, 110, 115, 116, 97, 108, 108, 32, 109, 97, 112, 32, 50, 5, 6, 2, 5, 65, 108, 112,
    104, 97, 9, 65, 108, 112, 104, 97, 108, 97, 110, 100, 1, 1, 0, 0, 0, 4, 66, 101, 116, 97, 8,
    66, 101, 116, 97, 108, 97, 110, 100, 1, 1, 1, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

fn wrap(manifest: &[u8], tail: &[u8]) -> Bytes {
    let mut out = b"GLASMCH\0".to_vec();
    out.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
    out.extend_from_slice(&Sha256::digest(manifest));
    out.extend_from_slice(manifest);
    out.extend_from_slice(tail);
    out.into()
}

#[test]
fn older_named_fields_and_layout_use_partial_evidence_without_upgrading_trust() {
    // Synthetic v1 draft with a different snapshot encoding. No simulated
    // "old" file is produced by the current serializer.
    let old = br#"{"version":1,"seed":5,"ticks":0,"game":"synthetic-skirmish"}"#;
    let mut f = MatchFile::decode(wrap(include_bytes!("v1.json"), old)).unwrap();
    let mut g = opening();
    assert_eq!(
        f.core.hash,
        Sha256::digest(old)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    assert!(f.snapshot.is_none());
    assert_eq!(g.replay(), &f.core.journal);
    assert_eq!(f.core.verify(&g), Origin::Recovered);
    let at_zero = Playback::new(f.clone(), &mut opening()).unwrap();
    assert_eq!(at_zero.file.core.origin, Origin::Recovered);
    assert_eq!(at_zero.verification(), "Recovered copy");
    let mut copy = inputs(&g);
    copy.origin = Origin::Recovered;
    for _ in 0..96 {
        g.step();
    }
    assert!(g.issue(HouseId(0), Order::Cheer));
    let again = decoded(&MatchFile::capture(
        &g,
        &capture::Ring::new(&g),
        &copy,
        Kind::Save,
        View::default(),
        6,
    ));
    assert_eq!(again.core.verify(&g), Origin::Recovered);
    let loaded = again.restore(&opening()).expect("validated local snapshot");
    assert_eq!(loaded.state_hash(), g.state_hash());
    assert_eq!(again.core.verify(&loaded), Origin::Recovered);
    let mut damaged = again.clone();
    damaged.core.hash = "0".repeat(64);
    assert!(damaged.restore(&opening()).is_none());
    f.core.receipt_v1 = Some([0; 32]);
    assert_eq!(f.core.verify(&opening()), Origin::Unverified);
    f.core.receipt_v1 = None;
    assert_eq!(f.core.verify(&opening()), Origin::Unverified);
    let legacy = MatchFile::decode(Bytes::from_static(LEGACY)).unwrap();
    assert_eq!(legacy.core.journal.map, "install map 2");
    assert_eq!(legacy.core.origin, Origin::Unverified);
    assert_eq!(decoded(&legacy).core.origin, Origin::Unverified);
}

#[test]
fn older_order_names_and_pending_boundary_survive_migration() {
    // Stay independent of today's order serializer and field names.
    let f = MatchFile::decode(wrap(include_bytes!("v1-orders.json"), &[])).unwrap();
    let mut rebuilt = Seek::rebuild(&opening(), &f.core.journal).unwrap();
    while !rebuilt.advance(&f.core.journal).unwrap() {}
    let mut g = opening();
    for _ in 0..96 {
        g.step();
    }
    // spec: S-0201 claims 8 and 17 (speed changes apply on the next step)
    assert!(g.issue(HouseId(0), Order::GameSpeed { speed: 4 }));
    g.step();
    assert!(g.issue(HouseId(0), Order::Cheer));
    assert!(g.issue(HouseId(0), Order::GameSpeed { speed: 3 }));
    assert_eq!(g.replay(), &f.core.journal);
    assert_eq!(rebuilt.game.state_hash(), g.state_hash());
    g.step();
    rebuilt.game.step();
    assert_eq!(rebuilt.game.state_hash(), g.state_hash());
}

#[test]
fn unknown_metadata_alone_warns_before_reexport_without_changing_the_replay() {
    let g = opening();
    let f = capture(&g, &capture::Ring::new(&g), Kind::Replay);
    let mut m = serde_json::json!({"version":2,"min_reader":1,"core":f.core});
    let read = |m: &serde_json::Value| {
        MatchFile::decode(wrap(&serde_json::to_vec(m).unwrap(), &[])).unwrap()
    };
    assert!(read(&m).warnings.is_empty());
    for place in ["", "/core", "/core/view"] {
        let extra = serde_json::json!({"future_name":[true,31,null]});
        m.pointer_mut(place).unwrap()["future"] = extra;
        let found = read(&m);
        assert_eq!(found.core.verify(&g), Origin::Exact);
        assert!(
            found
                .warnings
                .iter()
                .any(|w| w.contains("optional metadata"))
        );
        assert!(decoded(&found).warnings.is_empty());
        m.pointer_mut(place)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("future");
    }
}

#[test]
fn older_reader_discloses_bookmark_limits_and_keeps_the_earliest_positions() {
    let mut g = opening();
    for _ in 0..160 {
        g.step();
    }
    let mut f = capture(&g, &capture::Ring::new(&g), Kind::Replay);
    f.core.bookmarks = (0..129).rev().chain([-2, 1, 200]).collect();
    let copy = decoded(&f);
    assert_eq!(copy.core.verify(&g), Origin::Exact);
    assert_eq!(copy.core.bookmarks, (0..128).collect::<Vec<_>>());
    assert!(copy.warnings.iter().any(|w| w.contains("128 bookmarks")));
    assert!(copy.warnings.iter().any(|w| w.contains("outside")));
    let next = decoded(&copy);
    assert!(next.warnings.is_empty());
    assert_eq!(next.core.bookmarks, copy.core.bookmarks);
}

#[test]
fn independent_snapshots_and_unknown_optional_features_degrade_gracefully() {
    let mut g = opening();
    for _ in 0..96 {
        g.step();
    }
    assert!(g.issue(HouseId(0), Order::Cheer));
    let original = capture(&g, &capture::Ring::new(&g), Kind::Save);
    let mut bytes = original.encode(false, false).unwrap();
    for cut in [0, 7, 8, 12, 44, 54] {
        assert!(MatchFile::decode(Bytes::copy_from_slice(&bytes[..cut])).is_err());
    }
    let end = bytes.len() - 1;
    bytes[end] ^= 0x10;
    for tail in [end, end + 1] {
        let f = MatchFile::decode(Bytes::copy_from_slice(&bytes[..tail])).unwrap();
        assert!(f.snapshot.is_none());
        assert!(!f.warnings.is_empty());
        let mut seek = Seek::rebuild(&opening(), &f.core.journal).unwrap();
        while !seek.advance(&f.core.journal).unwrap() {}
        assert_eq!(f.core.verify(&seek.game), Origin::Exact);
    }
    bytes[44] ^= 0x10;
    assert!(MatchFile::decode(bytes.into()).is_err());
    let mut changed = original.core.clone();
    changed.writer = "Future build".into();
    let mut m = serde_json::json!({
        "version":92, "min_reader":1, "core":changed, "new_option":3,
        "parts":[{"kind":"optional-art", "file":glasnost_net::lobby::content::FileInfo::of(b"art")}]
    });
    let read =
        |m: &serde_json::Value| MatchFile::decode(wrap(&serde_json::to_vec(m).unwrap(), b"art"));
    assert_eq!(read(&m).unwrap().core.verify(&g), Origin::Exact);
    m["required"] = serde_json::json!(["tides-v4"]);
    assert!(read(&m).unwrap_err().contains("tides-v4"));
    m["required"] = serde_json::json!([]);
    m["core"]["journal"]["setup"]["unit_count"] = serde_json::json!(i32::MAX);
    assert!(read(&m).is_err());
}

#[test]
fn repair_in_file_order_without_enabling_or_installing_mods_globally() {
    use crate::game::mod_package::{ModLibrary, ModPackage, Work, tests::zip};
    use std::sync::Arc;
    let package = |name: &str, extra: &[u8]| {
        let m = format!(r#"{{"schema":1,"name":"{name}","ai":"test.lua"}}"#);
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", m.as_bytes()),
                ("test.lua", b"return 1"),
                ("notes", extra),
            ]))
            .unwrap(),
        )
    };
    let a = package("East", b"first");
    let b = package("West", b"second");
    let mut active = ModLibrary::single(a.clone());
    active.add(b.clone()).unwrap();
    let mut local = ModLibrary::single(b.clone());
    local.add(a.clone()).unwrap();
    local.entries[0].enabled = false;
    let g = opening();
    let mut inputs = inputs(&g);
    inputs.package = active.resolve().unwrap();
    let f = MatchFile::capture(
        &g,
        &capture::Ring::new(&g),
        &inputs,
        Kind::Replay,
        View::default(),
        6,
    );
    let included = decoded(&f);
    let references = MatchFile::decode(f.encode(false, false).unwrap().into()).unwrap();
    let empty = ModLibrary::default();
    let using = |d: &Dependencies, f: &MatchFile, trial| {
        pollster::block_on(d.prepare(f, trial, None, &mut Work::default())).map(|i| i.mods())
    };
    for (file, library) in [
        (&included, &empty),
        (&included, &local),
        (&references, &local),
    ] {
        let d = Dependencies::new(file, library, None);
        assert!(d.exact());
        assert_eq!(using(&d, file, false).unwrap(), inputs.mods());
    }
    let in_use = Dependencies::new(&references, &empty, inputs.package.as_deref());
    assert!(in_use.exact());
    assert_eq!(using(&in_use, &references, false).unwrap(), inputs.mods());
    let other = ModLibrary::single(package("East", b"unrelated"))
        .resolve()
        .unwrap();
    let mismatch = Dependencies::new(&references, &empty, other.as_deref());
    assert!(!mismatch.exact());
    assert!(using(&mismatch, &references, true).unwrap().is_empty());
    assert!(!local.entries[0].enabled);
    assert_eq!(local.entries[0].package.name(), "West");
    let mut bad = f.encode(true, false).unwrap();
    *bad.last_mut().unwrap() ^= 1;
    let damaged = MatchFile::decode(bad.into()).unwrap();
    assert!(Dependencies::new(&damaged, &local, None).exact());
    let mut d = Dependencies::new(&damaged, &empty, None);
    assert!(!d.exact());
    assert!(using(&d, &damaged, false).is_err());
    assert!(d.accept(&damaged, package("Wrong", b""), false).is_err());
    d.accept(&damaged, package("West", b"changed"), false)
        .unwrap();
    assert!(!d.exact());
    assert_ne!(using(&d, &damaged, true).unwrap(), inputs.mods());
    d.accept(&damaged, b, false).unwrap();
    assert_eq!(using(&d, &damaged, false).unwrap(), inputs.mods());
}

#[test]
fn whole_game_and_checkpoint_hashes_match_through_the_frozen_final_tick() {
    let mut g = crate::game::play::Play::new(opening(), Some(HouseId(0)));
    for _ in 0..96 {
        g.step();
    }
    g.surrender();
    for _ in 0..800 {
        if g.outcome.is_some() {
            break;
        }
        g.step();
    }
    assert!(g.outcome.is_some());
    let f = decoded(&capture(&g.game, &g.capture, Kind::Replay));
    let mut seek = Seek::rebuild(&opening(), &f.core.journal).unwrap();
    while !seek.advance(&f.core.journal).unwrap() {}
    assert_eq!(f.core.verify(&seek.game), Origin::Exact);
    assert_eq!(seek.game.world.tick + 1, f.core.journal.ticks);
}
#[test]
fn production_in_progress_survives_restore_and_keeps_the_ai_in_sync() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    let producing = |g: &Game| {
        g.world
            .econ
            .lines
            .lines
            .iter()
            .any(|l| l.item.as_ref().is_some_and(|item| item.progress > 0))
    };
    for _ in 0..800 {
        g.step();
        ring.after_tick(&g);
        if producing(&g) {
            break;
        }
    }
    assert!(producing(&g));
    let f = decoded(&capture(&g, &ring, Kind::Save));
    let mut loaded = f.restore(&opening()).unwrap();
    assert!(producing(&loaded));
    assert_eq!(loaded.save(), g.save());
    for _ in 0..160 {
        loaded.step();
        g.step();
    }
    assert_eq!(loaded.save(), g.save());
}

#[test]
fn reconnect_points_require_the_same_orders_through_the_last_checkpoint() {
    fn history(extra: bool) -> Game {
        let mut game = opening();
        for _ in 0..96 {
            game.step();
        }
        assert!(game.issue(HouseId(0), Order::Cheer));
        if extra {
            assert!(game.issue(HouseId(0), Order::Cheer));
        }
        game.step();
        game
    }
    let before = history(false);
    let mut index = capture::Index::default();
    let mut remember = || {
        index.insert(capture::Snapshot::take(&before));
        capture::Interrupted::take(&mut index, &before).unwrap()
    };
    let mut joined = capture::Index::default();
    remember().restore(&mut joined, &opening());
    assert!(joined.points().is_empty(), "older than the checkpoint");
    remember().restore(&mut joined, &history(true));
    assert!(joined.points().is_empty(), "extra order in an earlier tick");
    let mut different = opening();
    for _ in 0..97 {
        different.step();
    }
    assert!(different.issue(HouseId(0), Order::Cheer));
    remember().restore(&mut joined, &different);
    assert!(
        joined.points().is_empty(),
        "same count but a different order tick"
    );
    let mut later = history(false);
    assert!(later.issue(HouseId(0), Order::Cheer));
    later.step();
    joined.insert(capture::Snapshot::take(&later));
    remember().restore(&mut joined, &later);
    assert_eq!(
        joined
            .points()
            .iter()
            .map(|p| p.ticks_run)
            .collect::<Vec<_>>(),
        [97, 98]
    );
    assert!(index.points().is_empty());
}

#[test]
fn a_long_journal_seeks_across_a_reload_with_room_for_only_a_few_points() {
    // Scale the byte budget to our small synthetic battlefield. Keep the
    // real checkpoints, journalling, disk format, restore and seek code.
    let mut g = opening();
    let budget = g.checkpoint().len() * 11 / 2;
    let mut ring = capture::Ring::new(&g);
    let mut reference = Vec::new();
    for tick in 1..=600 {
        if (101..=600).contains(&tick) {
            for _ in 0..100 {
                assert!(g.issue(HouseId(0), Order::Cheer));
            }
        }
        g.step();
        g.world.effects.clear();
        if tick % 20 == 0 && tick < 600 {
            ring.index.insert(capture::Snapshot::take(&g));
            ring.index.trim(budget);
        }
        if matches!(tick, 173 | 342 | 599 | 600) {
            reference.push((tick, g.state_hash()));
        }
    }
    let file = decoded(&capture(&g, &ring, Kind::Replay));
    let points = file.index.points();
    let ticks = std::iter::once(0)
        .chain(points.iter().map(|p| p.ticks_run))
        .chain([600])
        .collect::<Vec<_>>();
    let gap = ticks.windows(2).map(|p| p[1] - p[0]).max().unwrap();
    assert!((4..=6).contains(&points.len()), "{ticks:?}");
    assert!(points.iter().map(|p| p.bytes.len()).sum::<usize>() <= budget);
    assert!(gap <= 220, "{ticks:?}");
    assert_eq!(file.core.journal.orders.len(), 50_000);
    let mut current = opening();
    let mut viewer = Playback::new(file, &mut current).unwrap();
    for (target, hash) in reference.into_iter().rev() {
        viewer.seek_to(&current, target).unwrap();
        let mut seek = selected_point(&mut viewer);
        assert!(target - seek.start <= gap);
        while !seek.advance(&viewer.file.core.journal).unwrap() {}
        assert_eq!(seek.game.state_hash(), hash);
        current = seek.game;
    }
}

#[test]
fn tight_manifest_limits_drop_only_optional_seek_points() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..96 {
        g.step();
        if matches!(g.replay().ticks, 30 | 60) {
            ring.index.insert(capture::Snapshot::take(&g));
        }
    }
    assert!(g.issue(HouseId(0), Order::Cheer));
    let header_len = |data: &[u8]| u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    for kind in [Kind::Replay, Kind::Save] {
        let file = capture(&g, &ring, kind);
        let all = header_len(&file.encode(false, false).unwrap());
        let essential = capture(&g, &capture::Ring::new(&g), kind);
        let minimum = header_len(&essential.encode(false, false).unwrap());
        assert!(all > minimum);
        for (limit, points) in [(all, 2), (all - 1, 1), (minimum, 0)] {
            let bytes = file
                .encode_with_manifest_limit(false, false, limit)
                .unwrap();
            assert!(header_len(&bytes) <= limit);
            let f = MatchFile::decode(bytes.into()).unwrap();
            assert_eq!(f.index.points().len(), points);
            assert_eq!(f.core.journal, *g.replay());
            if kind == Kind::Save {
                assert_eq!(f.restore(&opening()).unwrap().state_hash(), g.state_hash());
            }
        }
        let error = file
            .encode_with_manifest_limit(false, false, minimum - 1)
            .unwrap_err();
        assert!(error.contains("history"), "{error}");
    }
}

#[test]
fn failed_later_checkpoint_can_fall_back_to_the_current_frame() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..420 {
        g.step();
        if g.replay().ticks == 300 {
            let mut point = capture::Snapshot::take(&g);
            point.bytes = Bytes::from_static(b"obsolete");
            ring.index.insert(point);
        }
    }
    let file = decoded(&capture(&g, &ring, Kind::Replay));
    let mut current = opening();
    let mut v = Playback::new(file, &mut current).unwrap();
    for _ in 0..230 {
        current.step();
    }
    v.seek_to(&current, 410).unwrap();
    assert!(v.file.index.points().is_empty());
    v.restore_point(&current).unwrap();
    let mut seek = selected_point(&mut v);
    assert_eq!(seek.start, 230);
    while !seek.advance(&v.file.core.journal).unwrap() {}
    assert_eq!(current.replay().ticks, 230);
    for _ in 230..410 {
        current.step();
    }
    assert_eq!(seek.game.state_hash(), current.state_hash());
}

#[test]
fn bad_frame_falls_back_to_an_earlier_point_and_seeks_are_cancellable() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..420 {
        g.step();
        if matches!(g.replay().ticks, 80 | 240 | 270 | 300) {
            let mut point = capture::Snapshot::take(&g);
            if point.ticks_run >= 240 {
                // Checksummed bytes with an incompatible internal layout.
                point.bytes = Bytes::from_static(b"obsolete");
            }
            ring.index.insert(point);
        }
    }
    let file = decoded(&capture(&g, &ring, Kind::Replay));
    let mut start = opening();
    let before = start.state_hash();
    let mut v = Playback::new(file, &mut start).unwrap();
    v.seek_to(&start, 410).unwrap();
    // Three bad frames each cost one attempt. Retargeting can still
    // interrupt the search, and later jumps never try bad frames again.
    assert_eq!(v.file.index.points().len(), 3);
    v.seek_to(&start, 0).unwrap();
    assert!(v.seek.is_none());
    v.seek_to(&start, 410).unwrap();
    assert_eq!(v.file.index.points().len(), 2);
    v.restore_point(&start).unwrap();
    assert_eq!(v.file.index.points().len(), 1);
    v.restore_point(&start).unwrap();
    let mut s = selected_point(&mut v);
    assert_eq!(s.start, 80);
    assert!(v.message.contains("unreadable"));
    assert!(!s.advance(&v.file.core.journal).unwrap());
    assert!(s.game.replay().ticks <= 80 + 128);
    v.seek_to(&start, 25).unwrap();
    assert_eq!(v.seek.as_ref().unwrap().progress().1, 25);
    v.seek_to(&start, 0).unwrap();
    assert!(v.seek.is_none());
    assert_eq!(start.state_hash(), before);
    v.seek_to(&start, v.end()).unwrap();
    let mut s = selected_point(&mut v);
    assert_eq!(s.start, 80);
    while !s.advance(&v.file.core.journal).unwrap() {}
    assert_eq!(g.save(), s.game.save());
}

#[test]
fn unreadable_seek_layout_never_inherits_a_valid_snapshot_layout() {
    let mut g = opening();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..96 {
        g.step();
        if matches!(g.replay().ticks, 30 | 60) {
            ring.index.insert(capture::Snapshot::take(&g));
        }
    }
    let bytes = capture(&g, &ring, Kind::Save).encode(false, false).unwrap();
    let end = 44 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let mut m: serde_json::Value = serde_json::from_slice(&bytes[44..end]).unwrap();
    let read = |m: &serde_json::Value| {
        MatchFile::decode(wrap(&serde_json::to_vec(m).unwrap(), &bytes[end..])).unwrap()
    };
    // Omitted on ordinary v2 saves. The points use the snapshot layout.
    assert_eq!(read(&m).index.points().len(), 2);
    for layout in [serde_json::json!({"next": 1}), serde_json::json!([1, 1])] {
        m["core"]["checkpoint_formats"] = layout;
        let f = read(&m);
        assert!(f.index.points().is_empty());
        assert_eq!(
            f.warnings
                .iter()
                .filter(|s| s.contains("seek point"))
                .count(),
            1
        );
        assert_eq!(f.restore(&opening()).unwrap().state_hash(), g.state_hash());
        let mut start = opening();
        let mut v = Playback::new(f, &mut start).unwrap();
        v.seek_to(&start, v.end()).unwrap();
        let mut s = selected_point(&mut v);
        assert_eq!(s.start, 0);
        while !s.advance(&v.file.core.journal).unwrap() {}
        assert_eq!(s.game.state_hash(), g.state_hash());
    }
    // A re-export can have a legacy snapshot layout and current seek points.
    m["core"]["formats"] = serde_json::json!([1, 1]);
    m["core"]["checkpoint_formats"] = serde_json::json!(LAYOUT);
    let f = read(&m);
    assert!(f.snapshot.is_none());
    assert_eq!(f.index.points().len(), 2);
}

#[test]
fn unreadable_optional_view_does_not_discard_required_data_or_good_bookmarks() {
    let mut g = opening();
    for _ in 0..24 {
        g.step();
    }
    let f = capture(&g, &capture::Ring::new(&g), Kind::Save);
    let mut m = serde_json::json!({"version":3, "min_reader":2, "core":f.core});
    m["core"]["view"] = serde_json::json!({"centre":{"longitude":1}});
    m["core"]["bookmarks"] = serde_json::json!([22, 21, -1, 21, 100]);
    let read =
        |m: &serde_json::Value| MatchFile::decode(wrap(&serde_json::to_vec(m).unwrap(), &[]));
    let f = read(&m).unwrap();
    assert_eq!(f.core.view.centre, None);
    assert_eq!(f.core.bookmarks, vec![21, 22]);
    assert!(f.warnings.iter().any(|w| w.contains("view")));
    assert_eq!(f.core.verify(&g), Origin::Exact);
    m["core"]["bookmarks"] = serde_json::json!({"chapters": []});
    m["core"]["formats"] = serde_json::json!("future");
    let f = read(&m).unwrap();
    assert!(f.core.bookmarks.is_empty());
    assert!(!f.core.current_layout());
    m["core"]["origin"] = serde_json::json!("unknown");
    assert!(read(&m).is_err());
    m["min_reader"] = serde_json::json!(4);
    assert!(read(&m).unwrap_err().contains("reader 4"));
}

#[test]
fn prepare_enforces_target_game_compatibility() {
    use crate::game::mod_package::{ModLibrary, ModPackage, Work, tests::zip};
    use glasnost_mapgen::Pack;

    let free_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Free Only","target_game":"free","ai":"bot.lua"}"#,
        ),
        ("bot.lua", b"memory.n = 1"),
    ]);
    let pkg = ModPackage::parse(&free_zip).unwrap();
    let g = opening();
    let mut file = capture(&g, &capture::Ring::new(&g), Kind::Save);
    file.core.mods = vec![pkg.info()];
    file.zips = vec![Some(pkg.archive.clone())];
    let deps = Dependencies::new(&file, &ModLibrary::default(), None);

    assert!(
        pollster::block_on(deps.prepare(&file, false, Some(Pack::Free), &mut Work::default()))
            .is_ok()
    );
    let err =
        pollster::block_on(deps.prepare(&file, false, Some(Pack::Yuri), &mut Work::default()))
            .err()
            .expect("mismatched pack must be rejected");
    assert!(
        matches!(err, InputError::Other(ref why) if why.contains("Free Only targets Free Pack, not Yuri's Revenge")),
        "{err:?}"
    );
}

fn option_set() -> std::sync::Arc<ModSet> {
    use crate::game::mod_package::{ModLibrary, ModPackage, tests::zip};
    let bytes = zip(&[(
        "mod.json",
        br#"{"schema":1,"name":"Waves","id":"waves","options":[
        {"key":"count","label":"Count","type":"int","min":-2,"max":6,"step":2,"default":0}
    ]}"#,
    )]);
    ModLibrary::single(std::sync::Arc::new(ModPackage::parse(&bytes).unwrap()))
        .resolve()
        .unwrap()
        .unwrap()
}

#[test]
fn option_only_save_replay_and_checkpoint_require_the_same_values() {
    use glasnost_sim::mod_options::Value;
    let mods = option_set();
    let mut values = mods.option_defaults();
    values.set("waves", "count", Value::Int(-2)).unwrap();
    let start = || {
        let mut g = opening();
        g.set_mod_options(values.clone()).unwrap();
        g
    };
    let mut g = start();
    let mut ring = capture::Ring::new(&g);
    for _ in 0..12 {
        g.step();
    }
    ring.index.insert(capture::Snapshot::take(&g));
    for _ in 0..12 {
        g.step();
    }
    let mut deps = inputs(&g);
    deps.package = Some(mods.clone());
    let file = decoded(&MatchFile::capture(
        &g,
        &ring,
        &deps,
        Kind::Save,
        View::default(),
        g.world.game_speed,
    ));
    let raw = MatchFile::decode(g.replay().to_bytes().into()).unwrap();
    assert_eq!(raw.core.journal, file.core.journal);
    assert_eq!(file.restore(&start()).unwrap().save(), g.save());
    let mut wrong = opening();
    wrong.set_mod_options(mods.option_defaults()).unwrap();
    assert!(file.restore(&wrong).is_none());
    assert!(Seek::rebuild(&wrong, &file.core.journal).is_err());
    assert!(Playback::new(file.clone(), &mut wrong).is_err());
    let mut fresh = start();
    let mut player = Playback::new(file, &mut fresh).unwrap();
    player.seek_to(&fresh, player.end()).unwrap();
    let mut seek = selected_point(&mut player);
    assert_eq!(seek.start, 12);
    while !seek.advance(&player.file.core.journal).unwrap() {}
    assert_eq!(seek.game.save(), g.save());
    assert_eq!(player.file.core.verify(&seek.game), Origin::Exact);
    let mut damaged = player.file;
    damaged.core.formats = Some((1, 1));
    damaged.core.journal.mod_options = mods.option_defaults();
    assert_eq!(damaged.core.verify(&g), Origin::Unverified);
    assert!(damaged.core.check_start(&fresh).is_err());
}

#[test]
fn required_options_survive_optional_metadata_recovery_without_lossy_json() {
    let mut g = opening();
    g.set_mod_options(option_set().option_defaults()).unwrap();
    let file = capture(&g, &capture::Ring::new(&g), Kind::Replay);
    let bytes = file.encode(false, false).unwrap();
    let mut m: serde_json::Value = serde_json::from_slice(&bytes[44..]).unwrap();
    assert_eq!(
        m["required"],
        serde_json::json!(["journal-v1", "mod-options-v1"])
    );
    m["core"]["view"] = serde_json::json!("unsupported");
    let read = |s: &str| MatchFile::decode(wrap(s.as_bytes(), &[]));
    let good = m.to_string();
    assert_eq!(read(&good).unwrap().core.journal, *g.replay());
    for (field, replacement) in [
        (r#""key":"count""#, r#""key":"other","key":"count""#),
        (r#""Int":0"#, r#""Int":1,"Int":0"#),
        (r#""mod_options":"#, r#""mod_options":[],"mod_options":"#),
        (r#""journal":"#, r#""journal":{},"journal":"#),
        (r#""mod_id":"waves""#, r#""extra":1,"mod_id":"waves""#),
    ] {
        let changed = good.replacen(field, replacement, 1);
        assert_ne!(good, changed);
        assert!(read(&changed).is_err(), "{field}");
    }
    m["required"] = serde_json::json!(["journal-v1"]);
    assert!(read(&m.to_string()).is_err());
    m["required"] = serde_json::json!(["journal-v1", "mod-options-v1"]);
    m["core"]["journal"]["mod_options"] = serde_json::json!([]);
    assert!(read(&m.to_string()).is_err());
}

#[test]
fn shared_and_private_option_sources_are_pinned_in_saved_rooms() {
    use crate::game::mod_package::Work;
    let mods = option_set();
    let values = mods.option_defaults();
    let empty = ModOptions::default();
    let private = Some(OptionSource::LocalRulesOnly);
    let shared = Some(OptionSource::Shared);
    // The installed row can even have the same bytes and public name.
    let layout = std::sync::Arc::new(
        crate::game::mod_package::shared_layout(
            crate::game::mod_package::tests::tiny().text().into_bytes(),
        )
        .unwrap(),
    );
    for (source, options, generated) in [
        (private, &empty, false),
        (shared, &values, false),
        (shared, &values, true),
    ] {
        assert!(validate_options(Some(&mods), options, source, true).is_ok());
        assert!(validate_options(Some(&mods), options, None, true).is_err());
        assert!(validate_options(None, options, source, true).is_err());
        assert_eq!(
            validate_options(Some(&mods), options, source, false).is_ok(),
            source == shared
        );
        let mut setup = fixture::setup(5);
        setup.skirmish.network = true;
        setup.houses[0].ai = false;
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            &layout.hash,
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        g.set_mod_options(options.clone()).unwrap();
        let ring = capture::Ring::new(&g);
        let mut lobby = Setup::new(&crate::game::install::setup_rules(
            &fixture::ruleset(),
            &fixture::rules(),
        ));
        lobby.resolve_colours(5);
        lobby.fixes = ring.layers.play_fixes;
        lobby.mod_options = options.clone();
        lobby.option_layout_selected = generated;
        let mut deps = inputs(&g);
        deps.map.label = layout.entry.label.clone();
        deps.map.starts = layout.entry.starts;
        deps.layout = generated.then(|| layout.clone());
        deps.package = Some(mods.clone());
        deps.roster = Some(Roster {
            setup: lobby,
            names: vec!["A".into(), "B".into()],
            shared_scripts: false,
            option_source: source,
        });
        let file = decoded(&MatchFile::capture(
            &g,
            &ring,
            &deps,
            Kind::Save,
            View::default(),
            g.world.game_speed,
        ));
        let mut work = Work::default();
        let (mut offer, saved) =
            pollster::block_on(SavedRoom::host(file.clone(), &mut work)).unwrap();
        assert_eq!(offer.resume.as_ref().unwrap().option_source, source);
        assert_eq!(offer.layout.is_some(), generated);
        assert!(offer.layout_binding.is_none());
        if generated {
            // The stripped network file alone must not open from disk via an alias.
            assert!(MatchFile::decode(saved.bytes.clone()).is_err());
        }
        let receive = |offer: &glasnost_net::lobby::content::Offer, work: &mut Work| {
            pollster::block_on(SavedRoom::receive(saved.bytes.clone(), offer, work))
        };
        let received = receive(&offer, &mut work).unwrap();
        assert_eq!(received.file.core.roster, deps.roster);
        assert_eq!(received.file.restore(&g).unwrap().save(), g.save());
        offer.resume.as_mut().unwrap().option_source = None;
        assert!(receive(&offer, &mut work).is_err());
        let mut header = serde_json::json!({
            "version":2, "min_reader":1, "required":["journal-v1","mod-options-v1"],
            "core":file.core,
        });
        header["core"]["roster"]
            .as_object_mut()
            .unwrap()
            .remove("option_source");
        assert!(MatchFile::decode(wrap(&serde_json::to_vec(&header).unwrap(), &[])).is_err());
        let mut malformed = file.clone();
        malformed
            .core
            .roster
            .as_mut()
            .unwrap()
            .setup
            .option_layout_selected = !generated;
        assert!(malformed.encode(false, false).is_err());
        let mut malformed = file;
        if source == shared {
            malformed.core.journal.mod_options = empty.clone();
        } else {
            malformed.core.roster.as_mut().unwrap().shared_scripts = true;
        }
        assert!(malformed.encode(false, false).is_err());
    }
    assert!(validate_options(Some(&mods), &empty, shared, true).is_err());
    assert!(validate_options(Some(&mods), &values, private, true).is_err());
}

#[test]
fn legacy_room_json_omits_option_fields_and_rejects_an_invalid_source() {
    let roster = Roster {
        setup: Setup::new(&crate::game::install::setup_rules(
            &fixture::ruleset(),
            &fixture::rules(),
        )),
        names: vec!["A".into(), "B".into()],
        shared_scripts: false,
        option_source: None,
    };
    let bytes = serde_json::to_string(&roster).unwrap();
    assert!(!bytes.contains("option"));
    assert_eq!(serde_json::from_str::<Roster>(&bytes).unwrap(), roster);
    let mut invalid = serde_json::to_value(&roster).unwrap();
    invalid["option_source"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<Roster>(invalid).is_err());
}

fn mission_fixture_parts(
    mod_options: ModOptions,
) -> (
    Game,
    glasnost_sim::mission::MissionKey,
    glasnost_sim::mission::MissionOpening,
    glasnost_ai::gameplay::Program,
    ModInfo,
) {
    use glasnost_ai::gameplay::{Program as GameplayProgram, ProgramOptions};
    use glasnost_map::CellXY;
    use glasnost_net::lobby::content::{FileInfo, ModInfo, Scripts};
    use glasnost_sim::econ::setup::{HouseValues, Player, Settings, skirmish};
    use glasnost_sim::mission::{
        MissionForce, MissionForceKind, MissionForceOwner, MissionHouse, MissionHouseRole,
        MissionKey, MissionOpening, MissionRuntimeMeta, shared_inputs_digest,
    };

    let owner_zip = FileInfo::of(b"synthetic-campaign-owner-zip");
    let owner_info = ModInfo {
        name: "Story Campaign".into(),
        zip: owner_zip,
        scripts: Scripts {
            ai: false,
            gameplay: 1,
            generators: false,
        },
    };
    let key = MissionKey {
        owner_id: "story".into(),
        owner_version: "1.0.0".into(),
        owner_zip_sha256: owner_zip.digest,
        mission_id: "bay".into(),
        map_name: "Harbor".into(),
        map_sha256: [0x5A; 32],
        shared_inputs_digest: shared_inputs_digest(&[owner_zip.digest]),
    };
    let opening = MissionOpening {
        houses: vec![
            MissionHouse {
                id: "crew".into(),
                role: MissionHouseRole::Human,
                country: "Alphaland".into(),
                team: 1,
                start: 0,
                credits: 500,
            },
            MissionHouse {
                id: "guard".into(),
                role: MissionHouseRole::Ai,
                country: "Betaland".into(),
                team: 2,
                start: 1,
                credits: 300,
            },
        ],
        forces: vec![
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(0),
                cell: CellXY::new(fixture::SIZE - 4, fixture::SIZE),
                facing: 0,
            },
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(1),
                cell: CellXY::new(fixture::SIZE + 4, fixture::SIZE),
                facing: 0,
            },
        ],
        waypoints: Vec::new(),
        zones: Vec::new(),
    };
    let meta = MissionRuntimeMeta::from_opening(
        key.clone(),
        &opening,
        vec!["rescue".into()],
        vec!["intro".into()],
    )
    .unwrap();
    let controller = GameplayProgram::compile_with(
        "memory.n = (memory.n or 0) + 1",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: Some(2),
            hud: true,
            ..ProgramOptions::default()
        },
    )
    .unwrap()
    .bind_mission(&meta)
    .unwrap();
    let rules = fixture::rules();
    let players = [
        Player {
            name: "crew".into(),
            country: "Alphaland".into(),
            start: Some(0),
            ai: false,
            values: HouseValues {
                team: Some(1),
                colour: Some(0),
                ..Default::default()
            },
        },
        Player {
            name: "guard".into(),
            country: "Betaland".into(),
            start: Some(1),
            ai: true,
            values: HouseValues {
                team: Some(2),
                colour: Some(1),
                ..Default::default()
            },
        },
    ];
    let mut setup = skirmish(
        &rules,
        &players,
        Settings {
            credits: Some(0),
            short_game: Some(false),
            crates: Some(false),
            ..Default::default()
        },
        0,
        7,
    );
    setup.bases = false;
    let game = Game::new_mission(
        rules,
        &fixture::map(),
        "map-0123456789abcdef",
        fixture::catalogue(),
        setup,
        key.clone(),
        &opening,
        mod_options,
        None,
        &[],
        &controller,
    )
    .unwrap();
    (game, key, opening, controller, owner_info)
}

fn mission_match_file(
    g: &Game,
    ring: &capture::Ring,
    owner_info: ModInfo,
    kind: Kind,
) -> MatchFile {
    let mut file = MatchFile::capture(
        g,
        ring,
        &inputs(g),
        kind,
        View::default(),
        g.world.game_speed,
    );
    file.core.mods = vec![owner_info];
    file.zips = vec![None];
    file
}

#[test]
fn disputed_origin_is_monotonic_and_rejected_on_saves_and_non_campaigns() {
    assert!(Origin::Exact < Origin::Recovered);
    assert!(Origin::Recovered < Origin::Unverified);
    assert!(Origin::Unverified < Origin::Disputed);
    assert!(Origin::Exact.is_loadable());
    assert!(Origin::Recovered.is_loadable());
    assert!(!Origin::Unverified.is_loadable());
    assert!(!Origin::Disputed.is_loadable());
    assert!(Origin::Disputed.is_disputed());
    assert!(!Origin::Unverified.is_disputed());

    let (mut g, _key, _opening, _ctrl, owner_info) = mission_fixture_parts(ModOptions::default());
    let (mut start_g, _, _, _, _) = mission_fixture_parts(ModOptions::default());
    let mut ring = capture::Ring::new(&g);
    for _ in 0..5 {
        g.step();
    }
    ring.after_tick(&g);

    // Zero-prefix mission pathing bundle materializes a full save (not GMCP).
    let bundle = capture::Ring::new(&start_g)
        .bundle(&start_g, false, capture::Look::default())
        .expect("mission bundle");
    assert!(!bundle.snapshot.starts_with(b"GMCP"));

    let mut disputed = MatchFile::capture_disputed_replay(
        &g,
        &ring,
        &inputs(&g),
        View::default(),
        g.world.game_speed,
    )
    .unwrap();
    disputed.core.mods = vec![owner_info.clone()];
    disputed.zips = vec![None];
    assert_eq!(disputed.core.kind, Kind::Replay);
    assert_eq!(disputed.core.origin, Origin::Disputed);
    assert!(disputed.snapshot.is_none());
    assert!(disputed.restore(&start_g).is_none());

    // Round-trip framed encoding keeps Origin::Disputed.
    let encoded = disputed.encode(false, false).unwrap();
    let rt = MatchFile::decode(encoded.into()).unwrap();
    assert_eq!(rt.core.origin, Origin::Disputed);
    assert!(!rt.core.raw_source);

    // Core::verify never upgrades Disputed to Exact/Recovered nor downgrades to Unverified.
    assert_eq!(rt.core.verify(&g), Origin::Disputed);
    assert_eq!(rt.core.verify(&start_g), Origin::Disputed);
    let mut older_layout = rt.clone();
    older_layout.core.formats = Some((1, 1));
    older_layout.core.hash = "0".repeat(64);
    assert_eq!(older_layout.core.verify(&g), Origin::Disputed);

    // MatchFile::read_with_layout with stripped hash + receipt_v1 preserves Origin::Disputed.
    let mut stripped = rt.clone();
    stripped.core.hash.clear();
    stripped.core.receipt_v1 = None;
    let stripped_bytes = stripped.encode(false, false).unwrap();
    let stripped_rt = MatchFile::decode(stripped_bytes.into()).unwrap();
    assert_eq!(stripped_rt.core.origin, Origin::Disputed);

    // Playback::failed preserves Origin::Disputed (never downgrades to Unverified).
    let mut player = Playback::new(rt.clone(), &mut start_g).unwrap();
    assert_eq!(player.verification(), "Disputed (read-only)");
    player.failed("simulated failure".into());
    assert_eq!(player.file.core.origin, Origin::Disputed);

    // Reject Origin::Disputed on Kind::Save (even for a campaign mission).
    let mut bad_save = mission_match_file(&g, &ring, owner_info, Kind::Save);
    bad_save.core.origin = Origin::Disputed;
    assert!(bad_save.encode(false, false).is_err());
    let bad_save_header = serde_json::json!({
        "version": 2,
        "min_reader": 1,
        "required": ["journal-v1", CAMPAIGN_FEATURE],
        "core": bad_save.core,
    });
    assert!(MatchFile::decode(wrap(&serde_json::to_vec(&bad_save_header).unwrap(), &[])).is_err());

    // Reject Origin::Disputed on non-campaign Kind::Replay and Kind::Save.
    let plain = opening();
    for kind in [Kind::Replay, Kind::Save] {
        let mut non_campaign = capture(&plain, &capture::Ring::new(&plain), kind);
        non_campaign.core.origin = Origin::Disputed;
        assert!(non_campaign.encode(false, false).is_err());
        let header = serde_json::json!({
            "version": 2,
            "min_reader": 1,
            "required": ["journal-v1"],
            "core": non_campaign.core,
        });
        assert!(MatchFile::decode(wrap(&serde_json::to_vec(&header).unwrap(), &[])).is_err());
    }
}

#[test]
fn campaign_feature_count_and_raw_source_marker_are_strictly_enforced() {
    let mods = option_set();
    let opts = mods.option_defaults();
    let (g_plain, _, _, _, owner_plain) = mission_fixture_parts(ModOptions::default());
    let (g_opts, _, _, _, owner_opts) = mission_fixture_parts(opts);

    // 1. Exact "campaign-v1" feature count (without and with "mod-options-v1").
    let f_plain = mission_match_file(
        &g_plain,
        &capture::Ring::new(&g_plain),
        owner_plain,
        Kind::Replay,
    );
    let bytes_plain = f_plain.encode(false, false).unwrap();
    let mut m_plain: serde_json::Value = serde_json::from_slice(&bytes_plain[44..]).unwrap();
    assert_eq!(
        m_plain["required"],
        serde_json::json!(["journal-v1", CAMPAIGN_FEATURE])
    );

    // Missing campaign-v1 on a campaign file -> rejected.
    m_plain["required"] = serde_json::json!(["journal-v1"]);
    assert!(MatchFile::decode(wrap(&serde_json::to_vec(&m_plain).unwrap(), &[])).is_err());

    // Duplicate campaign-v1 -> rejected.
    m_plain["required"] = serde_json::json!(["journal-v1", CAMPAIGN_FEATURE, CAMPAIGN_FEATURE]);
    assert!(MatchFile::decode(wrap(&serde_json::to_vec(&m_plain).unwrap(), &[])).is_err());

    // JSON-smuggled "raw_source": true on a framed file is ignored (decoder-owned flag stays false).
    m_plain["required"] = serde_json::json!(["journal-v1", CAMPAIGN_FEATURE]);
    m_plain["core"]["raw_source"] = serde_json::json!(true);
    let smuggled = MatchFile::decode(wrap(&serde_json::to_vec(&m_plain).unwrap(), &[])).unwrap();
    assert!(!smuggled.core.raw_source);

    // Spurious campaign-v1 on a non-campaign file -> rejected.
    let plain = opening();
    let plain_bytes = capture(&plain, &capture::Ring::new(&plain), Kind::Replay)
        .encode(false, false)
        .unwrap();
    let mut m_non_campaign: serde_json::Value = serde_json::from_slice(&plain_bytes[44..]).unwrap();
    m_non_campaign["required"] = serde_json::json!(["journal-v1", CAMPAIGN_FEATURE]);
    assert!(MatchFile::decode(wrap(&serde_json::to_vec(&m_non_campaign).unwrap(), &[])).is_err());

    // Composes with "mod-options-v1".
    let f_opts = mission_match_file(
        &g_opts,
        &capture::Ring::new(&g_opts),
        owner_opts,
        Kind::Replay,
    );
    let bytes_opts = f_opts.encode(false, false).unwrap();
    let m_opts: serde_json::Value = serde_json::from_slice(&bytes_opts[44..]).unwrap();
    assert_eq!(
        m_opts["required"],
        serde_json::json!(["journal-v1", "mod-options-v1", CAMPAIGN_FEATURE])
    );
    let rt_opts = MatchFile::decode(bytes_opts.into()).unwrap();
    assert!(rt_opts.core.requires_campaign());
    assert!(!rt_opts.core.raw_source);

    // 2. Raw binary mission replay (with MISSION_BIT and OPTIONS_BIT) sets raw_source = true
    //    and blocks raw -> framed re-export.
    for g in [&g_plain, &g_opts] {
        let raw_bytes = g.replay().to_bytes();
        let raw = MatchFile::decode(raw_bytes.into()).unwrap();
        assert!(raw.core.raw_source);
        assert!(raw.core.requires_campaign());
        assert_eq!(raw.core.origin, Origin::Unverified);
        assert_eq!(raw.core.layers, Layers::PLAY_FIXES);
        assert!(raw.core.mods.is_empty());
        assert!(raw.core.roster.is_none());
        assert!(raw.encode(false, false).is_err());
    }
}
