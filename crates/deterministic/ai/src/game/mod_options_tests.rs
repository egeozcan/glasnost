//! #629. Synthetic skirmishes with frozen options, with and without scripts.

use super::*;
use crate::fixture;
use glasnost_sim::mod_options::{Entry, Value};

fn choices(count: i32) -> ModOptions {
    ModOptions::new(vec![Entry {
        mod_id: "waves".into(),
        key: "count".into(),
        value: Value::Int(count),
    }])
    .unwrap()
}

fn start(setup: GameSetup) -> Game {
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        setup,
    )
    .unwrap()
}

fn load(bytes: &[u8]) -> Result<Game, SaveError> {
    Game::load(bytes, fixture::rules(), fixture::catalogue())
}

fn change_header(bytes: &[u8], bit: u32) -> Vec<u8> {
    let (version, rest) = postcard::take_from_bytes::<u32>(bytes).unwrap();
    let mut out = postcard::to_allocvec(&(version ^ bit)).unwrap();
    out.extend_from_slice(rest);
    out
}

#[test]
fn options_freeze_once_before_script_installation_or_stepping() {
    let mut g = start(fixture::setup(5));
    let legacy = g.save_and_state_hash();
    let mut hash = Sha256::new();
    hash.update(save::state_hash(&g.world).as_bytes());
    hash.update(g.ai_state_bytes());
    assert_eq!(legacy.1, hex(&hash.finalize()));
    assert_eq!(g.replay.rules_hash, g.world.rules().hash);
    g.set_mod_options(ModOptions::default()).unwrap();
    assert_eq!(g.save_and_state_hash(), legacy);
    assert!(g.set_mod_options(choices(3)).is_err());
    assert!(
        load(&legacy.0)
            .unwrap()
            .set_mod_options(choices(3))
            .is_err()
    );
    let mut late = start(fixture::setup(5));
    late.step();
    assert!(late.set_mod_options(choices(3)).is_err());
    let mut scripted = start(fixture::setup(5));
    let script = gameplay::Program::compile("memory.n = 1", &["start"], None, false).unwrap();
    scripted.set_gameplay_scripts(&[script]).unwrap();
    assert!(scripted.set_mod_options(choices(3)).is_err());
    let mut ai = start(fixture::setup(5));
    ai.set_lua_program(&Program::bundled()).unwrap();
    assert!(ai.set_mod_options(choices(3)).is_err());
}

#[test]
fn options_only_bind_hash_journal_checkpoint_and_snapshot() {
    let mut g = start(fixture::setup(5));
    let plain = g.save_and_state_hash();
    let mut other = start(fixture::setup(5));
    other.set_mod_options(choices(4)).unwrap();
    g.set_mod_options(choices(3)).unwrap();
    assert_eq!(g.format_version(), GAME_FORMAT_VERSION | (1 << 28));
    assert_ne!(g.state_hash(), plain.1);
    assert_eq!(save::state_hash(&g.world), save::state_hash(&other.world));
    assert_ne!(g.state_hash(), other.state_hash());
    assert_ne!(g.replay.rules_hash, other.replay.rules_hash);
    assert!(!Game::save_requires_gameplay(&g.save()));
    for bytes in [&plain.0, &g.save()] {
        for bit in [OPTIONS_BIT, 1 << 29] {
            let bad = change_header(bytes, bit);
            assert!(Game::save_lua_seat_usage(&bad).is_err());
            assert!(load(&bad).is_err());
        }
    }
    // spec: S-0213 claim 1 (the opening order block)
    while orders::blocked(&g.world) {
        g.step();
    }
    assert!(g.issue(HouseId(0), Order::Cheer));
    let point = g.checkpoint();
    let saved = g.save();
    assert_eq!(g.save_and_state_hash(), (saved.clone(), g.state_hash()));
    assert!(other.restore_snapshot(&saved).is_err());
    let mut loaded = load(&saved).unwrap();
    let mut restored = g.restore_checkpoint(&point, g.replay(), 1).unwrap();
    assert_eq!(restored.save(), saved);
    let mut different_setup = g.replay.clone();
    different_setup.setup.seed ^= 1;
    assert!(g.restore_checkpoint(&point, &different_setup, 1).is_err());
    assert_eq!(loaded.replay(), g.replay());
    g.step();
    loaded.step();
    restored.step();
    assert_eq!(g.save_and_state_hash(), loaded.save_and_state_hash());
    assert_eq!(g.save_and_state_hash(), restored.save_and_state_hash());
    let r = Replay::from_bytes(&g.replay.to_bytes()).unwrap();
    let rerun = Game::run_replay(
        &r,
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        |_| {},
    )
    .unwrap();
    assert_eq!(rerun.state_hash(), g.state_hash());

    // Keep the original identity while tampering only with the values.
    for values in [choices(4), ModOptions::default()] {
        let mut bad = r.clone();
        bad.mod_options = values;
        assert!(g.restore_checkpoint(&point, &bad, 1).is_err());
        assert!(load(&g.save_with(&save::save(&g.world), &bad)).is_err());
        assert!(
            Game::run_replay(
                &bad,
                fixture::rules(),
                &fixture::map(),
                fixture::catalogue(),
                |_| panic!("mismatched replay stepped")
            )
            .is_err()
        );
    }
    g.replay.setup.skirmish.network = true;
    assert!(load(&g.save()).is_err());
}

#[test]
fn room_options_compose_with_lua_ai_and_both_gameplay_tails() {
    let ai = Program::compile("memory.n = 1").unwrap();
    let v1 =
        gameplay::Program::compile("memory.n = game.options.count", &["start"], Some(1), false)
            .unwrap();
    let v2 = gameplay::Program::compile_with(
        "memory.n = game.rand_int(1, game.options.count)",
        &["start"],
        Some(1),
        false,
        gameplay::ProgramOptions::v2(),
    )
    .unwrap();
    for (script, version) in [(v1, SCRIPTED_FORMAT), (v2, SCRIPTED_EXT_FORMAT)] {
        let scripts = [script];
        let mut setup = fixture::setup(5);
        setup.skirmish.network = true;
        setup.ai = vec![AiSeat {
            script: crate::lua::ID,
            ..AiSeat::DEFAULT
        }];
        let mut g = start(setup.clone());
        g.set_mod_options(choices(3)).unwrap();
        g.install_room_scripts(Some(&ai), &scripts).unwrap();
        let id = &g.replay.rules_hash;
        assert!(id.find(":lua:").unwrap() < id.find(OPTIONS_TAG).unwrap());
        assert!(id.find(OPTIONS_TAG).unwrap() < id.find(gameplay::REPLAY_TAG).unwrap());
        g.step();
        assert_eq!(g.gameplay_faults().next(), None);
        let (bytes, hash) = g.save_and_state_hash();
        assert_eq!(bytes, g.save());
        assert_eq!(hash, g.state_hash());
        assert_eq!(
            postcard::take_from_bytes::<u32>(&bytes).unwrap().0,
            version | OPTIONS_BIT
        );
        assert!(Game::save_requires_gameplay(&bytes));
        assert_eq!(Game::save_lua_seat_usage(&bytes).unwrap(), (true, false));
        let bad = change_header(&bytes, OPTIONS_BIT);
        assert!(!Game::save_requires_gameplay(&bad));
        assert!(Game::save_lua_seat_usage(&bad).is_err());
        assert!(g.restore_snapshot(&bad).is_err());
        assert!(g.restore_snapshot(&bytes[..bytes.len() - 1]).is_err());
        assert!(g.restore_snapshot(&change_header(&bytes, 1 << 30)).is_err());
        let mut opening = start(setup);
        opening.install_room_scripts(Some(&ai), &scripts).unwrap();
        assert!(opening.set_mod_options(choices(3)).is_err());
        assert!(opening.restore_snapshot(&bytes).is_err());
        let mut room = g.restore_room(&bytes, fixture::catalogue()).unwrap();
        let mut seek = g
            .restore_checkpoint(&g.checkpoint(), g.replay(), 0)
            .unwrap();
        g.step();
        room.step();
        seek.step();
        assert_eq!(room.save_and_state_hash(), g.save_and_state_hash());
        assert_eq!(seek.save_and_state_hash(), g.save_and_state_hash());
        let replayed = Game::run_replay_with_scripts(
            g.replay(),
            fixture::rules(),
            &fixture::map(),
            fixture::catalogue(),
            Some(&ai),
            &scripts,
            |_| {},
        )
        .unwrap();
        assert_eq!(replayed.state_hash(), g.state_hash());
    }
}

#[test]
fn map_options_survive_modes_that_exclude_scripts() {
    let mut sandbox = fixture::setup(5);
    sandbox.sandbox = true;
    let mut deathmatch = fixture::setup(5);
    glasnost_sim::deathmatch::configure(&mut deathmatch);
    let script = gameplay::Program::compile("memory.n = 1", &["start"], None, false).unwrap();
    for setup in [sandbox, deathmatch] {
        let mut g = start(setup);
        g.set_mod_options(choices(3)).unwrap();
        assert!(
            g.set_gameplay_scripts(std::slice::from_ref(&script))
                .is_err()
        );
        let saved = g.save_and_state_hash();
        assert_eq!(load(&saved.0).unwrap().save_and_state_hash(), saved);
    }
}
