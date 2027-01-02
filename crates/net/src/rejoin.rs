//! The game a rejoining peer is sent (M9 N5), with no I/O.
//!
//! When a person's peer drops and comes back, the relay asks one live peer
//! to serve it ([`crate::wire::Body::Serve`]). That peer sends a
//! [`Transfer`]: the game's own save bytes after the ticks it has run
//! ([`Game::save`], which loads back to the same state hash), that state
//! hash, and its session's view of every person's slot then
//! ([`Session::catch_up`]: the frames that count and those it holds but has
//! not run). The bytes go in parts of at most [`PART_BYTES`] through the
//! relay ([`crate::lobby::ToRelay::Snapshot`]); the rejoining peer puts
//! them together ([`Assembler`]), loads the game, checks its hash and
//! starts its session with [`Session::rejoin`]. Every lockstep message a
//! live peer sends from the moment the relay asked reaches the rejoining
//! peer too, so with what the serving peer held then, it has every frame
//! it needs to run the ticks since.
//!
//! The format is our own: the magic `GRJN`, [`TRANSFER_VERSION`], then the
//! [`Transfer`] in postcard (`// nocite: our own netcode`).

use glasnost_ai::game::Game;
use serde::{Deserialize, Serialize};

use crate::session::{Catchup, Session};
use crate::sim::{hash_from_hex, hex};
use crate::wire::Hash;

/// The first four bytes of a transfer.
// nocite: our own netcode
pub const TRANSFER_MAGIC: [u8; 4] = *b"GRJN";

/// The transfer format's version. Bump it whenever its layout changes.
/// Version 2 (#488): a slot's life queues every drop reported after a
/// readmission not yet run, not just one.
/// Version 3 (M9): the sender's active play clock for results and saves.
// nocite: our own netcode
pub const TRANSFER_VERSION: u8 = 3;

/// The largest part, in bytes: a part's lobby message stays under the
/// relay's message limit (64 KiB) with room for its header.
// nocite: our own netcode
pub const PART_BYTES: usize = 60_000;

/// The largest transfer a rejoining peer takes, in bytes.
// nocite: our own netcode (far above a large map's save)
pub const MAX_TRANSFER: usize = 64 * 1024 * 1024;

/// What a rejoining peer is sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    /// The sender's session after the ticks it has run.
    pub catchup: Catchup,
    /// The game's state hash after those ticks.
    pub hash: Hash,
    /// The game's save bytes after those ticks.
    pub save: Vec<u8>,
    /// Active time in 16-ms units at capture, zero for a headless peer.
    /// Presentation only (S-0414 claim 23). Never used for lockstep.
    pub clock_units: i64,
}

/// Why a transfer cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RejoinError {
    /// Not a transfer, or one of another version.
    Format(String),
    /// A part out of order, of another count, or too large.
    Part(String),
    /// The save does not load.
    Load(String),
    /// The loaded game's state hash is not the sender's.
    Hash {
        /// The sender's.
        sent: String,
        /// The loaded game's.
        loaded: String,
    },
}

impl std::fmt::Display for RejoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RejoinError::Format(e) => write!(f, "not a rejoin transfer: {e}"),
            RejoinError::Part(e) => write!(f, "a bad part of the game: {e}"),
            RejoinError::Load(e) => write!(f, "the game sent does not load: {e}"),
            RejoinError::Hash { sent, loaded } => write!(
                f,
                "the game sent loads to state hash {loaded}, the sender's was {sent}"
            ),
        }
    }
}

impl std::error::Error for RejoinError {}

impl Transfer {
    /// The transfer of a serving peer: its session's catch-up and its game
    /// after the same ticks. `None` before the session runs.
    pub fn of(session: &Session, game: &Game) -> Option<Self> {
        let catchup = session.catch_up()?;
        // design: perf (#565) the save and the hash from one serialization of the state
        let (save, hash) = game.save_and_state_hash();
        let hash = hash_from_hex(&hash)?;
        Some(Self {
            catchup,
            hash,
            save,
            clock_units: 0,
        })
    }

    /// The transfer's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.save.len() + 1024); // nocite: our own netcode (a first guess at the session's part)
        out.extend_from_slice(&TRANSFER_MAGIC);
        out.push(TRANSFER_VERSION);
        postcard::to_extend(self, out).expect("a transfer serializes")
    }

    /// Reads a transfer. Never panics on hostile bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, RejoinError> {
        let head = TRANSFER_MAGIC.len() + 1;
        if bytes.len() < head || bytes[..TRANSFER_MAGIC.len()] != TRANSFER_MAGIC {
            return Err(RejoinError::Format("no transfer header".into()));
        }
        let v = bytes[TRANSFER_MAGIC.len()];
        if v != TRANSFER_VERSION {
            return Err(RejoinError::Format(format!(
                "version {v}; this build reads {TRANSFER_VERSION}"
            )));
        }
        let (t, rest): (Transfer, &[u8]) = postcard::take_from_bytes(&bytes[head..])
            .map_err(|e| RejoinError::Format(e.to_string()))?;
        if !rest.is_empty() {
            return Err(RejoinError::Format(format!(
                "{} trailing bytes",
                rest.len()
            )));
        }
        Ok(t)
    }

    /// Loads the game under the rejoining peer's own rules and tile
    /// catalogue, those of `like` (its own copy of the game at the start),
    /// and checks that its tick and state hash match the sender's session.
    pub fn load(&self, like: &Game) -> Result<Game, RejoinError> {
        self.load_at(like, 0)
    }

    /// A room resumed from disk starts a new frame sequence at zero.
    /// Its simulation still counts all ticks from the original match.
    pub fn load_at(&self, like: &Game, base: u32) -> Result<Game, RejoinError> {
        let g = crate::sim::load_snapshot(like, &self.save).map_err(RejoinError::Load)?;
        // A Lua replay binds the strategy and public map summary as well
        // as the rules. Check against the rejoining peer's own game.
        if g.replay().rules_hash != like.replay().rules_hash
            || g.replay().mod_options != like.replay().mod_options
            || g.replay().setup != like.replay().setup
        {
            return Err(RejoinError::Load("replay inputs differ".into()));
        }
        // spec: S-0201 claim 1. Count the final tick too. The game hash
        // does not cover the session's separate frame cursor.
        let ran = glasnost_sim::tick::ticks_run(&g.world) as u32;
        if base.checked_add(self.catchup.ran) != Some(ran) {
            return Err(RejoinError::Load(format!(
                "the save ran {ran} ticks but the session ran {} from {base}",
                self.catchup.ran
            )));
        }
        let loaded = g.state_hash();
        if hash_from_hex(&loaded) != Some(self.hash) {
            return Err(RejoinError::Hash {
                sent: hex(&self.hash),
                loaded,
            });
        }
        Ok(g)
    }
}

/// Bytes cut into parts of at most [`PART_BYTES`] (one empty part for no
/// bytes).
pub fn parts(bytes: &[u8]) -> Vec<Vec<u8>> {
    if bytes.is_empty() {
        return vec![Vec::new()];
    }
    bytes.chunks(PART_BYTES).map(<[u8]>::to_vec).collect()
}

/// Puts a transfer's parts back together, in order, bounded by
/// [`MAX_TRANSFER`].
#[derive(Clone, Debug, Default)]
pub struct Assembler {
    parts: Option<u32>,
    next: u32,
    bytes: Vec<u8>,
}

impl Assembler {
    /// Takes part `part` of `parts`. Returns the whole transfer's bytes
    /// once the last part is in.
    pub fn add(
        &mut self,
        part: u32,
        parts: u32,
        bytes: &[u8],
    ) -> Result<Option<Vec<u8>>, RejoinError> {
        let max_parts = MAX_TRANSFER.div_ceil(PART_BYTES) as u32;
        if parts == 0 || parts > max_parts {
            return Err(RejoinError::Part(format!("{parts} parts")));
        }
        if *self.parts.get_or_insert(parts) != parts {
            return Err(RejoinError::Part("the part count changed".into()));
        }
        if part != self.next {
            return Err(RejoinError::Part(format!(
                "part {part} where {} was due",
                self.next
            )));
        }
        if bytes.len() > PART_BYTES || self.bytes.len() + bytes.len() > MAX_TRANSFER {
            return Err(RejoinError::Part("too many bytes".into()));
        }
        self.bytes.extend_from_slice(bytes);
        self.next += 1;
        if self.next == parts {
            return Ok(Some(std::mem::take(&mut self.bytes)));
        }
        Ok(None)
    }

    /// Bytes taken so far.
    pub fn received(&self) -> usize {
        self.bytes.len()
    }

    /// Parts taken so far, and how many there are (once one is in).
    pub fn progress(&self) -> (u32, Option<u32>) {
        (self.next, self.parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_and_rejoin_bind_options_even_without_lua() {
        use crate::Config;
        use crate::start::{Field, Params, StartInfo, replay_setup_hash, setup_hash};
        use glasnost_ai::fixture;
        use glasnost_sim::mod_options::{Entry, ModOptions, Value};
        use sha2::{Digest, Sha256};

        let make = |waves: Option<bool>| {
            let mut setup = fixture::setup(5);
            setup.skirmish.network = true;
            setup.houses[0].ai = false;
            let mut game = Game::new(
                fixture::rules(),
                &fixture::map(),
                "fixture",
                fixture::catalogue(),
                setup,
            )
            .unwrap();
            if let Some(waves) = waves {
                game.set_mod_options(
                    ModOptions::new(vec![Entry {
                        mod_id: "example".into(),
                        key: "waves".into(),
                        value: Value::Bool(waves),
                    }])
                    .unwrap(),
                )
                .unwrap();
            }
            game
        };
        let id = [1; 32];
        let info = |g: &Game, content| {
            StartInfo::for_game("test", g, "fixture", Params::default(), content)
        };
        let empty = make(None);
        let replay = empty.replay();
        assert_eq!(replay_setup_hash(replay), setup_hash(&replay.setup));
        let mut old = Sha256::new();
        old.update(b"glasnost shared setup v1");
        old.update(id);
        old.update(postcard::to_allocvec(&replay.setup).unwrap());
        old.update(&replay.rules_hash);
        assert_eq!(
            info(&empty, Some(id)).setup_hash,
            hex(&old.finalize().into())
        );

        let mut game = make(Some(true));
        let other = make(Some(false));
        let same = make(Some(true));
        assert_ne!(
            replay_setup_hash(game.replay()),
            replay_setup_hash(other.replay())
        );
        for content in [Some(id), None] {
            let start = info(&game, content);
            assert_eq!(start, info(&same, content));
            for wrong in [&empty, &other] {
                assert_eq!(start.mismatch(&info(wrong, content)), Some(Field::Setup));
            }
        }
        let mut selected = info(&game, Some(id));
        let mut alias = selected.clone();
        selected.bind_layout_selection(true);
        alias.bind_layout_selection(false);
        assert_eq!(selected.mismatch(&alias), Some(Field::Setup));
        assert_eq!(alias.mismatch(&info(&game, Some(id))), Some(Field::Setup));
        let mut session = Session::new(Config::new(30), selected, 0, 0).unwrap();
        for tick in 0..5 {
            session.step(tick, &mut game).unwrap();
        }
        let transfer = Transfer::of(&session, &game).unwrap();
        assert!(transfer.load(&other).is_err());
        assert!(transfer.load(&empty).is_err());
        let mut restored = transfer.load(&same).unwrap();
        assert_eq!(restored.replay().mod_options, game.replay().mod_options);
        restored.step();
        game.step();
        assert_eq!(restored.state_hash(), game.state_hash());
    }

    #[test]
    fn lua_checkpoint_rejoins_with_the_bundled_strategy_only() {
        use crate::session::Config;
        use crate::start::{Field, Params, StartInfo};
        use glasnost_ai::{fixture, lua};
        use glasnost_sim::world::{AiDifficulty, AiSeat, GameSetup};
        use sha2::{Digest, Sha256};

        let mut setup = fixture::setup(5);
        setup.skirmish.network = true;
        setup.houses[0].ai = false;
        let info_for = |s: &GameSetup| {
            StartInfo::new(
                "test",
                &fixture::rules().hash,
                "fixture",
                s,
                Params::default(),
            )
        };
        // Existing seats still use the original setup bytes alone.
        let plain = postcard::to_allocvec(&setup).unwrap();
        assert_eq!(
            info_for(&setup).setup_hash,
            hex(&Sha256::digest(plain).into())
        );
        setup.ai = vec![
            AiSeat::DEFAULT,
            AiSeat {
                script: lua::ID,
                difficulty: AiDifficulty::Hard,
            },
        ];
        let make = || {
            Game::new(
                fixture::rules(),
                &fixture::map(),
                "fixture",
                fixture::catalogue(),
                setup.clone(),
            )
            .unwrap()
        };
        let info = info_for(&setup);
        let fingerprint = |program: &lua::Program| {
            let mut bytes = postcard::to_allocvec(&setup).unwrap();
            bytes.extend_from_slice(program.digest());
            hex(&Sha256::digest(bytes).into())
        };
        let bundled = lua::Program::bundled();
        assert_eq!(info.setup_hash, fingerprint(&bundled));
        let local = lua::Program::compile("memory.turn = 1").unwrap();
        let mut other = info.clone();
        other.setup_hash = fingerprint(&local);
        assert_eq!(info.mismatch(&other), Some(Field::Setup));

        let mut game = make();
        assert!(game.set_lua_program(&local).is_err());
        let mut session = Session::new(Config::new(30), info, 0, 0).unwrap();
        for i in 0..100 {
            session.step(i, &mut game).unwrap();
        }
        let mut sent = Transfer::of(&session, &game).unwrap();
        assert_eq!(sent.clock_units, 0);
        sent.clock_units = 72_000;
        let mut transfer = Transfer::from_bytes(&sent.to_bytes()).unwrap();
        assert_eq!(transfer.clock_units, sent.clock_units);
        let mut other_map = fixture::map();
        other_map.preview = Some(glasnost_map::Preview {
            width: 1,
            height: 1,
            rgb: vec![0, 40, 120],
        });
        let other_game = Game::new(
            fixture::rules(),
            &other_map,
            "fixture",
            fixture::catalogue(),
            setup.clone(),
        )
        .unwrap();
        assert!(matches!(
            transfer.load(&other_game),
            Err(RejoinError::Load(_))
        ));
        let mut offset = Transfer::from_bytes(&sent.to_bytes()).unwrap();
        let base = offset.catchup.ran / 2;
        offset.catchup.ran -= base;
        assert!(offset.load(&make()).is_err());
        assert!(offset.load_at(&make(), base + 1).is_err());
        assert_eq!(
            offset.load_at(&make(), base).unwrap().state_hash(),
            game.state_hash()
        );
        let mut resumed = transfer.load(&make()).unwrap();
        for _ in 0..100 {
            resumed.step();
            game.step();
        }
        assert_eq!(resumed.state_hash(), game.state_hash());
        assert_eq!(resumed.lua_faults().next(), None);
        // A save from a different build cannot select a different program.
        let pos = transfer
            .save
            .windows(bundled.digest().len())
            .position(|s| s == bundled.digest())
            .unwrap();
        transfer.save[pos] ^= 1;
        assert!(matches!(transfer.load(&make()), Err(RejoinError::Load(_))));
    }

    fn scripted_game(strategy: &str, interval: u32) -> Game {
        use glasnost_ai::{fixture, gameplay, lua};
        use glasnost_sim::world::AiSeat;

        let mut setup = fixture::setup(5);
        setup.skirmish.network = true;
        setup.houses[0].ai = false;
        setup.ai = vec![
            AiSeat::DEFAULT,
            AiSeat {
                script: lua::ID,
                ..AiSeat::DEFAULT
            },
        ];
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "fixture",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        let script = gameplay::Program::compile(
            "memory.n = (memory.n or 0) + 1",
            &["start"],
            Some(interval),
            true,
        )
        .unwrap();
        let ai = lua::Program::compile(strategy).unwrap();
        g.install_room_scripts(Some(&ai), &[script]).unwrap();
        g
    }

    #[test]
    fn desync_report_replays_room_scripts_between_checkpoints() {
        use crate::{Config, Params, StartInfo, desync::Evidence};
        let mut game = scripted_game("memory.turn = (memory.turn or 0) + 1", 5);
        let start = StartInfo::for_game("test", &game, "fixture", Params::default(), Some([1; 32]));
        let mut evidence = Evidence::new("test", &start, 0, &game);
        let mut session = Session::new(Config::new(30), start, 0, 0).unwrap();
        let mut expected = Vec::new();
        for now in 0..12 {
            let tick = session.step(now, &mut game).unwrap();
            evidence.after_tick(&tick, &game, 0);
            expected.push(hash_from_hex(&game.state_hash()).unwrap());
        }
        let report = evidence.bundle_now(&game).unwrap();
        assert_eq!(report.ticks.len(), expected.len());
        assert!(report.ticks.iter().any(|t| !t.live));
        for (tick, hash) in report.ticks.iter().zip(expected) {
            assert_eq!(tick.hash, Some(hash), "tick {}", tick.tick);
        }
    }

    #[test]
    fn agreed_room_scripts_survive_rejoin_and_changed_inputs_fail_before_play() {
        use crate::{Config, Field, Params, StartInfo};
        let strategy = "memory.turn = (memory.turn or 0) + 1";
        let info =
            |g: &Game, id| StartInfo::for_game("test", g, "fixture", Params::default(), Some(id));
        let mut game = scripted_game(strategy, 5);
        let start = info(&game, [1; 32]);
        for other in [
            info(&game, [2; 32]),
            info(&scripted_game(strategy, 6), [1; 32]),
            info(&scripted_game("memory.turn = 0", 5), [1; 32]),
        ] {
            assert_eq!(start.mismatch(&other), Some(Field::Setup));
        }
        let mut session = Session::new(Config::new(30), start, 0, 0).unwrap();
        for i in 0..100 {
            session.step(i, &mut game).unwrap();
        }
        assert!(game.install_room_scripts(None, &[]).is_err());
        let transfer = Transfer::of(&session, &game).unwrap();
        for wrong in [
            scripted_game(strategy, 6),
            scripted_game("memory.turn = 0", 5),
        ] {
            assert!(transfer.load(&wrong).is_err());
        }
        let mut off_by_one = transfer.clone();
        off_by_one.catchup.ran += 1;
        assert!(matches!(
            off_by_one.load(&scripted_game(strategy, 5)),
            Err(RejoinError::Load(_))
        ));
        let mut resumed = transfer.load(&scripted_game(strategy, 5)).unwrap();
        for _ in 0..100 {
            game.step();
            resumed.step();
        }
        assert_eq!(game.gameplay_faults().count(), 0);
        assert_eq!(game.lua_faults().count(), 0);
        assert_eq!(resumed.state_hash(), game.state_hash());
        assert_eq!(resumed.save(), game.save());
    }

    #[test]
    fn parts_go_back_together_in_order_only() {
        let bytes: Vec<u8> = (0..(2 * PART_BYTES + 17)).map(|i| i as u8).collect();
        let ps = parts(&bytes);
        assert_eq!(ps.len(), 3);
        let mut a = Assembler::default();
        assert_eq!(a.add(0, 3, &ps[0]), Ok(None));
        assert!(a.add(2, 3, &ps[2]).is_err(), "out of order");
        let mut a = Assembler::default();
        assert_eq!(a.add(0, 3, &ps[0]), Ok(None));
        assert!(a.add(1, 4, &ps[1]).is_err(), "another count");
        let mut a = Assembler::default();
        for (i, p) in ps.iter().enumerate() {
            let got = a.add(i as u32, 3, p).expect("in order");
            assert_eq!(got.is_some(), i == 2);
            if let Some(b) = got {
                assert_eq!(b, bytes);
            }
        }
        assert!(Assembler::default().add(0, u32::MAX, &[]).is_err());
        assert_eq!(parts(&[]), vec![Vec::<u8>::new()]);
    }

    #[test]
    fn hostile_transfer_bytes_never_panic() {
        assert!(Transfer::from_bytes(b"").is_err());
        assert!(Transfer::from_bytes(b"GRJN").is_err());
        assert!(Transfer::from_bytes(&[b'G', b'R', b'J', b'N', 9]).is_err());
        let mut b = vec![b'G', b'R', b'J', b'N', TRANSFER_VERSION];
        for i in 0..64u8 {
            b.push(i.wrapping_mul(37));
            let _ = Transfer::from_bytes(&b);
        }
    }
}
