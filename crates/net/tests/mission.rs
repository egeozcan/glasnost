//! Integration tests for campaign mission networking (`#631`):
//! - GRJN v4 `MissionCheckpointHistory` ring (0, 1, 4096, 4097) and tamper rejection
//! - Wire v22 round-trips and version refusal
//! - `MissionOffer`, `StartInfo`, `Begin`, and `Room` fixed seats / host migration / edit refusal / saved resume
//! - Hub R5 co-op terminal rendezvous (short games, agreement, mismatch, abort, 120s timeout,
//!   disconnect/rejoin before and after vote, stale/foreign reports, `interruption_gen`)
//! - Hub R4 P1 / R3 P2.1 three-human donor-change late-marker latch (`m = S-1, S, S+1`,
//!   `ran = S-1, S, S+1`, both `Terminal` arrival orders, retransmissions, asked-without-conn cleanup)

use glasnost_net::hub::{ConnId, Entropy, Hub, Limits, MISSION_DECISION_TIMEOUT_MS, Out};
use glasnost_net::lobby::content::{FileInfo, MissionOffer, ModInfo, Offer, Resume, Scripts};
use glasnost_net::lobby::wire::{
    Begin, Edit, FromRelay, MapChoice, MissionAgreed, MissionBegin, MissionDecision, MissionRejoin,
    MissionReport, MissionResultKind, NoMarkerKind, Offered, Refusal, Signal, ToRelay,
};
use glasnost_net::lobby::{self, Room};
use glasnost_net::rejoin::{
    MAX_CHECKPOINT_TAIL, TRANSFER_MAGIC, TRANSFER_VERSION, Transfer, fold_checkpoint,
    mission_chain_seed,
};
use glasnost_net::session::{Catchup, Config, Event, Phase, Session, SlotCatchup};
use glasnost_net::sim::Simulation;
use glasnost_net::start::{Field, Params, Slot, SlotKind as NetSlotKind, StartInfo};
use glasnost_net::wire::{self, Body, Envelope, Frame, Frames, Hash, WIRE_VERSION};
use glasnost_sim::mission::{MissionKey, shared_inputs_digest};
use glasnost_sim::mod_options::Constraints;
use glasnost_sim::orders::Order;
use glasnost_sim::world::{AiDifficulty, AiSeat, GameSetup, HouseId, HouseRole, HouseSetup};
use glasnost_ui::setup::{MAX_SLOTS, Setup, Slot as UiSlot, SlotKind as UiSlotKind};
use sha2::{Digest, Sha256};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

struct SeedRng(u64);

impl Entropy for SeedRng {
    fn fill(&mut self, buf: &mut [u8]) {
        for b in buf {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            *b = (self.0 >> 24) as u8;
        }
    }
}

struct CounterSim {
    ticks: u32,
    salt: u8,
}

impl CounterSim {
    fn new(salt: u8) -> Self {
        Self { ticks: 0, salt }
    }
}

impl Simulation for CounterSim {
    fn issue(&mut self, _house: HouseId, _order: Order) -> bool {
        true
    }

    fn step(&mut self) {
        self.ticks += 1;
    }

    fn state_hash(&self) -> Hash {
        let mut h = Sha256::new();
        h.update(b"counter-sim");
        h.update([self.salt]);
        h.update(self.ticks.to_le_bytes());
        h.finalize().into()
    }
}

fn mission_mod(name: &str, bytes: &[u8], gameplay: u8, ai: bool) -> ModInfo {
    ModInfo {
        name: name.into(),
        zip: FileInfo::of(bytes),
        scripts: Scripts {
            ai,
            gameplay,
            generators: false,
        },
    }
}

fn canonical_mission_setup(humans: usize, ais: usize) -> Setup {
    let mut slots = [UiSlot::closed(); MAX_SLOTS];
    for (i, slot) in slots.iter_mut().enumerate().take(humans) {
        *slot = UiSlot {
            kind: UiSlotKind::Human,
            country: Some(0),
            colour: Some(i as u8),
            team: Some(1),
            start: Some(i as u32),
            ai: AiSeat::DEFAULT,
        };
    }
    for j in 0..ais {
        let i = humans + j;
        slots[i] = UiSlot {
            kind: UiSlotKind::Ai,
            country: Some(1),
            colour: Some(i as u8),
            team: Some(2),
            start: Some(i as u32),
            ai: AiSeat {
                script: AiSeat::DEFAULT_SCRIPT,
                difficulty: AiDifficulty::Normal,
            },
        };
    }
    Setup {
        map: 0,
        slots,
        credits: 0,
        units: 0,
        flags: [false, true, false, true, true],
        speed: 2,
        fixes: true,
        mod_options: Default::default(),
        option_layout_selected: false,
    }
}

fn mission_map(starts: u32) -> MapChoice {
    MapChoice {
        hash: "map-0123456789abcdef".into(),
        label: "Mod Harbor".into(),
        starts,
    }
}

fn mission_key_for(mods: &[ModInfo]) -> MissionKey {
    let digests: Vec<[u8; 32]> = mods.iter().map(|m| m.zip.digest).collect();
    MissionKey {
        owner_id: "campaign-alpha".into(),
        owner_version: "1.0.0".into(),
        owner_zip_sha256: mods[0].zip.digest,
        mission_id: "harbor_raid".into(),
        map_name: "Harbor".into(),
        map_sha256: [0x42; 32],
        shared_inputs_digest: shared_inputs_digest(&digests),
    }
}

fn offered_rules() -> Offered {
    Offered {
        countries: 2,
        credits: (1000, 10_000),
        units: (1, 10),
        default_credits: 5000,
        default_units: 3,
    }
}

fn mission_offer(humans: usize, ais: usize) -> (Offer, MapChoice, Setup) {
    let mods = vec![mission_mod(
        "Campaign Alpha",
        b"campaign-zip-bytes",
        1,
        false,
    )];
    let key = mission_key_for(&mods);
    let map = mission_map((humans + ais) as u32);
    let setup = canonical_mission_setup(humans, ais);
    let offer = Offer::with_mission(
        mods,
        MissionOffer {
            key,
            map: map.clone(),
            setup: setup.clone(),
        },
    )
    .expect("valid mission offer");
    (offer, map, setup)
}

fn mission_resume_offer(humans: usize, ais: usize, base_tick: u32) -> (Offer, MapChoice, Setup) {
    let mods = vec![mission_mod(
        "Campaign Alpha",
        b"campaign-zip-bytes",
        1,
        false,
    )];
    let key = mission_key_for(&mods);
    let map = mission_map((humans + ais) as u32);
    let setup = canonical_mission_setup(humans, ais);
    let mut names = Vec::new();
    for i in 0..humans {
        names.push(format!("SavedH{i}"));
    }
    for j in 0..ais {
        names.push(format!("AI {j}"));
    }
    let resume = Box::new(Resume {
        file: FileInfo::of(b"saved-mission-match"),
        map: map.clone(),
        setup: setup.clone(),
        names,
        seed: 777,
        tick: base_tick,
        speed: 2,
        state: [0x99; 32],
        shared_scripts: true,
        option_source: None,
        local_rules: false,
    });
    let offer = Offer::with_mission_resume(
        mods,
        MissionOffer {
            key,
            map: map.clone(),
            setup: setup.clone(),
        },
        resume,
    )
    .expect("valid mission resume offer");
    (offer, map, setup)
}

fn enc_lobby(msg: &ToRelay) -> Vec<u8> {
    lobby::wire::encode(msg)
}

fn lobby_msgs(outs: &[Out]) -> Vec<(ConnId, FromRelay)> {
    outs.iter()
        .filter_map(|o| match o {
            Out::Send { to, bytes } if lobby::wire::is_lobby(bytes) => {
                lobby::wire::decode::<FromRelay>(bytes)
                    .ok()
                    .map(|m| (*to, m))
            }
            _ => None,
        })
        .collect()
}

fn game_msgs(outs: &[Out]) -> Vec<(ConnId, Envelope)> {
    outs.iter()
        .filter_map(|o| match o {
            Out::Send { to, bytes } if !lobby::wire::is_lobby(bytes) => {
                wire::decode(bytes).ok().map(|e| (*to, e))
            }
            _ => None,
        })
        .collect()
}

fn closed_conns(outs: &[Out]) -> Vec<(ConnId, String)> {
    outs.iter()
        .filter_map(|o| match o {
            Out::Close { to, reason } => Some((*to, reason.clone())),
            _ => None,
        })
        .collect()
}

struct StartedMission {
    code: String,
    conns: Vec<ConnId>,
    begins: Vec<Begin>,
    instance: [u8; 16],
    content: [u8; 32],
    seed: u32,
}

fn start_mission_hub(
    hub: &mut Hub,
    humans: usize,
    ais: usize,
    resume_base: Option<u32>,
) -> StartedMission {
    let (offer, map, setup) = match resume_base {
        Some(base) => mission_resume_offer(humans, ais, base),
        None => mission_offer(humans, ais),
    };
    let content = offer.id;
    let host = hub.connect(0).unwrap();
    let before = hub.codes();
    hub.receive(
        0,
        host,
        &enc_lobby(&ToRelay::Create {
            offer: Some(offer),
            name: "Host".into(),
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            offered: offered_rules(),
            map: map.clone(),
            setup,
            constraints: Constraints::default(),
        }),
    );
    let code = hub
        .codes()
        .into_iter()
        .find(|c| !before.contains(c))
        .expect("mission room created");
    let mut conns = vec![host];
    let mut rev = 1u64;
    for i in 1..humans {
        let c = hub.connect(0).unwrap();
        hub.receive(
            0,
            c,
            &enc_lobby(&ToRelay::Join {
                content: Some(content),
                code: code.clone(),
                name: format!("Guest{i}"),
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                map_hash: map.hash.clone(),
                option_layout_selected: false,
            }),
        );
        rev += 1;
        conns.push(c);
    }
    for &c in &conns[1..] {
        hub.receive(
            0,
            c,
            &enc_lobby(&ToRelay::Ready {
                seat_revision: rev,
                ready: true,
                map_hash: map.hash.clone(),
            }),
        );
    }
    hub.take_out();
    hub.receive(0, host, &enc_lobby(&ToRelay::Start { seat_revision: rev }));
    let outs = hub.take_out();
    let mut begins: Vec<Option<Begin>> = vec![None; humans];
    for (to, msg) in lobby_msgs(&outs) {
        if let FromRelay::Begin(b) = msg {
            let slot = usize::from(b.you);
            assert_eq!(conns[slot], to);
            begins[slot] = Some(b);
        }
    }
    let begins: Vec<Begin> = begins.into_iter().map(|b| b.expect("begin")).collect();
    let mb = begins[0].mission.expect("mission begin");
    for (i, b) in begins.iter().enumerate() {
        assert_eq!(b.mission, Some(mb), "slot {i} mission begin");
        assert_eq!(b.content, Some(content));
        assert!(!mb.prior_abort);
        assert_eq!(mb.interruption_gen, 1);
    }
    let seed = begins[0].seed;
    StartedMission {
        code,
        conns,
        begins,
        instance: mb.instance,
        content,
        seed,
    }
}

fn make_report(
    m: &StartedMission,
    base: u32,
    ran: u32,
    state_hash: Hash,
    chain: [u8; 32],
    result: MissionResultKind,
) -> MissionReport {
    MissionReport {
        instance: m.instance,
        content: m.content,
        seed: m.seed,
        match_digest: [0xAB; 32],
        completed_ticks: (base + ran) as i32,
        ran,
        chain,
        state_hash,
        result,
    }
}

fn frames_msg(from: u8, ran: u32, first: u32, frames: Vec<Frame>) -> Vec<u8> {
    wire::encode(&Envelope {
        from,
        body: Body::Frames(Frames {
            ran,
            first,
            frames,
            ..Frames::default()
        }),
    })
}

fn dummy_start_info(humans: usize, hash_every: u32, grace_ticks: u32) -> StartInfo {
    let mut slots = Vec::new();
    for i in 0..humans {
        slots.push(Slot {
            house: i as u8,
            kind: NetSlotKind::Human,
        });
    }
    slots.push(Slot {
        house: humans as u8,
        kind: NetSlotKind::Computer,
    });
    StartInfo {
        build: "build-v22".into(),
        rules_hash: "rules-1".into(),
        map_hash: "map-0123456789abcdef".into(),
        setup_hash: "setup-1".into(),
        seed: 42,
        slots,
        params: Params {
            initial_delay: 2,
            min_delay: 1,
            max_delay: 4,
            hash_every,
            grace_ticks,
        },
    }
}

// ---------------------------------------------------------------------------
// 1. GRJN v4 checkpoint ring (0, 1, 4096, 4097) & tamper rejection
// ---------------------------------------------------------------------------

#[test]
fn grjn_v4_checkpoint_ring_and_tamper_rejection() {
    let match_digest = [0x77; 32];
    let hash_every = 2u32;
    let info = dummy_start_info(2, hash_every, 100);
    let mut s0 = Session::new_mission(Config::new(30), info.clone(), 0, 0, match_digest).unwrap();
    let mut s1 = Session::new_mission(Config::new(30), info.clone(), 1, 0, match_digest).unwrap();
    // Complete handshake
    let p0 = s0.poll(0);
    let p1 = s1.poll(0);
    for m in &p0 {
        s1.receive(0, m);
    }
    for m in &p1 {
        s0.receive(0, m);
    }
    assert_eq!(s0.phase(), Phase::Running);
    assert_eq!(s1.phase(), Phase::Running);

    let mut sim0 = CounterSim::new(1);
    let mut sim1 = CounterSim::new(1);
    let seed = mission_chain_seed(match_digest);

    // Count == 0 (before first checkpoint, ran == 1 < hash_every == 2)
    let h0 = s0.mission_checkpoint_history().unwrap();
    assert_eq!(h0.count, 0);
    assert_eq!(h0.chain, seed);
    assert_eq!(h0.prefix, seed);
    assert!(h0.tail.is_empty());

    let exchange = |s0: &mut Session, s1: &mut Session, now: u64| {
        for m in s0.poll(now) {
            s1.receive(now, &m);
        }
        for m in s1.poll(now) {
            s0.receive(now, &m);
        }
    };

    // Helper to step both peers `steps` ticks
    let mut now = 1u64;
    let mut expected_chain = seed;
    let mut all_hashes: Vec<Hash> = Vec::new();
    let step_both = |steps: u32,
                     now: &mut u64,
                     expected_chain: &mut [u8; 32],
                     all_hashes: &mut Vec<Hash>,
                     s0: &mut Session,
                     s1: &mut Session,
                     sim0: &mut CounterSim,
                     sim1: &mut CounterSim| {
        for _ in 0..steps {
            exchange(s0, s1, *now);
            let t0 = s0.step_with_save(*now, sim0, false).expect("s0 step");
            let t1 = s1.step_with_save(*now, sim1, false).expect("s1 step");
            assert_eq!(t0.hash, t1.hash);
            if let Some(h) = t0.hash {
                *expected_chain = fold_checkpoint(*expected_chain, s0.ran(), h);
                all_hashes.push(h);
            }
            *now += 1;
        }
    };

    // Count 0 at ran == 1
    step_both(
        1,
        &mut now,
        &mut expected_chain,
        &mut all_hashes,
        &mut s0,
        &mut s1,
        &mut sim0,
        &mut sim1,
    );
    assert_eq!(s0.ran(), 1);
    let save_hash = sim0.state_hash();
    let hist0 = s0.mission_checkpoint_history_for(save_hash).unwrap();
    assert_eq!(hist0.count, 0);
    assert!(
        hist0
            .validate(hash_every, match_digest, save_hash, 1)
            .is_ok()
    );
    assert_eq!(hist0.digest_at(0, hash_every), Some(seed));
    assert_eq!(hist0.digest_at(1, hash_every), None);

    // Count 1 at ran == 2
    step_both(
        1,
        &mut now,
        &mut expected_chain,
        &mut all_hashes,
        &mut s0,
        &mut s1,
        &mut sim0,
        &mut sim1,
    );
    assert_eq!(s0.ran(), 2);
    let save_hash = sim0.state_hash();
    let hist1 = s0.mission_checkpoint_history_for(save_hash).unwrap();
    assert_eq!(hist1.count, 1);
    assert_eq!(hist1.tail.len(), 1);
    assert_eq!(hist1.prefix, seed);
    assert_eq!(hist1.chain, expected_chain);
    assert!(
        hist1
            .validate(hash_every, match_digest, save_hash, 2)
            .is_ok()
    );
    assert_eq!(hist1.digest_at(0, hash_every), Some(seed));
    assert_eq!(hist1.digest_at(1, hash_every), Some(expected_chain));

    // Advance to count == 4096 (ran == 8192)
    step_both(
        (MAX_CHECKPOINT_TAIL as u32 - 1) * hash_every,
        &mut now,
        &mut expected_chain,
        &mut all_hashes,
        &mut s0,
        &mut s1,
        &mut sim0,
        &mut sim1,
    );
    assert_eq!(s0.ran(), (MAX_CHECKPOINT_TAIL as u32) * hash_every);
    let save_hash_4096 = sim0.state_hash();
    let hist4096 = s0.mission_checkpoint_history_for(save_hash_4096).unwrap();
    assert_eq!(hist4096.count, MAX_CHECKPOINT_TAIL as u32);
    assert_eq!(hist4096.tail.len(), MAX_CHECKPOINT_TAIL);
    assert_eq!(hist4096.prefix, seed);
    assert_eq!(hist4096.chain, expected_chain);
    assert!(
        hist4096
            .validate(hash_every, match_digest, save_hash_4096, s0.ran())
            .is_ok()
    );
    let digest_at_1 = hist4096.digest_at(1, hash_every).unwrap();
    assert_eq!(
        digest_at_1,
        fold_checkpoint(seed, hash_every, all_hashes[0])
    );

    // Advance to count == 4097 (eviction of checkpoint 0!)
    step_both(
        hash_every,
        &mut now,
        &mut expected_chain,
        &mut all_hashes,
        &mut s0,
        &mut s1,
        &mut sim0,
        &mut sim1,
    );
    assert_eq!(s0.ran(), (MAX_CHECKPOINT_TAIL as u32 + 1) * hash_every);
    let save_hash_4097 = sim0.state_hash();
    let hist4097 = s0.mission_checkpoint_history_for(save_hash_4097).unwrap();
    assert_eq!(hist4097.count, MAX_CHECKPOINT_TAIL as u32 + 1);
    assert_eq!(hist4097.tail.len(), MAX_CHECKPOINT_TAIL);
    assert_eq!(hist4097.prefix, digest_at_1);
    assert_ne!(hist4097.prefix, seed);
    assert_eq!(hist4097.chain, expected_chain);
    assert!(
        hist4097
            .validate(hash_every, match_digest, save_hash_4097, s0.ran())
            .is_ok()
    );
    // Overlap checks: c=0 always returns seed, c=1 returns prefix, c=4097 returns chain,
    // c=4098 returns None.
    assert_eq!(hist4097.digest_at(0, hash_every), Some(seed));
    assert_eq!(hist4097.digest_at(1, hash_every), Some(digest_at_1));
    assert_eq!(
        hist4097.digest_at(MAX_CHECKPOINT_TAIL as u32 + 1, hash_every),
        Some(expected_chain)
    );
    assert_eq!(
        hist4097.digest_at(MAX_CHECKPOINT_TAIL as u32 + 2, hash_every),
        None
    );

    // One more eviction (count == 4098) -> c=1 now falls outside the 4096 tail!
    step_both(
        hash_every,
        &mut now,
        &mut expected_chain,
        &mut all_hashes,
        &mut s0,
        &mut s1,
        &mut sim0,
        &mut sim1,
    );
    let save_hash_4098 = sim0.state_hash();
    let hist4098 = s0.mission_checkpoint_history_for(save_hash_4098).unwrap();
    assert_eq!(hist4098.count, MAX_CHECKPOINT_TAIL as u32 + 2);
    assert_eq!(hist4098.digest_at(1, hash_every), None);
    assert!(hist4098.digest_at(2, hash_every).is_some());

    // Round-trip via Transfer::to_bytes / Transfer::from_bytes
    let catchup = s0.catch_up().unwrap();
    let transfer = Transfer {
        catchup: catchup.clone(),
        hash: save_hash_4098,
        save: vec![1, 2, 3],
        clock_units: 123,
        mission_history: Some(hist4098.clone()),
    };
    let bytes = transfer.to_bytes();
    assert_eq!(&bytes[..4], &TRANSFER_MAGIC);
    assert_eq!(bytes[4], TRANSFER_VERSION);
    let decoded = Transfer::from_bytes(&bytes).expect("valid v4 transfer");
    assert_eq!(decoded, transfer);
    assert!(
        decoded
            .validate_mission_history(hash_every, match_digest)
            .is_ok()
    );

    // Reject v3 header
    let mut v3 = bytes.clone();
    v3[4] = 3;
    assert!(Transfer::from_bytes(&v3).is_err());

    // Reject tampered integrity
    let mut bad = transfer.clone();
    bad.mission_history.as_mut().unwrap().integrity[0] ^= 1;
    assert!(Transfer::from_bytes(&bad.to_bytes()).is_err());

    // Reject tampered save hash (even without touching mission_history)
    let mut bad_hash = transfer.clone();
    bad_hash.hash[0] ^= 1;
    assert!(Transfer::from_bytes(&bad_hash.to_bytes()).is_err());

    // Reject tampered tail hash even if integrity is recomputed (fails chain recomputation!)
    let mut bad_tail = hist4098.clone();
    bad_tail.tail[0][0] ^= 1;
    let bad_tail = bad_tail.with_integrity(save_hash_4098, catchup.ran);
    assert!(
        bad_tail
            .validate(hash_every, match_digest, save_hash_4098, catchup.ran)
            .is_err()
    );

    // Reject wrong count vs ran / hash_every
    assert!(
        hist4098
            .validate(
                hash_every,
                match_digest,
                save_hash_4098,
                catchup.ran + hash_every
            )
            .is_err()
    );

    // Reject wrong match_digest
    assert!(
        hist4098
            .validate(hash_every, [0x11; 32], save_hash_4098, catchup.ran)
            .is_err()
    );

    // Reject prefix != seed when tail covers from frame 0
    let mut bad_prefix = hist1.clone();
    bad_prefix.prefix[0] ^= 1;
    let bad_prefix = bad_prefix.with_integrity(hist1.tail[0], 2);
    assert!(bad_prefix.validate_structural(hist1.tail[0], 2).is_err());

    // Reject short tail (non-canonical length)
    let mut short_tail = hist4098.clone();
    short_tail.tail.pop();
    let short_tail = short_tail.with_integrity(save_hash_4098, catchup.ran);
    assert!(
        short_tail
            .validate_structural(save_hash_4098, catchup.ran)
            .is_err()
    );

    // Reject advertised tail > MAX_CHECKPOINT_TAIL before allocation during decode
    let mut oversized = hist4098.clone();
    oversized.tail.push([0xAA; 32]);
    let over_transfer = Transfer {
        catchup: Catchup {
            ran: catchup.ran,
            delay: catchup.delay,
            slots: Vec::<SlotCatchup>::new(),
        },
        hash: save_hash_4098,
        save: vec![],
        clock_units: 0,
        mission_history: Some(oversized),
    };
    assert!(Transfer::from_bytes(&over_transfer.to_bytes()).is_err());

    // Rejoin session restores exact mission checkpoint history and continues folding
    s0.drop_slot(1, s0.ran());
    let dropped_catch = s0.catch_up().unwrap();
    let restored = Session::rejoin_with_mission_history(
        Config::new(30),
        info.clone(),
        1,
        &dropped_catch,
        &hist4098,
        match_digest,
        save_hash_4098,
        now,
    )
    .expect("rejoin restores mission history");
    assert_eq!(
        restored.mission_chain(),
        Some((hist4098.count, hist4098.chain))
    );
    assert_eq!(
        restored.mission_checkpoint_history_for(save_hash_4098),
        Some(hist4098)
    );
}

#[test]
fn session_sticky_mission_veto_survives_without_draining_events() {
    let info = dummy_start_info(2, 2, 100);
    let mut s0 = Session::new_mission(Config::new(30), info.clone(), 0, 0, [0x22; 32]).unwrap();
    let mut s1 = Session::new_mission(Config::new(30), info.clone(), 1, 0, [0x22; 32]).unwrap();
    for m in s0.poll(0) {
        s1.receive(0, &m);
    }
    for m in s1.poll(0) {
        s0.receive(0, &m);
    }
    assert!(s0.mission_veto().is_none());

    // Divergent simulations trigger Desync -> veto latched directly in Session
    let mut sim0 = CounterSim::new(1);
    let mut sim1 = CounterSim::new(2);
    for tick in 1..=3u64 {
        for m in s0.poll(tick) {
            s1.receive(tick, &m);
        }
        for m in s1.poll(tick) {
            s0.receive(tick, &m);
        }
        s0.step_with_save(tick, &mut sim0, false);
        s1.step_with_save(tick, &mut sim1, false);
    }
    for m in s1.poll(4) {
        s0.receive(4, &m);
    }
    // Without calling take_events(), mission_veto is ALREADY latched!
    assert!(s0.mission_veto().is_some());
    assert!(
        s0.take_events()
            .iter()
            .any(|e| matches!(e, Event::Desync { .. }))
    );
    // Still latched after events drained
    assert!(s0.mission_veto().is_some());
}

// ---------------------------------------------------------------------------
// 2. MissionOffer, Room fixed seats, host migration, edits refused, saved resume
// ---------------------------------------------------------------------------

#[test]
fn mission_offer_and_room_enforce_fixed_seats_and_refuse_all_edits() {
    let (offer, map, setup) = mission_offer(3, 1);
    assert!(offer.valid());

    // Offer identity differs from non-mission offer with same mods
    let plain = Offer::new(offer.mods.clone(), None).unwrap();
    assert_ne!(offer.id, plain.id);

    // Reject invalid mission offers
    let base_mission = offer.mission.as_deref().unwrap().clone();
    // 1. Wrong shared_inputs_digest
    let mut bad = base_mission.clone();
    bad.key.shared_inputs_digest[0] ^= 1;
    assert!(Offer::with_mission(offer.mods.clone(), bad).is_none());
    // 2. No gameplay script capability
    let mut no_script = offer.mods.clone();
    no_script[0].scripts.gameplay = 0;
    assert!(Offer::with_mission(no_script, base_mission.clone()).is_none());
    // 3. Solo (only 1 human)
    let solo_setup = canonical_mission_setup(1, 1);
    let mut solo = base_mission.clone();
    solo.setup = solo_setup;
    solo.map = mission_map(2);
    assert!(Offer::with_mission(offer.mods.clone(), solo).is_none());
    // 4. Non-zero credits or units
    let mut bad_credits = base_mission.clone();
    bad_credits.setup.credits = 1000;
    assert!(Offer::with_mission(offer.mods.clone(), bad_credits).is_none());
    // 5. Short game or crates on, or fixes off
    let mut bad_flag = base_mission.clone();
    bad_flag.setup.flags[0] = true;
    assert!(Offer::with_mission(offer.mods.clone(), bad_flag).is_none());
    let mut bad_fixes = base_mission.clone();
    bad_fixes.setup.fixes = false;
    assert!(Offer::with_mission(offer.mods.clone(), bad_fixes).is_none());
    // 6. AI sharing human team
    let mut bad_team = base_mission.clone();
    bad_team.setup.slots[3].team = Some(1);
    assert!(Offer::with_mission(offer.mods.clone(), bad_team).is_none());
    // 7. Non-canonical trailing row (before normalization!)
    let mut dirty_closed = base_mission.clone();
    dirty_closed.setup.slots[7].colour = Some(7);
    assert!(Offer::with_mission(offer.mods.clone(), dirty_closed).is_none());
    // 8. Nonzero setup.map
    let mut bad_map_idx = base_mission.clone();
    bad_map_idx.setup.map = 1;
    assert!(Offer::with_mission(offer.mods.clone(), bad_map_idx).is_none());

    // Create mission room; seat_revision starts at 1
    let mut room = Room::create(
        "MISSION1".into(),
        1,
        &ToRelay::Create {
            offer: Some(offer.clone()),
            name: "Alice".into(),
            build: "b".into(),
            rules_hash: "r".into(),
            offered: offered_rules(),
            map: map.clone(),
            setup: setup.clone(),
            constraints: Constraints::default(),
        },
    )
    .expect("create mission room");
    assert!(room.is_mission());
    assert_eq!(room.row_of(1), Some(0));
    assert_eq!(room.view(1).seat_revision, 1);

    // Guests take strictly lowest open human rows 1, 2 and bump seat_revision
    let join = |name: &str| ToRelay::Join {
        content: Some(offer.id),
        code: "MISSION1".into(),
        name: name.into(),
        build: "b".into(),
        rules_hash: "r".into(),
        map_hash: map.hash.clone(),
        option_layout_selected: false,
    };
    assert_eq!(room.join(2, &join("Bob")), Ok(1));
    assert_eq!(room.view(1).seat_revision, 2);
    assert_eq!(room.join(3, &join("Cara")), Ok(2));
    assert_eq!(room.view(1).seat_revision, 3);
    assert_eq!(room.join(4, &join("Dan")), Err(Refusal::RoomFull));

    // ALL edits refused for both host and guest
    let edits = [
        Edit::Seat {
            revision: 3,
            from: 0,
            to: 1,
        },
        Edit::Idle {
            revision: 3,
            row: 1,
            idle: true,
        },
        Edit::Map(map.clone()),
        Edit::UnboundMap {
            revision: 3,
            map: map.clone(),
        },
        Edit::SelectBoundLayout { revision: 3 },
        Edit::Row {
            row: 2,
            kind: UiSlotKind::Ai,
        },
        Edit::Choices {
            row: 0,
            country: Some(1),
            colour: Some(0),
            team: Some(1),
            start: Some(0),
            ai: AiSeat::DEFAULT,
        },
        Edit::Game {
            credits: 0,
            units: 0,
            flags: [false, true, false, true, true],
            speed: 3,
            fixes: true,
        },
    ];
    for e in &edits {
        assert_eq!(room.edit(1, e), Err(Refusal::Mismatch(Field::Setup)));
        assert_eq!(room.edit(2, e), Err(Refusal::Mismatch(Field::Setup)));
    }

    // Host leaves -> row 0 choices preserved, host migrates to row 1 (Bob), seat_revision bumps
    assert!(room.leave(1));
    assert_eq!(room.host(), 2);
    assert_eq!(room.setup().slots[0], setup.slots[0]);
    assert_eq!(room.view(2).seat_revision, 4);

    // Stale seat_revision refused on Ready & Start
    assert_eq!(
        room.set_ready(3, true, &map.hash, 3),
        Err(Refusal::SeatsChanged)
    );
    assert_eq!(
        room.start(2, 99, Params::default(), 3),
        Err(Refusal::SeatsChanged)
    );

    // Rejoining guest takes lowest open human row (row 0)
    assert_eq!(room.join(4, &join("Dan")), Ok(0));
    assert_eq!(room.view(2).seat_revision, 5);
    assert_eq!(room.set_ready(3, true, &map.hash, 5), Ok(()));
    assert_eq!(room.set_ready(4, true, &map.hash, 5), Ok(()));
    let started = room
        .start(2, 99, Params::default(), 5)
        .expect("all seated and ready");
    assert_eq!(started.persons.len(), 3);

    // Saved mission resume: ignores saved name for open_row, refuses Seat/Idle edits, requires all humans seated
    let (res_offer, res_map, res_setup) = mission_resume_offer(2, 1, 50);
    let mut rroom = Room::create(
        "MISRES01".into(),
        10,
        &ToRelay::Create {
            offer: Some(res_offer.clone()),
            name: "SavedH1".into(), // matches row 1's saved name, but MUST take row 0!
            build: "b".into(),
            rules_hash: "r".into(),
            offered: offered_rules(),
            map: res_map.clone(),
            setup: res_setup.clone(),
            constraints: Constraints::default(),
        },
    )
    .expect("create saved mission room");
    assert_eq!(rroom.row_of(10), Some(0));
    assert_eq!(
        rroom.edit(
            10,
            &Edit::Idle {
                revision: 1,
                row: 1,
                idle: true
            }
        ),
        Err(Refusal::Mismatch(Field::Setup))
    );
    assert_eq!(
        rroom.start(10, 1, Params::default(), 1),
        Err(Refusal::Open(1))
    );

    // Begin::check_room and Begin::check_saved_setup reject Idle when mission.is_some()
    let mut mission_begin = started.begin.clone();
    mission_begin.mission = Some(MissionBegin {
        instance: [5; 16],
        interruption_gen: 1,
        prior_abort: false,
    });
    let houses = mission_begin
        .slots
        .iter()
        .map(|s| HouseSetup {
            name: format!("H{}", s.house),
            country: "A".into(),
            human: true,
            start: Some(u32::from(s.house)),
            role: HouseRole::Player,
            ai: s.kind == NetSlotKind::Computer,
        })
        .collect();
    let game_setup = GameSetup {
        seed: mission_begin.seed,
        game_speed: 2,
        houses,
        alliances: Vec::new(),
        sandbox: false,
        dummy: false,
        unit_count: 0,
        bases: false,
        skirmish: Default::default(),
        ai: Vec::new(),
    };
    assert!(mission_begin.check_saved_setup(&game_setup, true).is_ok());
    mission_begin.slots[0].kind = NetSlotKind::Idle;
    assert_eq!(
        mission_begin.check_saved_setup(&game_setup, true),
        Err(Field::Slots)
    );
}

#[test]
fn wire_v22_round_trips_new_mission_messages() {
    assert_eq!(WIRE_VERSION, 22);
    let report = MissionReport {
        instance: [1; 16],
        content: [2; 32],
        seed: 3,
        match_digest: [4; 32],
        completed_ticks: 17,
        ran: 17,
        chain: [5; 32],
        state_hash: [6; 32],
        result: MissionResultKind::Success,
    };
    let to_msgs = [
        ToRelay::Rejoin {
            content: Some([2; 32]),
            code: "ABCD1234".into(),
            slot: 1,
            ticket: [9; 16],
            build: "b".into(),
            rules_hash: "r".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(2),
                veto: true,
            }),
        },
        ToRelay::MissionResult(report),
        ToRelay::MissionAbort {
            instance: [1; 16],
            content: [2; 32],
            seed: 3,
            reason: "desync".into(),
        },
        ToRelay::MissionNoMarker {
            instance: [1; 16],
            slot: 1,
            serve: 7,
            kind: NoMarkerKind::Horizon,
            frame: 30,
        },
    ];
    for m in &to_msgs {
        let mut bytes = lobby::wire::encode(m);
        assert_eq!(lobby::wire::decode::<ToRelay>(&bytes).as_ref(), Ok(m));
        bytes[2] = 21;
        assert_eq!(
            lobby::wire::decode::<ToRelay>(&bytes),
            Err(lobby::wire::Error::Version(21))
        );
    }

    let decision = MissionDecision {
        instance: [1; 16],
        content: [2; 32],
        seed: 3,
        match_digest: [4; 32],
        agreed: Some(MissionAgreed::from_report(&report)),
        reason: None,
    };
    assert!(decision.matches_report(&report));
    let from_msgs = [
        FromRelay::MissionDecision(decision),
        FromRelay::MissionReadmitAsk {
            instance: [1; 16],
            slot: 1,
            serve: 7,
            surrender_at: 30,
        },
    ];
    for m in &from_msgs {
        let bytes = lobby::wire::encode(m);
        assert_eq!(lobby::wire::decode::<FromRelay>(&bytes).as_ref(), Ok(m));
    }

    // StartInfo::mission_match_digest binds instance, content, seed, and StartInfo
    let info = dummy_start_info(2, 30, 100);
    let d1 = info.mission_match_digest([1; 16], [2; 32], 3);
    let d2 = info.mission_match_digest([1; 16], [2; 32], 3);
    let d3 = info.mission_match_digest([9; 16], [2; 32], 3);
    assert_eq!(d1, d2);
    assert_ne!(d1, d3);
}

// ---------------------------------------------------------------------------
// 3. Hub R5 co-op terminal rendezvous
// ---------------------------------------------------------------------------

#[test]
fn hub_mission_rendezvous_short_game_unanimous_and_idempotent() {
    let mut hub = Hub::new(Limits::default(), Box::new(SeedRng(101)));
    let m = start_mission_hub(&mut hub, 2, 1, None);
    let report = make_report(
        &m,
        0,
        17, // before first periodic checkpoint at 30
        [0xAA; 32],
        mission_chain_seed([0xAB; 32]),
        MissionResultKind::Success,
    );

    // Foreign / malformed reports are ignored
    let mut wrong_inst = report;
    wrong_inst.instance[0] ^= 1;
    hub.receive(
        10,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionResult(wrong_inst)),
    );
    let mut zero_ran = report;
    zero_ran.ran = 0;
    zero_ran.completed_ticks = 0;
    hub.receive(
        10,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionResult(zero_ran)),
    );
    let mut bad_ticks = report;
    bad_ticks.completed_ticks = 18;
    hub.receive(
        10,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionResult(bad_ticks)),
    );
    assert!(lobby_msgs(&hub.take_out()).is_empty());

    // First valid vote starts 120s timer; no decision yet
    hub.receive(100, m.conns[0], &enc_lobby(&ToRelay::MissionResult(report)));
    assert!(lobby_msgs(&hub.take_out()).is_empty());

    // Duplicate from slot 0 is idempotent, still waiting on slot 1
    hub.receive(110, m.conns[0], &enc_lobby(&ToRelay::MissionResult(report)));
    assert!(lobby_msgs(&hub.take_out()).is_empty());

    // Matching vote from slot 1 -> unanimous MissionDecision delivered to both
    hub.receive(120, m.conns[1], &enc_lobby(&ToRelay::MissionResult(report)));
    let msgs = lobby_msgs(&hub.take_out());
    assert_eq!(msgs.len(), 2);
    for (to, msg) in msgs {
        assert!(m.conns.contains(&to));
        match msg {
            FromRelay::MissionDecision(d) => {
                assert!(d.matches_report(&report));
                assert_eq!(d.reason, None);
            }
            other => panic!("expected MissionDecision, got {other:?}"),
        }
    }

    // Late abort CANNOT revoke an already-settled decision
    hub.receive(
        130,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionAbort {
            instance: m.instance,
            content: m.content,
            seed: m.seed,
            reason: "late abort".into(),
        }),
    );
    assert!(lobby_msgs(&hub.take_out()).is_empty());

    // Identical resubmission receives idempotent decision replay
    hub.receive(140, m.conns[1], &enc_lobby(&ToRelay::MissionResult(report)));
    let replay = lobby_msgs(&hub.take_out());
    assert_eq!(replay.len(), 1);
    assert!(matches!(
        &replay[0],
        (to, FromRelay::MissionDecision(d)) if *to == m.conns[1] && d.matches_report(&report)
    ));
}

#[test]
fn hub_mission_rendezvous_mismatch_abort_and_timeout() {
    // Mismatching votes -> failure
    let mut hub = Hub::new(Limits::default(), Box::new(SeedRng(202)));
    let m = start_mission_hub(&mut hub, 2, 1, None);
    let r0 = make_report(
        &m,
        0,
        40,
        [0x11; 32],
        [0x22; 32],
        MissionResultKind::Success,
    );
    let mut r1 = r0;
    r1.state_hash[0] ^= 1;
    hub.receive(10, m.conns[0], &enc_lobby(&ToRelay::MissionResult(r0)));
    hub.take_out();
    hub.receive(20, m.conns[1], &enc_lobby(&ToRelay::MissionResult(r1)));
    let msgs = lobby_msgs(&hub.take_out());
    assert_eq!(msgs.len(), 2);
    for (_, msg) in msgs {
        assert!(matches!(
            msg,
            FromRelay::MissionDecision(MissionDecision {
                agreed: None,
                reason: Some(_),
                ..
            })
        ));
    }

    // Abort BEFORE first report -> immediate failure + prior_abort on Rejoined
    let mut hub = Hub::new(Limits::default(), Box::new(SeedRng(203)));
    let m = start_mission_hub(&mut hub, 2, 1, Some(50));
    hub.closed(10, m.conns[1]);
    hub.take_out();
    hub.receive(
        20,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionAbort {
            instance: m.instance,
            content: m.content,
            seed: m.seed,
            reason: "desync detected".into(),
        }),
    );
    let abort_msgs = lobby_msgs(&hub.take_out());
    assert!(abort_msgs.iter().any(|(to, msg)| {
        *to == m.conns[0]
            && matches!(
                msg,
                FromRelay::MissionDecision(MissionDecision { agreed: None, .. })
            )
    }));
    // Rejoin by slot 1 sees prior_abort == true and receives failure decision
    let c1 = hub.connect(30).unwrap();
    hub.receive(
        30,
        c1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    let rejoin_msgs = lobby_msgs(&hub.take_out());
    assert!(rejoin_msgs.iter().any(|(to, msg)| {
        *to == c1
            && matches!(
                msg,
                FromRelay::Rejoined(b) if b.mission.is_some_and(|mb| mb.prior_abort && mb.interruption_gen == 2)
            )
    }));
    assert!(rejoin_msgs.iter().any(|(to, msg)| {
        *to == c1
            && matches!(
                msg,
                FromRelay::MissionDecision(MissionDecision { agreed: None, .. })
            )
    }));

    // 120s timeout on Hub::tick
    let mut hub = Hub::new(Limits::default(), Box::new(SeedRng(204)));
    let m = start_mission_hub(&mut hub, 2, 1, None);
    let r = make_report(
        &m,
        0,
        20,
        [0x33; 32],
        [0x44; 32],
        MissionResultKind::Success,
    );
    hub.receive(1_000, m.conns[0], &enc_lobby(&ToRelay::MissionResult(r)));
    hub.take_out();
    // Keep connections alive while advancing to 120_000ms past first report
    for t in (5_000..121_000).step_by(5_000) {
        hub.heard(t, m.conns[0]);
        hub.heard(t, m.conns[1]);
        hub.tick(t);
        if t < 1_000 + MISSION_DECISION_TIMEOUT_MS {
            assert!(
                !lobby_msgs(&hub.take_out())
                    .iter()
                    .any(|(_, m)| matches!(m, FromRelay::MissionDecision(_)))
            );
        }
    }
    hub.tick(1_000 + MISSION_DECISION_TIMEOUT_MS);
    let timeout_msgs = lobby_msgs(&hub.take_out());
    assert_eq!(timeout_msgs.len(), 2);
    for (_, msg) in timeout_msgs {
        assert!(matches!(
            msg,
            FromRelay::MissionDecision(MissionDecision {
                agreed: None,
                reason: Some(_),
                ..
            })
        ));
    }
}

#[test]
fn hub_mission_rejoin_suspends_prior_vote_and_checks_interruption_gen() {
    let mut hub = Hub::new(Limits::default(), Box::new(SeedRng(303)));
    let m = start_mission_hub(&mut hub, 2, 1, None);
    let report = make_report(
        &m,
        0,
        25,
        [0x55; 32],
        [0x66; 32],
        MissionResultKind::Success,
    );

    // Slot 1 votes, then disconnects before slot 0 votes
    hub.receive(10, m.conns[1], &enc_lobby(&ToRelay::MissionResult(report)));
    hub.closed(20, m.conns[1]);
    hub.take_out();

    // Bad ticket does NOT rotate interruption_gen or latch failure!
    let bad = hub.connect(25).unwrap();
    hub.receive(
        25,
        bad,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: [0xFF; 16],
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(999),
                veto: true,
            }),
        }),
    );
    assert!(lobby_msgs(&hub.take_out()).contains(&(bad, FromRelay::Refused(Refusal::Ticket))));

    // Authenticated rejoin with matching prior_gen == Some(1) advances to 2 and SUSPENDS slot 1's prior vote
    let c1 = hub.connect(30).unwrap();
    hub.receive(
        30,
        c1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    let rejoin_out = lobby_msgs(&hub.take_out());
    assert!(rejoin_out.iter().any(|(to, msg)| {
        *to == c1
            && matches!(
                msg,
                FromRelay::Rejoined(b) if b.mission.is_some_and(|mb| !mb.prior_abort && mb.interruption_gen == 2)
            )
    }));

    // Slot 0 now votes -> must NOT settle yet because slot 1's prior vote is suspended!
    hub.receive(40, m.conns[0], &enc_lobby(&ToRelay::MissionResult(report)));
    assert!(
        !lobby_msgs(&hub.take_out())
            .iter()
            .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(_)))
    );

    // Slot 1 verifies and resubmits exact matching vote -> settles unanimously!
    hub.receive(50, c1, &enc_lobby(&ToRelay::MissionResult(report)));
    let settled = lobby_msgs(&hub.take_out());
    assert!(settled.iter().any(|(to, msg)| {
        *to == m.conns[0]
            && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
    }));
    assert!(settled.iter().any(|(to, msg)| {
        *to == c1 && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
    }));

    // Separate run: stale prior_gen latches failure on accepted rejoin
    let mut hub2 = Hub::new(Limits::default(), Box::new(SeedRng(304)));
    let m2 = start_mission_hub(&mut hub2, 2, 1, None);
    hub2.closed(10, m2.conns[1]);
    hub2.take_out();
    let stale_c1 = hub2.connect(20).unwrap();
    hub2.receive(
        20,
        stale_c1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m2.content),
            code: m2.code.clone(),
            slot: 1,
            ticket: m2.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: None, // missing prior record -> latches failure!
                veto: false,
            }),
        }),
    );
    let out2 = lobby_msgs(&hub2.take_out());
    assert!(out2.iter().any(|(to, msg)| {
        *to == stale_c1
            && matches!(
                msg,
                FromRelay::Rejoined(b) if b.mission.is_some_and(|mb| mb.prior_abort && mb.interruption_gen == 2)
            )
    }));
    assert!(out2.iter().any(|(to, msg)| {
        *to == m2.conns[0]
            && matches!(
                msg,
                FromRelay::MissionDecision(MissionDecision { agreed: None, .. })
            )
    }));
}

// ---------------------------------------------------------------------------
// 4. Three-human donor-change late-marker latch & terminal arrival orders
// ---------------------------------------------------------------------------

#[test]
fn three_human_donor_change_late_marker_latch_and_retransmissions() {
    // grace_ms = 1320 at setup speed 2 (game_speed = 4, period = 66ms) -> grace_ticks = 20
    let limits = Limits {
        grace_ms: 1320,
        params: Params {
            initial_delay: 2,
            min_delay: 1,
            max_delay: 4,
            hash_every: 30,
            grace_ticks: 20,
        },
        ..Limits::default()
    };
    let mut hub = Hub::new(limits, Box::new(SeedRng(401)));
    let m = start_mission_hub(&mut hub, 3, 1, None);
    let grace = m.begins[0].params.grace_ticks;
    assert_eq!(grace, 20);

    // Advance all 3 humans to kept == 10 (frames 0..10), ran == 8
    for slot in 0..3u8 {
        hub.receive(
            10,
            m.conns[usize::from(slot)],
            &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
        );
    }
    hub.take_out();

    // Slot 1 (B) drops -> frozen S = kept(10) + grace(20) = 30
    hub.closed(20, m.conns[1]);
    let drop_out = game_msgs(&hub.take_out());
    assert!(
        drop_out.iter().any(|(_, e)| {
            e.from == wire::RELAY && e.body == Body::Dropped { slot: 1, kept: 10 }
        })
    );

    // Slot 0 (A) and Slot 2 (C) advance frames to 30 (ran = 28 <= S)
    hub.receive(
        30,
        m.conns[0],
        &frames_msg(0, 28, 10, vec![Frame::default(); 20]),
    );
    hub.receive(
        30,
        m.conns[2],
        &frames_msg(2, 27, 10, vec![Frame::default(); 19]),
    );
    hub.take_out();

    // B reconnects; donor is A (slot 0). B sends CaughtUp -> Hub sends MissionReadmitAsk(S=30)
    let b1 = hub.connect(40).unwrap();
    hub.receive(
        40,
        b1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    let serve1 = lobby_msgs(&hub.take_out())
        .into_iter()
        .find_map(|(to, msg)| match msg {
            FromRelay::Serving { slot: 1, serve } if to == m.conns[0] => Some(serve),
            _ => None,
        })
        .expect("donor A asked to serve");

    hub.receive(50, b1, &enc_lobby(&ToRelay::CaughtUp));
    let ask_out = hub.take_out();
    // Must send ordered GL MissionReadmitAsk, NEVER bare Body::Resume!
    assert!(
        !game_msgs(&ask_out)
            .iter()
            .any(|(_, e)| matches!(e.body, Body::Resume { .. }))
    );
    assert!(lobby_msgs(&ask_out).contains(&(
        m.conns[0],
        FromRelay::MissionReadmitAsk {
            instance: m.instance,
            slot: 1,
            serve: serve1,
            surrender_at: 30,
        }
    )));

    // Horizon with m < S (29) is rejected by Hub!
    hub.receive(
        55,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionNoMarker {
            instance: m.instance,
            slot: 1,
            serve: serve1,
            kind: NoMarkerKind::Horizon,
            frame: 29,
        }),
    );
    assert_eq!(hub.stats().forged_rejoins, 1);

    // Now B disconnects BEFORE A's Horizon confirmation arrives (tests no asked-without-conn wedge!)
    hub.closed(56, b1);
    hub.take_out();

    // A confirms Horizon at m = S = 30 -> latches live_admission_closed[1], retires rejoin immediately, sends Serve off!
    hub.receive(
        60,
        m.conns[0],
        &enc_lobby(&ToRelay::MissionNoMarker {
            instance: m.instance,
            slot: 1,
            serve: serve1,
            kind: NoMarkerKind::Horizon,
            frame: 30,
        }),
    );
    let confirm_out = game_msgs(&hub.take_out());
    assert!(confirm_out.iter().any(|(to, e)| {
        *to == m.conns[0] && e.from == wire::RELAY && e.body == Body::Serve { slot: 1, on: false }
    }));

    // Donor A now departs! Only C (slot 2, at frame 29 = S - 1) remains live.
    hub.closed(70, m.conns[0]);
    hub.take_out();

    // B retries with donor C (who is at S - 1 = 29). Hub accepts rejoin (ran <= S),
    // but CaughtUp MUST NOT ask C for a marker because live_admission_closed[1] is latched!
    let b2 = hub.connect(80).unwrap();
    hub.receive(
        80,
        b2,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(2),
                veto: false,
            }),
        }),
    );
    hub.take_out();
    hub.receive(90, b2, &enc_lobby(&ToRelay::CaughtUp));
    let blocked_out = hub.take_out();
    assert!(
        !lobby_msgs(&blocked_out)
            .iter()
            .any(|(_, msg)| matches!(msg, FromRelay::MissionReadmitAsk { .. }))
    );
    assert!(
        !game_msgs(&blocked_out)
            .iter()
            .any(|(_, e)| matches!(e.body, Body::Resume { .. }))
    );

    // B disconnects a second time -> kept[1] stays 10, Serve off sent to C
    hub.closed(95, b2);
    let b2_leave = game_msgs(&hub.take_out());
    assert!(b2_leave.iter().any(|(to, e)| {
        *to == m.conns[2] && e.from == wire::RELAY && e.body == Body::Serve { slot: 1, on: false }
    }));
    assert_eq!(hub.kept(&m.code, 1), Some(10));

    // If C attempts to forge a late/blocked marker even at frame 29 (S - 1), Hub closes C and never forwards!
    hub.receive(
        100,
        m.conns[2],
        &frames_msg(
            2,
            28,
            29,
            vec![Frame {
                resume: Some(1),
                ..Frame::default()
            }],
        ),
    );
    let forge_out = hub.take_out();
    assert!(
        closed_conns(&forge_out)
            .iter()
            .any(|(c, _)| *c == m.conns[2])
    );
}

#[test]
fn hub_rejects_late_wire_marker_at_s_and_preserves_accepted_retransmission() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };
    let mut hub = Hub::new(limits, Box::new(SeedRng(402)));
    let m = start_mission_hub(&mut hub, 2, 1, None);
    for slot in 0..2u8 {
        hub.receive(
            10,
            m.conns[usize::from(slot)],
            &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
        );
    }
    hub.take_out();
    // B drops -> S = 10 + 20 = 30
    hub.closed(20, m.conns[1]);
    hub.take_out();

    // Timely readmission at frame 29 (S - 1) succeeds and retransmission of frame 29 is preserved!
    let b1 = hub.connect(30).unwrap();
    hub.receive(
        30,
        b1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    hub.take_out();
    hub.receive(35, b1, &enc_lobby(&ToRelay::CaughtUp));
    hub.take_out();

    // Donor A emits legitimate marker at frame 29 (< 30)
    let mut frames_29 = vec![Frame::default(); 20];
    frames_29[19].resume = Some(1);
    let pkt_29 = frames_msg(0, 27, 10, frames_29);
    hub.receive(40, m.conns[0], &pkt_29);
    let fwd = hub.take_out();
    assert!(closed_conns(&fwd).is_empty());
    assert_eq!(hub.stats().readmitted, 1);

    // Even after B drops again, exact retransmission of previously accepted marker (0, 29, 1) is allowed!
    hub.closed(45, b1);
    hub.take_out();
    hub.receive(50, m.conns[0], &pkt_29);
    assert!(closed_conns(&hub.take_out()).is_empty());

    // Now test out-of-range marker at frame == S rejected on a fresh room
    let mut hub2 = Hub::new(limits, Box::new(SeedRng(403)));
    let m2 = start_mission_hub(&mut hub2, 2, 1, None);
    for slot in 0..2u8 {
        hub2.receive(
            10,
            m2.conns[usize::from(slot)],
            &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
        );
    }
    hub2.closed(20, m2.conns[1]);
    hub2.take_out();
    let b2 = hub2.connect(30).unwrap();
    hub2.receive(
        30,
        b2,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m2.content),
            code: m2.code.clone(),
            slot: 1,
            ticket: m2.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    hub2.receive(35, b2, &enc_lobby(&ToRelay::CaughtUp));
    hub2.take_out();
    // Donor attempts to emit marker at frame == S (30) -> MUST be rejected & closed!
    let mut late = vec![Frame::default(); 21];
    late[20].resume = Some(1);
    hub2.receive(40, m2.conns[0], &frames_msg(0, 28, 10, late));
    let out = hub2.take_out();
    assert!(closed_conns(&out).iter().any(|(c, _)| *c == m2.conns[0]));
    assert!(
        game_msgs(&out)
            .iter()
            .all(|(to, msg)| *to != b2 || !matches!(msg.body, Body::Frames { .. }))
    );
}

#[test]
fn terminal_no_marker_both_arrival_orders_and_surrender_cutoff() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Order 1: Donor sends MissionResult (ran = S = 30, <= S) FIRST, then MissionNoMarker(Terminal)
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(501)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 30, 10, vec![Frame::default(); 22]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(35, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // ran == S == 30 (tick S NEVER ran -> still eligible!)
        let report = make_report(
            &m,
            0,
            30,
            [0x71; 32],
            [0x72; 32],
            MissionResultKind::Success,
        );
        hub.receive(40, m.conns[0], &enc_lobby(&ToRelay::MissionResult(report)));
        hub.receive(
            41,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 29,
            }),
        );
        hub.take_out();

        // Catching B submits matching terminal report -> moves to terminal_conns, unanimous agreement!
        hub.receive(45, b, &enc_lobby(&ToRelay::MissionResult(report)));
        let out = lobby_msgs(&hub.take_out());
        assert!(out.iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
        }));
        assert!(out.iter().any(|(to, msg)| {
            *to == b && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
        }));
    }

    // Order 2: Donor sends MissionNoMarker(Terminal) FIRST, B sends MissionResult (held!),
    // THEN donor sends MissionResult (ran = S - 1 = 29) -> confirms & settles!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(502)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 29, 10, vec![Frame::default(); 20]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(35, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // Donor sends MissionNoMarker(Terminal) BEFORE its MissionResult
        hub.receive(
            40,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 29,
            }),
        );
        // B sends MissionResult while ask is still unresolved -> held!
        let report = make_report(
            &m,
            0,
            29,
            [0x81; 32],
            [0x82; 32],
            MissionResultKind::Success,
        );
        hub.receive(41, b, &enc_lobby(&ToRelay::MissionResult(report)));
        assert!(
            !lobby_msgs(&hub.take_out())
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(_)))
        );

        // Now donor sends MissionResult -> confirms pending Terminal no-marker & releases held vote -> settles!
        hub.receive(42, m.conns[0], &enc_lobby(&ToRelay::MissionResult(report)));
        let out = lobby_msgs(&hub.take_out());
        assert!(out.iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
        }));
        assert!(out.iter().any(|(to, msg)| {
            *to == b && matches!(msg, FromRelay::MissionDecision(d) if d.matches_report(&report))
        }));
    }

    // ran == S + 1 (31 > 30) -> actual surrender, catching conn closed & rejoin refused!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(503)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 31, 10, vec![Frame::default(); 23]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        assert!(
            lobby_msgs(&hub.take_out()).contains(&(b, FromRelay::Refused(Refusal::Surrendered)))
        );
    }
}

#[test]
fn session_mission_readmit_ask_horizon_terminal_and_flush_on_end() {
    let info = dummy_start_info(2, 30, 20);
    let instance = [0xEE; 16];
    let mut s0 = Session::new_mission(Config::new(30), info.clone(), 0, 0, [0x10; 32]).unwrap();
    let mut s1 = Session::new_mission(Config::new(30), info.clone(), 1, 0, [0x10; 32]).unwrap();
    for m in s0.poll(0) {
        s1.receive(0, &m);
    }
    for m in s1.poll(0) {
        s0.receive(0, &m);
    }
    s0.drop_slot(1, 0);
    s0.receive(
        1,
        &wire::encode(&Envelope {
            from: wire::RELAY,
            body: Body::Serve { slot: 1, on: true },
        }),
    );
    let mut sim = CounterSim::new(1);

    // next_frame starts at initial_delay == 2.
    // Ask with S = 2 (m >= S) -> immediately cancels and queues Horizon(2), no marker created!
    s0.set_mission_readmit_ask(instance, 1, 1, 2);
    let replies = s0.take_mission_no_markers();
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].kind, NoMarkerKind::Horizon);
    assert_eq!(replies[0].frame, 2);
    assert_eq!(replies[0].serve, 1);

    // Ask with S = 5 (m = 2 < 5): armed; on step, extend() creates frame 2 with resume: Some(1).
    // Calling mark_mission_terminal() AFTER frame 2 emitted MUST NOT queue MissionNoMarker,
    // and poll() MUST still flush frame 2 carrying the legitimate marker!
    s0.set_mission_readmit_ask(instance, 1, 2, 5);
    assert!(s0.take_mission_no_markers().is_empty());
    s0.step_with_save(10, &mut sim, false).unwrap();
    s0.mark_mission_terminal();
    assert!(s0.take_mission_no_markers().is_empty());
    let flushed = s0.poll(20);
    let saw_marker_2 = flushed.iter().any(|bytes| {
        matches!(
            wire::decode(bytes),
            Ok(Envelope {
                from: 0,
                body: Body::Frames(f),
            }) if f.frames.iter().enumerate().any(|(i, fr)| f.first + i as u32 == 2 && fr.resume == Some(1))
        )
    });
    assert!(
        saw_marker_2,
        "legitimate marker at frame 2 must flush on End"
    );

    // Ask arriving AFTER mark_mission_terminal() with m < S is answered immediately with Terminal!
    s0.set_mission_readmit_ask(instance, 1, 3, 20);
    let post_term = s0.take_mission_no_markers();
    assert_eq!(post_term.len(), 1);
    assert_eq!(post_term[0].kind, NoMarkerKind::Terminal);
    assert_eq!(post_term[0].frame, s0.frames_made());
    assert_eq!(post_term[0].serve, 3);

    // Duplicate serve ID never re-arms or duplicates reply
    s0.set_mission_readmit_ask(instance, 1, 3, 20);
    assert!(s0.take_mission_no_markers().is_empty());
}

#[test]
fn donor_loss_before_horizon_confirmation_does_not_latch_and_allows_timely_retry() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };
    let mut hub = Hub::new(limits, Box::new(SeedRng(601)));
    let m = start_mission_hub(&mut hub, 3, 1, None);
    for slot in 0..3u8 {
        hub.receive(
            10,
            m.conns[usize::from(slot)],
            &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
        );
    }
    // B (slot 1) drops -> frozen S = 10 + 20 = 30
    hub.closed(20, m.conns[1]);
    hub.take_out();

    // B reconnects with donor A (slot 0) and sends CaughtUp -> MissionReadmitAsk sent to A
    let b1 = hub.connect(30).unwrap();
    hub.receive(
        30,
        b1,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    hub.receive(35, b1, &enc_lobby(&ToRelay::CaughtUp));
    hub.take_out();

    // Donor A departs BEFORE confirming Horizon -> rejoin closes, latch NOT set!
    hub.closed(40, m.conns[0]);
    let dep_out = hub.take_out();
    assert!(closed_conns(&dep_out).iter().any(|(c, _)| *c == b1));

    // B retries with donor C (slot 2) whose next frame is 29 (S - 1) -> timely readmission succeeds!
    let b2 = hub.connect(50).unwrap();
    hub.receive(
        50,
        b2,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(2),
                veto: false,
            }),
        }),
    );
    hub.take_out();
    hub.receive(55, b2, &enc_lobby(&ToRelay::CaughtUp));
    let ask_c = lobby_msgs(&hub.take_out());
    assert!(ask_c.iter().any(|(to, msg)| {
        *to == m.conns[2]
            && matches!(
                msg,
                FromRelay::MissionReadmitAsk {
                    slot: 1,
                    surrender_at: 30,
                    ..
                }
            )
    }));

    // C emits legitimate marker at frame 29 (< 30) -> B is readmitted cleanly!
    let mut frames = vec![Frame::default(); 20];
    frames[19].resume = Some(1);
    hub.receive(60, m.conns[2], &frames_msg(2, 27, 10, frames));
    let fwd = hub.take_out();
    assert!(closed_conns(&fwd).is_empty());
    assert_eq!(hub.stats().readmitted, 1);
}

// ---------------------------------------------------------------------------
// 5. CR1-A regressions: grace expiry during no-marker confirmation, stale
//    lone/WebRTC kept, dropped self-report > S, and terminal_conns tick check
// ---------------------------------------------------------------------------

#[test]
fn held_terminal_report_with_pending_no_marker_refuses_grace_expired_slot() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Case A (2-human): B holds a report at ran == S while pending_terminal_no_marker is set,
    // then donor A reports ran > S -> after_forward runs BEFORE confirm_mission_no_marker,
    // refuses the grace-expired slot, closes catching_conn, and latches failure (NOT Success).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(701)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 29, 10, vec![Frame::default(); 20]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(35, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // Donor sends MissionNoMarker(Terminal) before its MissionResult, and B's report is held.
        hub.receive(
            40,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 31,
            }),
        );
        let held_report = make_report(
            &m,
            0,
            30,
            [0x91; 32],
            [0x92; 32],
            MissionResultKind::Success,
        );
        hub.receive(41, b, &enc_lobby(&ToRelay::MissionResult(held_report)));
        assert!(
            !lobby_msgs(&hub.take_out())
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(_)))
        );

        // Donor now reports ran = 31 > S = 30 -> must close B, send Serve off, and latch failure!
        let donor_report = make_report(
            &m,
            0,
            31,
            [0x93; 32],
            [0x94; 32],
            MissionResultKind::Success,
        );
        hub.receive(
            42,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(donor_report)),
        );
        let out = hub.take_out();
        let lmsgs = lobby_msgs(&out);
        let gmsgs = game_msgs(&out);
        let closed = closed_conns(&out);
        assert!(
            closed
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period")),
            "catching conn must be closed for grace expiry: {closed:?}"
        );
        assert!(gmsgs.iter().any(|(to, e)| {
            *to == m.conns[0]
                && e.from == wire::RELAY
                && e.body == Body::Serve { slot: 1, on: false }
        }));
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "must never settle unanimous Success after grace expiry: {lmsgs:?}"
        );
        assert!(lmsgs.iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));

        // Subsequent rejoin by B is refused as Surrendered.
        let b2 = hub.connect(50).unwrap();
        hub.receive(
            50,
            b2,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(2),
                    veto: false,
                }),
            }),
        );
        assert!(
            lobby_msgs(&hub.take_out()).contains(&(b2, FromRelay::Refused(Refusal::Surrendered)))
        );
    }

    // Case B (3-human): directly exercises confirm_mission_no_marker's expiry check while
    // r.donor_ran <= S (so after_forward keeps rejoin alive waiting on donor) and max_ran > S.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(702)));
        let m = start_mission_hub(&mut hub, 3, 1, None);
        for slot in 0..3u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 28, 10, vec![Frame::default(); 22]),
        );
        hub.receive(
            25,
            m.conns[2],
            &frames_msg(2, 28, 10, vec![Frame::default(); 22]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(35, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // Donor A sends MissionNoMarker(Terminal), B submits held report at ran == 30 (<= S).
        hub.receive(
            40,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 29,
            }),
        );
        let report_30 = make_report(
            &m,
            0,
            30,
            [0xA1; 32],
            [0xA2; 32],
            MissionResultKind::Success,
        );
        hub.receive(41, b, &enc_lobby(&ToRelay::MissionResult(report_30)));
        hub.take_out();

        // Peer C advances max_ran to 31 (> S = 30) while donor A's donor_ran stays 28 (<= S).
        hub.receive(42, m.conns[2], &frames_msg(2, 31, 32, vec![]));
        let c_out = hub.take_out();
        assert!(
            closed_conns(&c_out).is_empty(),
            "after_forward must wait on asked donor while donor_ran <= S"
        );

        // Donor A now sends MissionResult(ran = 30) -> after_forward still sees donor_ran <= S,
        // so confirm_mission_no_marker itself MUST detect g.surrendered(1), refuse B's held vote,
        // close B, send Serve off, and latch failure!
        hub.receive(
            43,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_30)),
        );
        let out = hub.take_out();
        let lmsgs = lobby_msgs(&out);
        let gmsgs = game_msgs(&out);
        let closed = closed_conns(&out);
        assert!(
            closed
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period")),
            "confirm_mission_no_marker must close catching conn: {closed:?}"
        );
        assert!(gmsgs.iter().any(|(to, e)| {
            *to == m.conns[0]
                && e.from == wire::RELAY
                && e.body == Body::Serve { slot: 1, on: false }
        }));
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "confirm_mission_no_marker must never grant credit after surrender: {lmsgs:?}"
        );
        assert!(lmsgs.iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));
    }

    // Case C (3-human): confirm_mission_no_marker with NO held report when catching_conn is
    // present and g.surrendered(slot) is true also clears rejoin, closes B, and latches failure.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(703)));
        let m = start_mission_hub(&mut hub, 3, 1, None);
        for slot in 0..3u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 28, 10, vec![Frame::default(); 22]),
        );
        hub.receive(
            25,
            m.conns[2],
            &frames_msg(2, 28, 10, vec![Frame::default(); 22]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(35, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // Peer C advances max_ran > S while donor A's donor_ran stays <= S.
        hub.receive(40, m.conns[2], &frames_msg(2, 31, 32, vec![]));
        hub.take_out();

        // Donor A sends Horizon(30) with NO held report from B -> confirm_mission_no_marker
        // sees catching_conn + g.surrendered(1), closes B, sends Serve off, latches failure.
        hub.receive(
            41,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Horizon,
                frame: 30,
            }),
        );
        let out = hub.take_out();
        assert!(
            closed_conns(&out)
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period"))
        );
        assert!(game_msgs(&out).iter().any(|(to, e)| {
            *to == m.conns[0]
                && e.from == wire::RELAY
                && e.body == Body::Serve { slot: 1, on: false }
        }));
        assert!(lobby_msgs(&out).iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));
    }
}

#[test]
fn lone_live_peer_stale_kept_and_dropped_self_report_refuse_grace_expired_credit() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Case A: Lone live peer finishes at ran > S before resend_ms (stale kept <= S).
    // Advancing kept & max_ran from lone live peer's MissionResult expires catching B!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(711)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30
        // Donor A has stale kept == 20 <= S (has not sent Frames past tick 20 yet).
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 18, 10, vec![Frame::default(); 10]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.take_out();

        // Lone live peer A reports ran = 35 > S = 30 despite stale kept == 20!
        let report_35 = make_report(
            &m,
            0,
            35,
            [0xB1; 32],
            [0xB2; 32],
            MissionResultKind::Success,
        );
        hub.receive(
            40,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_35)),
        );
        let out = hub.take_out();
        assert_eq!(hub.kept(&m.code, 0), Some(35));
        assert!(
            closed_conns(&out)
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period"))
        );
        assert!(game_msgs(&out).iter().any(|(to, e)| {
            *to == m.conns[0]
                && e.from == wire::RELAY
                && e.body == Body::Serve { slot: 1, on: false }
        }));
        assert!(lobby_msgs(&out).iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));

        let b2 = hub.connect(50).unwrap();
        hub.receive(
            50,
            b2,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(2),
                    veto: false,
                }),
            }),
        );
        assert!(
            lobby_msgs(&hub.take_out()).contains(&(b2, FromRelay::Refused(Refusal::Surrendered)))
        );
    }

    // Case B: Dropped peer self-reporting report.ran > S is immediately refused for
    // non-asked Catching { asked: false } and Terminal roles.
    for (seed, enter_terminal_first) in [(712u64, false), (714u64, true)] {
        let mut hub = Hub::new(limits, Box::new(SeedRng(seed)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30; max_ran remains 8 <= 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.take_out();

        if enter_terminal_first {
            // Move B into terminal_conns with a <= S report first, then self-report ran > S.
            let report_30 = make_report(
                &m,
                0,
                30,
                [0xC1; 32],
                [0xC2; 32],
                MissionResultKind::Success,
            );
            hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(report_30)));
            hub.take_out();
        }

        let report_31 = make_report(
            &m,
            0,
            31,
            [0xC3; 32],
            [0xC4; 32],
            MissionResultKind::Success,
        );
        hub.receive(40, b, &enc_lobby(&ToRelay::MissionResult(report_31)));
        let out = hub.take_out();
        let lmsgs = lobby_msgs(&out);
        assert!(
            closed_conns(&out)
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period")),
            "seed={seed}: dropped peer self-reporting ran > S must be closed"
        );
        if !enter_terminal_first {
            assert!(game_msgs(&out).iter().any(|(to, e)| {
                *to == m.conns[0]
                    && e.from == wire::RELAY
                    && e.body == Body::Serve { slot: 1, on: false }
            }));
        }
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "seed={seed}: must never grant Success credit"
        );
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "seed={seed}: must latch failure decision"
        );

        let b2 = hub.connect(50).unwrap();
        hub.receive(
            50,
            b2,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(2),
                    veto: false,
                }),
            }),
        );
        assert!(
            lobby_msgs(&hub.take_out()).contains(&(b2, FromRelay::Refused(Refusal::Surrendered))),
            "seed={seed}: slot must be marked surrendered"
        );
    }

    // Case C: Multiple live peers with stale relay kept (direct-WebRTC lag): once all live peers
    // report ran > S, max_ran advances to min_live_reported_ran and expires dropped slot B!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(715)));
        let m = start_mission_hub(&mut hub, 3, 1, None);
        for slot in 0..3u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30; kept[0] = kept[2] = 10 (stale)
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.take_out();

        let report_35 = make_report(
            &m,
            0,
            35,
            [0xD1; 32],
            [0xD2; 32],
            MissionResultKind::Success,
        );
        // Only A has reported so far -> C has not reported yet, so B stays open.
        hub.receive(
            40,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_35)),
        );
        assert!(closed_conns(&hub.take_out()).is_empty());

        // C also reports ran = 35 -> all live peers reported, min_live_reported_ran = 35 > S!
        hub.receive(
            41,
            m.conns[2],
            &enc_lobby(&ToRelay::MissionResult(report_35)),
        );
        let out = hub.take_out();
        assert!(
            closed_conns(&out)
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period"))
        );
        assert!(lobby_msgs(&out).iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));
    }
}

#[test]
fn three_human_tick_does_not_treat_terminal_conn_as_other_away() {
    let limits = Limits {
        rejoin_ms: 5_000,
        silent_ms: 60_000,
        ..Limits::default()
    };
    let mut hub = Hub::new(limits, Box::new(SeedRng(721)));
    let m = start_mission_hub(&mut hub, 3, 1, None);
    for slot in 0..3u8 {
        hub.receive(
            10,
            m.conns[usize::from(slot)],
            &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
        );
    }
    // Both B (slot 1) and C (slot 2) drop.
    hub.closed(20, m.conns[1]);
    hub.closed(20, m.conns[2]);
    hub.take_out();

    // C reconnects and submits a valid terminal report (<= S), moving into terminal_conns[2].
    let c_term = hub.connect(30).unwrap();
    hub.receive(
        30,
        c_term,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 2,
            ticket: m.begins[2].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    let report = make_report(
        &m,
        0,
        10,
        [0xE1; 32],
        [0xE2; 32],
        MissionResultKind::Success,
    );
    hub.receive(35, c_term, &enc_lobby(&ToRelay::MissionResult(report)));
    hub.take_out();

    // B now begins a slow rejoin with deadline = 40 + 5_000 = 5_040.
    let b_slow = hub.connect(40).unwrap();
    hub.receive(
        40,
        b_slow,
        &enc_lobby(&ToRelay::Rejoin {
            content: Some(m.content),
            code: m.code.clone(),
            slot: 1,
            ticket: m.begins[1].ticket,
            build: "build-v22".into(),
            rules_hash: "rules-1".into(),
            mission: Some(MissionRejoin {
                prior_gen: Some(1),
                veto: false,
            }),
        }),
    );
    hub.take_out();

    // Past B's rejoin deadline: A is live and C is connected in terminal_conns -> other_away is false!
    hub.heard(5_100, m.conns[0]);
    hub.heard(5_100, c_term);
    hub.heard(5_100, b_slow);
    hub.tick(5_100);
    assert!(
        closed_conns(&hub.take_out()).is_empty(),
        "connected terminal_conns slot C must not be treated as other_away"
    );

    // Once C actually disconnects from terminal_conns, C IS away and tick times out B's stalled rejoin.
    hub.closed(5_200, c_term);
    hub.take_out();
    hub.tick(5_300);
    assert!(
        closed_conns(&hub.take_out())
            .iter()
            .any(|(c, why)| *c == b_slow && why.contains("rejoin timed out")),
        "disconnecting C must restore other_away so stalled rejoin times out"
    );
}

/// `#631` CR2-A P1 #1 + P2 #1:
/// 1. A `Role::Catching { asked: true }` vote with `ran > S` must hold without
///    cancelling `g.rejoin` so an innocent donor's in-flight timely marker `m < S`
///    is accepted cleanly instead of kicking the donor.
/// 2. If the donor instead resolves the ask with `MissionNoMarker`, the held
///    `ran > S` vote is refused, B is closed, and failure is latched.
/// 3. If the catching peer disconnected (`r.conn == None`) while `asked == true`
///    and another live peer advanced `max_ran > S`, confirming `MissionNoMarker`
///    immediately latches and broadcasts failure to live peers.
#[test]
fn catching_asked_vote_holds_until_ask_resolves_and_absent_expiry_latches_failure() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Subcase 1: Catching { asked: true } sends MissionResult(ran = 31 > S = 30)
    // while donor A's timely marker at frame 29 < 30 is in flight.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(801)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 10 + 20 = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // Hostile/desynced B sends ran = 31 > S while ask is unresolved.
        let early_vote = make_report(
            &m,
            0,
            31,
            [0xE1; 32],
            [0xE2; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(early_vote)));
        let out_vote = hub.take_out();
        assert!(
            closed_conns(&out_vote).is_empty(),
            "asked: true vote must hold rather than cancelling g.rejoin"
        );
        assert!(
            !game_msgs(&out_vote).iter().any(|(_, e)| {
                e.from == wire::RELAY && e.body == Body::Serve { slot: 1, on: false }
            }),
            "must not send Serve(false) while ask is still in flight"
        );

        // Donor A's legitimate timely marker at frame 29 < S arrives -> MUST NOT kick donor A!
        let mut timely = vec![Frame::default(); 20];
        timely[19].resume = Some(1); // frame 10 + 19 = 29 < 30
        hub.receive(36, m.conns[0], &frames_msg(0, 27, 10, timely));
        let out_marker = hub.take_out();
        assert!(
            closed_conns(&out_marker).is_empty(),
            "innocent donor A must NOT be kicked when its requested timely marker arrives"
        );
    }

    // Subcase 2: Catching { asked: true } sends ran = 31 > S, then donor sends MissionNoMarker(Horizon, 30).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(802)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        let held_vote = make_report(
            &m,
            0,
            31,
            [0xE3; 32],
            [0xE4; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(held_vote)));
        assert!(closed_conns(&hub.take_out()).is_empty());

        hub.receive(
            36,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Horizon,
                frame: 30,
            }),
        );
        let out = hub.take_out();
        assert!(
            closed_conns(&out)
                .iter()
                .any(|(c, why)| *c == b && why.contains("grace period")),
            "confirm_mission_no_marker must refuse held ran > S vote and close B"
        );
        assert!(lobby_msgs(&out).iter().any(|(to, msg)| {
            *to == m.conns[0]
                && matches!(
                    msg,
                    FromRelay::MissionDecision(MissionDecision {
                        agreed: None,
                        reason: Some(_),
                        ..
                    })
                )
        }));
    }

    // Subcase 3 (CR2-A P2 #1): 3 humans A, B, C; B disconnects while asked == true,
    // C advances max_ran > S while donor A has donor_ran <= S; donor A sends MissionNoMarker
    // -> immediately latches and broadcasts failure to live peers A and C.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(803)));
        let m = start_mission_hub(&mut hub, 3, 1, None);
        for slot in 0..3u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // B drops; S = 30
        // Donor A stays at donor_ran = 28 <= S, while kept[0] = 32 allows C to advance max_ran = 31.
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 28, 10, vec![Frame::default(); 22]),
        );
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // B disconnects while asked == true -> r.conn becomes None.
        hub.closed(34, b);
        hub.take_out();

        // Live peer C advances max_ran = 31 > S = 30 while donor A is still at 28 <= S.
        hub.receive(
            36,
            m.conns[2],
            &frames_msg(2, 31, 10, vec![Frame::default(); 23]),
        );
        hub.take_out();

        // Donor A confirms Horizon -> must immediately latch & broadcast failure to A and C!
        hub.receive(
            38,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Horizon,
                frame: 30,
            }),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        for live in [m.conns[0], m.conns[2]] {
            assert!(
                lmsgs.iter().any(|(to, msg)| {
                    *to == live
                        && matches!(
                            msg,
                            FromRelay::MissionDecision(MissionDecision {
                                agreed: None,
                                reason: Some(_),
                                ..
                            })
                        )
                }),
                "live peer {live:?} must receive failure decision on absent-slot expiry confirmation"
            );
        }
    }
}

/// `#631` CR3-A P1 #1 + P2 #1:
/// 1. Catching `asked: true` submits valid `<= S` vote then disconnects before
///    `MissionNoMarker(Terminal)` (and before a flushed timely marker `n < S`)
///    -> surviving peer still receives unanimous `MissionDecision(Success)`.
/// 2. Catching `asked: true` submits `ran > S` vote then disconnects before
///    `MissionNoMarker(Horizon)` -> Hub still marks surrendered and latches failure.
/// 3. Resolving a held vote via `MissionNoMarker` after the 120 s deadline must
///    expire at ingress rather than granting `MissionDecision(Success)`.
#[test]
fn held_vote_survives_catching_disconnect_and_respects_ingress_deadline() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Case 1: Valid <= S held vote survives B's disconnect before MissionNoMarker(Terminal).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(901)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        let agreed_report = make_report(
            &m,
            0,
            25,
            [0xF1; 32],
            [0xF2; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(agreed_report)));
        hub.closed(35, b); // B disconnects before ask resolves
        hub.take_out();

        hub.receive(
            36,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(agreed_report)),
        );
        hub.receive(
            38,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 26,
            }),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: Some(_),
                            ..
                        })
                    )
            }),
            "surviving peer A must receive unanimous MissionDecision(Success) when B's valid held vote survives disconnect"
        );
    }

    // Case 2: Valid <= S held vote survives B's disconnect before donor's flushed timely marker n < S.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(902)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        let agreed_report = make_report(
            &m,
            0,
            25,
            [0xF3; 32],
            [0xF4; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(agreed_report)));
        hub.closed(35, b); // B disconnects before timely marker arrives
        hub.take_out();

        hub.receive(
            36,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(agreed_report)),
        );
        hub.take_out();
        let mut timely = vec![Frame::default(); 16];
        timely[15].resume = Some(1); // frame 25 < 30
        hub.receive(38, m.conns[0], &frames_msg(0, 25, 10, timely));
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: Some(_),
                            ..
                        })
                    )
            }),
            "surviving peer A must receive unanimous MissionDecision(Success) when B's held vote resolves via timely marker after disconnect"
        );
    }

    // Case 3: Deferred ran > S held vote is NOT erased when B disconnects before MissionNoMarker(Horizon).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(903)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        let late_report = make_report(
            &m,
            0,
            31,
            [0xF5; 32],
            [0xF6; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(late_report)));
        hub.closed(35, b); // B disconnects before MissionNoMarker(Horizon)
        hub.take_out();

        hub.receive(
            36,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Horizon,
                frame: 30,
            }),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "deferred ran > S held vote must still latch failure when B disconnected before MissionNoMarker"
        );
        // Subsequent rejoin by B must be refused as Surrendered.
        let b2 = hub.connect(40).unwrap();
        hub.receive(
            40,
            b2,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(2),
                    veto: false,
                }),
            }),
        );
        assert!(
            lobby_msgs(&hub.take_out()).contains(&(b2, FromRelay::Refused(Refusal::Surrendered)))
        );
    }

    // Case 4 (CR3-A P2 #1): Resolving a held vote via MissionNoMarker at/past the 120 s
    // deadline expires at ingress instead of granting MissionDecision(Success).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(904)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let serve = lobby_msgs(&hub.take_out())
            .into_iter()
            .find_map(|(_, msg)| match msg {
                FromRelay::Serving { slot: 1, serve } => Some(serve),
                _ => None,
            })
            .unwrap();
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        let agreed_report = make_report(
            &m,
            0,
            25,
            [0xF7; 32],
            [0xF8; 32],
            MissionResultKind::Success,
        );
        // Donor A reports at t = 1_000 -> deadline = 1_000 + 120_000 = 121_000.
        hub.receive(
            1_000,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(agreed_report)),
        );
        hub.receive(
            50_000,
            b,
            &enc_lobby(&ToRelay::MissionResult(agreed_report)),
        );
        hub.take_out();

        // Donor sends MissionNoMarker(Terminal) at t = 121_000 (past deadline) before Hub::tick!
        hub.receive(
            1_000 + MISSION_DECISION_TIMEOUT_MS,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionNoMarker {
                instance: m.instance,
                slot: 1,
                serve,
                kind: NoMarkerKind::Terminal,
                frame: 26,
            }),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "expired 120 s deadline must never grant MissionDecision(Success) at MissionNoMarker ingress"
        );
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "ingress deadline expiry must broadcast failure decision"
        );
    }
}

/// `#631` CR4-A P1 #1:
/// 1. `after_forward`'s `None` arm (timely marker `n < old_S` after catching
///    disconnect) checks `surrendered || held.ran > new_S` after `freeze_drop`
///    and refuses a post-surrender held vote, marking surrendered and latching failure.
/// 2. `record_mission_vote`'s `all_agreed` settlement refuses to grant `Success`
///    when a dropped human slot with a previously stored vote has surrendered
///    (`g.surrendered(slot)` or `report.ran > surrender_at`).
#[test]
fn after_forward_and_all_agreed_refuse_surrendered_dropped_human_credit() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Case 1: after_forward None arm refuses held report.ran > new_S.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(951)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // old_S = 10 + 20 = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        hub.receive(32, b, &enc_lobby(&ToRelay::CaughtUp));
        hub.take_out();

        // B submits ran = 80 (> new_S = 76) while asked == true, then disconnects.
        let report_80 = make_report(
            &m,
            0,
            80,
            [0xA1; 32],
            [0xA2; 32],
            MissionResultKind::Success,
        );
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(report_80)));
        hub.closed(35, b);
        hub.take_out();

        // Donor A emits timely marker at frame 25 < 30 -> gap = max_delay (30) + 1 = 31,
        // so from = 56 and new_S = 56 + 20 = 76 < 80!
        let mut timely = vec![Frame::default(); 16];
        timely[15].resume = Some(1);
        hub.receive(38, m.conns[0], &frames_msg(0, 25, 10, timely));
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "after_forward None arm must latch failure when held report.ran > new_S"
        );
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "must never grant Success"
        );
    }

    // Case 2: Early live vote from B, then B disconnects and surrenders -> A's matching vote
    // must NOT settle MissionDecision(Success).
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(952)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        let report_60 = make_report(
            &m,
            0,
            60,
            [0xA3; 32],
            [0xA4; 32],
            MissionResultKind::Success,
        );
        // B submits report_60 while still live, then disconnects (S = 10 + 20 = 30).
        hub.receive(
            15,
            m.conns[1],
            &enc_lobby(&ToRelay::MissionResult(report_60)),
        );
        hub.closed(20, m.conns[1]);
        hub.take_out();

        // Donor A plays past S = 30 and submits matching report_60 -> must settle failure!
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 35, 10, vec![Frame::default(); 26]),
        );
        hub.take_out();
        hub.receive(
            30,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_60)),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "all_agreed must never grant Success when dropped human slot B already surrendered"
        );
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "all_agreed must latch failure for surrendered dropped slot"
        );
    }

    // Case 3: B submits report_30 via terminal_conns then disconnects; live A advances
    // max_ran = 31 > S = 30 and then submits report_30 -> must NOT settle Success!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(953)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30
        hub.take_out();

        let b = hub.connect(30).unwrap();
        hub.receive(
            30,
            b,
            &enc_lobby(&ToRelay::Rejoin {
                content: Some(m.content),
                code: m.code.clone(),
                slot: 1,
                ticket: m.begins[1].ticket,
                build: "build-v22".into(),
                rules_hash: "rules-1".into(),
                mission: Some(MissionRejoin {
                    prior_gen: Some(1),
                    veto: false,
                }),
            }),
        );
        let report_30 = make_report(
            &m,
            0,
            30,
            [0xA5; 32],
            [0xA6; 32],
            MissionResultKind::Success,
        );
        // B submits valid report_30 into terminal_conns[1] then disconnects.
        hub.receive(34, b, &enc_lobby(&ToRelay::MissionResult(report_30)));
        hub.closed(35, b);
        hub.take_out();

        // A advances past S = 30 (max_ran = 31 > 30 -> g.surrendered(1) == true) then submits report_30.
        hub.receive(
            40,
            m.conns[0],
            &frames_msg(0, 31, 10, vec![Frame::default(); 23]),
        );
        hub.take_out();
        hub.receive(
            45,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_30)),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            !lmsgs
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "all_agreed must refuse Success after max_ran crossed S following terminal_conn disconnect"
        );
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "must latch failure decision"
        );
    }
}

/// `#631` CR5-A P1 #1 & P2 #1:
/// 1. An active WebRTC drop round (`g.rounds`) defers `all_agreed` settlement
///    until `Body::Held` reveals the dropped slot's true `kept` and `S`:
///    - If `report.ran > S`, Hub latches failure once the round finishes (never
///      settling `Success` while the round is open).
///    - If honest direct-link `Body::Held` frames raise `kept` so `report.ran <= S`,
///      Hub settles `Success` once the round finishes.
/// 2. When a dropped non-voting human slot has already permanently surrendered,
///    a surviving live peer's vote immediately latches failure without waiting
///    the full 120 s timeout.
#[test]
fn webrtc_drop_round_defers_mission_settlement_and_surrendered_non_voter_fails_promptly() {
    let limits = Limits {
        grace_ms: 1320, // grace_ticks = 20 at setup speed 2 (period 66ms)
        ..Limits::default()
    };

    // Case 1: Signalled drop round with ran > S must defer while open and fail on Held.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(961)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        // Mark A <-> B as signalled so disconnecting B opens a WebRTC drop round.
        hub.receive(
            12,
            m.conns[0],
            &enc_lobby(&ToRelay::Signal {
                to: 1,
                attempt: 1,
                signal: Signal::Offer("v=0\r\n".into()),
            }),
        );
        hub.take_out();

        let report_60 = make_report(
            &m,
            0,
            60,
            [0xB1; 32],
            [0xB2; 32],
            MissionResultKind::Success,
        );
        hub.receive(
            15,
            m.conns[1],
            &enc_lobby(&ToRelay::MissionResult(report_60)),
        );
        hub.closed(20, m.conns[1]);
        hub.take_out();

        // A sends matching vote BEFORE answering Body::Held.
        hub.receive(
            22,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_60)),
        );
        let while_open = lobby_msgs(&hub.take_out());
        assert!(
            !while_open
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(_))),
            "all_agreed must defer settlement while a human WebRTC drop round is still open"
        );

        // A answers Body::Held with 0 extra frames -> kept[1] = 10, S = 30 < 60.
        let held = wire::encode(&Envelope {
            from: 0,
            body: Body::Held {
                slot: 1,
                first: 10,
                frames: Vec::new(),
                last: true,
            },
        });
        hub.receive(25, m.conns[0], &held);
        let after_held = lobby_msgs(&hub.take_out());
        assert!(
            !after_held
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(d) if d.agreed.is_some())),
            "must never grant Success when drop round reveals ran > S"
        );
        assert!(
            after_held.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "finishing the drop round must immediately latch failure when ran > S"
        );
    }

    // Case 2: Honest direct-link frames in Body::Held raise kept[1] so ran <= S -> Success!
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(962)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.receive(
            12,
            m.conns[0],
            &enc_lobby(&ToRelay::Signal {
                to: 1,
                attempt: 1,
                signal: Signal::Offer("v=0\r\n".into()),
            }),
        );
        hub.take_out();

        // Relay only saw kept[1] = 10 (initial S = 30 < 40), but B sent frames 10..40
        // over WebRTC direct link before voting ran = 40 and disconnecting.
        let report_40 = make_report(
            &m,
            0,
            40,
            [0xB3; 32],
            [0xB4; 32],
            MissionResultKind::Success,
        );
        hub.receive(
            15,
            m.conns[1],
            &enc_lobby(&ToRelay::MissionResult(report_40)),
        );
        hub.closed(20, m.conns[1]);
        hub.take_out();

        hub.receive(
            22,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_40)),
        );
        let while_open = lobby_msgs(&hub.take_out());
        assert!(
            !while_open
                .iter()
                .any(|(_, msg)| matches!(msg, FromRelay::MissionDecision(_))),
            "must defer until Body::Held reveals direct-link frames"
        );

        let held = wire::encode(&Envelope {
            from: 0,
            body: Body::Held {
                slot: 1,
                first: 10,
                frames: vec![Frame::default(); 30],
                last: true,
            },
        });
        hub.receive(25, m.conns[0], &held);
        let after_held = lobby_msgs(&hub.take_out());
        assert!(
            after_held.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: Some(MissionAgreed {
                                ran: 40,
                                result: MissionResultKind::Success,
                                ..
                            }),
                            reason: None,
                            ..
                        })
                    )
            }),
            "honest direct-link Body::Held raising kept so ran <= S must settle Success"
        );
    }

    // Case 3 (P2 #1): Dropped non-voting human slot B already surrendered ->
    // surviving live peer A's vote immediately latches failure without waiting 120s.
    {
        let mut hub = Hub::new(limits, Box::new(SeedRng(963)));
        let m = start_mission_hub(&mut hub, 2, 1, None);
        for slot in 0..2u8 {
            hub.receive(
                10,
                m.conns[usize::from(slot)],
                &frames_msg(slot, 8, 0, vec![Frame::default(); 10]),
            );
        }
        hub.closed(20, m.conns[1]); // S = 30; B never voted
        hub.take_out();

        // A advances past S = 30 and votes Success.
        hub.receive(
            25,
            m.conns[0],
            &frames_msg(0, 35, 10, vec![Frame::default(); 26]),
        );
        hub.take_out();
        let report_35 = make_report(
            &m,
            0,
            35,
            [0xB5; 32],
            [0xB6; 32],
            MissionResultKind::Success,
        );
        hub.receive(
            30,
            m.conns[0],
            &enc_lobby(&ToRelay::MissionResult(report_35)),
        );
        let lmsgs = lobby_msgs(&hub.take_out());
        assert!(
            lmsgs.iter().any(|(to, msg)| {
                *to == m.conns[0]
                    && matches!(
                        msg,
                        FromRelay::MissionDecision(MissionDecision {
                            agreed: None,
                            reason: Some(_),
                            ..
                        })
                    )
            }),
            "surviving live peer must receive immediate failure when non-voting dropped slot already surrendered"
        );
    }
}
