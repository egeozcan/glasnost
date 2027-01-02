//! Offline tests of the mixer on synthetic entries and samples (S-0701
//! claims 5 to 15, Formulas F2 to F4).

use super::*;
use crate::catalog::{EntryId, FULL, Priority, SoundEntry};
use glasnost_sim::rng::Rng;
use glasnost_sim::world::Pos;
use std::sync::Arc;

const RATE: u32 = 8000;

fn clip(frames: usize, v: i16) -> Arc<Clip> {
    Arc::new(Clip {
        sample_rate: RATE,
        channels: 1,
        samples: vec![v; frames],
    })
}

fn entry() -> SoundEntry {
    SoundEntry::new("TEST", &["a"])
}

fn prep_with(id: u32, e: SoundEntry, clips: Vec<Arc<Clip>>) -> Prepared {
    Prepared {
        id: EntryId(id),
        entry: Arc::new(e),
        clips,
    }
}

fn prep(id: u32, e: SoundEntry, n: usize) -> Prepared {
    prep_with(id, e, (0..n).map(|_| clip(RATE as usize, 1000)).collect())
}

fn mixer() -> Mixer {
    Mixer::new(RATE, 7, MixQuirks::default())
}

fn view(origin: (i32, i32)) -> View {
    View {
        origin,
        size: (800, 600),
        project: flat,
    }
}

fn at(x: i32, y: i32) -> Pos {
    Pos::new(x, y, 0)
}

/// Renders `frames` stereo frames.
fn render(m: &mut Mixer, frames: usize) -> Vec<i16> {
    let mut b = vec![0i16; frames * 2];
    m.render(&mut b);
    b
}

fn nonzero_left(b: &[i16]) -> usize {
    b.chunks(2).filter(|f| f[0] != 0).count()
}

// spec: S-0701 claim 5 (a screen sound: the entry's level, centre pan, wherever the view is)
#[test]
fn screen_sound_full_level_centre_pan() {
    let mut m = mixer();
    let id = m.request(prep(0, entry(), 1), Where::Screen, FULL).unwrap();
    assert_eq!(m.placement(id), Some((FULL, CENTRE)));
    m.set_view(view((100_000, 100_000)));
    assert!(m.service(0));
    assert!(m.is_playing(id));
}

// spec: S-0701 claim 6 and F2 (edge distance, vertical counted double, linear fade over 60 px per cell)
#[test]
fn positional_level_and_pan() {
    let v = view((0, 0));
    let e = entry(); // range 10: R = 600 px
    // Inside the view: full level; the right edge pans to 12288.
    assert_eq!(place(&e, &v, at(400, 300)), Some((FULL, CENTRE)));
    assert_eq!(place(&e, &v, at(800, 300)), Some((FULL, 12288)));
    // 300 px right of the view: half level; δ = 700 px, pan 700 × 8192 / 800 + 8192.
    assert_eq!(place(&e, &v, at(1100, 300)), Some((8192, 15360)));
    // 150 px below the view counts as 300: half level.
    assert_eq!(place(&e, &v, at(400, 750)).map(|p| p.0), Some(8192));
    // At the range: silent; 1 px inside it: L below 0.05, silent.
    assert_eq!(place(&e, &v, at(1400, 300)), None);
    assert_eq!(place(&e, &v, at(1399, 300)), None);
    // Just above 0.05 of the range (31 px inside it) is heard; exactly
    // 0.05 is stored toward zero in single precision and is not.
    assert!(place(&e, &v, at(1369, 300)).is_some());
    assert_eq!(place(&e, &v, at(1370, 300)), None);
}

// spec: S-0701 claim 6 and F2 (local: distance from the view centre; global: at least the minimum level)
#[test]
fn local_and_global_placement() {
    let v = view((0, 0));
    let mut local = entry();
    local.placement.local = true;
    assert_eq!(place(&local, &v, at(400, 300)).map(|p| p.0), Some(FULL));
    assert_eq!(place(&local, &v, at(700, 300)).map(|p| p.0), Some(8192));
    // Vertical doubled from the centre: 150 px counts as 300.
    assert_eq!(place(&local, &v, at(400, 450)).map(|p| p.0), Some(8192));
    let mut global = entry();
    global.placement.global = true;
    let floor = (f64::from(global.min_level) * f64::from(FULL)) as i32;
    assert_eq!(
        place(&global, &v, at(100_000, 300)).map(|p| p.0),
        Some(floor)
    );
}

// spec: S-0701 claim 6 (below 0.05 a sound is not started and takes none of claim 13's draws)
#[test]
fn out_of_range_takes_no_draws() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.fshift = (-10, 10);
    e.vshift = 20;
    let before = m.rng().clone();
    assert_eq!(
        m.request(prep(0, e, 1), Where::Fixed(at(5000, 300)), FULL),
        Err(Refused::OutOfRange)
    );
    m.service(0);
    assert_eq!(m.rng(), &before);
}

// spec: S-0701 claim 7 (direct requests keep their placement; follow-placed ones are placed again at passes)
#[test]
fn fixed_keeps_placement_follow_is_replaced() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let fixed = m
        .request(prep(0, entry(), 1), Where::Fixed(at(1100, 300)), FULL)
        .unwrap();
    let follow = m
        .request(prep(1, entry(), 1), Where::Follow(at(1100, 300)), FULL)
        .unwrap();
    m.service(0);
    m.set_view(view((300, 0)));
    m.service(100);
    assert_eq!(m.placement(fixed), Some((8192, 15360)));
    assert_eq!(m.placement(follow).map(|p| p.0), Some(FULL));
    // Scrolled away: the follow-placed one-shot stops and is not restarted.
    m.set_view(view((100_000, 0)));
    m.service(200);
    assert!(!m.is_alive(follow));
    m.set_view(view((0, 0)));
    m.service(300);
    assert!(!m.is_alive(follow));
    assert!(m.is_playing(fixed));
}

// spec: S-0701 claim 7 (attached sounds are placed again when the anchor moves; an indefinite loop restarts when audible again)
#[test]
fn attached_loop_dormant_and_restart() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.control.looped = true;
    let id = m
        .request(
            prep(0, e, 1),
            Where::Attached {
                anchor: 5,
                pos: at(400, 300),
            },
            FULL,
        )
        .unwrap();
    m.service(0);
    assert!(m.is_playing(id));
    m.move_anchor(5, at(1100, 300));
    assert_eq!(m.placement(id).map(|p| p.0), Some(8192));
    m.move_anchor(5, at(100_000, 300));
    assert!(m.is_alive(id));
    assert!(!m.is_playing(id));
    assert_eq!(m.busy_channels(), 0);
    m.move_anchor(5, at(400, 300));
    m.service(100);
    assert!(m.is_playing(id));
}

// spec: S-0701 claims 7, 10 and 23 (a finishing loop still follows its
// object, even if a new request on the same anchor fails or starts)
#[test]
fn shared_anchor_survives_pool_and_pass_compaction() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.control.looped = true;
    e.limit = 0;
    let p = prep_with(0, e, vec![clip(100, 1000)]);
    let attached = |anchor| Where::Attached {
        anchor,
        pos: at(400, 300),
    };
    let hole = m.request(p.clone(), attached(7), FULL).unwrap();
    let old = m.request(p.clone(), attached(7), FULL).unwrap();
    let other = m.request(p.clone(), attached(8), FULL).unwrap();
    m.service(0);
    render(&mut m, 30);
    m.finish_anchor(7);
    m.stop(hole);
    assert_eq!(
        m.request(
            p.clone(),
            Where::Attached {
                anchor: 7,
                pos: at(5000, 300)
            },
            FULL
        ),
        Err(Refused::OutOfRange)
    );
    m.move_anchor(7, at(1100, 300));
    assert_eq!(m.placement(old), Some((8192, 15360)));

    for _ in 3..POOL {
        m.request(p.clone(), attached(9), FULL).unwrap();
    }
    let new = m.request(p.clone(), attached(7), FULL).unwrap();
    assert_eq!(
        m.request(p.clone(), attached(7), FULL),
        Err(Refused::PoolFull)
    );
    m.finish_anchor(9);
    m.service(40);
    assert_eq!(m.alive(), 3);
    m.move_anchor(7, at(800, 300));
    for id in [old, new] {
        assert_eq!(m.placement(id), Some((FULL, 12288)));
    }
    assert_eq!(m.placement(other), Some((FULL, CENTRE)));
    render(&mut m, 70);
    assert!(!m.is_alive(old));
    assert!(m.is_playing(new));
    m.finish_anchor(7);
    render(&mut m, 30);
    assert!(!m.is_alive(new));
    assert!(m.is_playing(other));

    m.clear_sounds();
    let fresh = m.request(p, attached(8), FULL).unwrap();
    m.finish_anchor(7);
    m.move_anchor(7, at(0, 0));
    assert_eq!(m.placement(fresh), Some((FULL, CENTRE)));
}

/// #561: a 250-instance pass with 200 movement updates, half of them
/// misses, and 100 requests for one entry with a limit of five.
fn anchor_pass(moving: bool) -> (std::time::Duration, u64) {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.limit = 0;
    let movement = prep(0, e.clone(), 1);
    e.limit = 5;
    let burst = prep(1, e, 1);
    let mut spent = std::time::Duration::ZERO;
    let mut digest = 0u64;
    for t in 0..2000 {
        m.clear();
        for anchor in 0..150 {
            let at = Where::Attached {
                anchor,
                pos: at(400, 300),
            };
            m.request(movement.clone(), at, FULL).unwrap();
        }
        for i in 0..100 {
            m.request(burst.clone(), Where::Screen, FULL - (i * 127 + t) % FULL)
                .unwrap();
        }
        let start = std::time::Instant::now();
        if moving {
            // Include the first channels. At equal priority and level,
            // later requests can keep replacing just channel zero.
            for a in (0..100).chain(150..250) {
                m.move_anchor(a, at((a as i32 * 7 + t) % 1200, 300));
            }
        }
        m.service(i64::from(t) * 40);
        spent += start.elapsed();
        for s in render(&mut m, 64) {
            digest = digest.wrapping_mul(31).wrapping_add(s as u64);
        }
    }
    (spent, digest)
}

// spec: S-0701 claims 7 to 10 (PCM from the full scan on b8cfe2d96).
#[test]
#[ignore]
fn bench_anchor_pass() {
    let (spent, digest) = anchor_pass(true);
    let (_, stationary) = anchor_pass(false);
    assert_ne!(digest, stationary, "movement must reach the output");
    assert_eq!(stationary, 0x8ed4_6bdc_db96_9800);
    assert_eq!(digest, 0xc2d2_dd3d_0305_2e00);
    println!(
        "anchor pass: {:.2} us, PCM {digest:016x}",
        spent.as_secs_f64() * 500.0
    );
}

// spec: S-0701 claims 8, 9 and 13 (rank in list order even where the
// loudness bands overlap, then allocate channels and draw for survivors).
#[test]
fn limiting_a_burst_matches_a_full_list_scan() {
    let play = |interrupt| {
        let mut m = mixer();
        let mut e = entry();
        e.limit = 5;
        e.control.interrupt = interrupt;
        e.fshift = (-5, 5);
        let prep = prep(0, e, 1);
        for i in 0..250 {
            if i == 5 {
                m.service(0);
            }
            let level = FULL - (i * 1103 % 7900);
            m.request(prep.clone(), Where::Screen, level).unwrap();
        }
        m.service(40);
        let survivors: Vec<_> = (0..250)
            .map(InstanceId)
            .filter(|&id| m.is_alive(id))
            .collect();
        assert_eq!(survivors.len(), 5);
        (
            survivors.into_iter().map(|id| id.0).collect::<Vec<_>>(),
            m.rng().taken(),
            render(&mut m, 1),
        )
    };
    assert_eq!(play(false), (vec![0, 1, 2, 3, 8], 7, vec![2905; 2]));
    assert_eq!(
        play(true),
        (vec![223, 230, 237, 244, 245], 16, vec![3085; 2])
    );
}

// spec: S-0701 claim 8 (without interrupt a new request at about the same loudness is dropped)
#[test]
fn limit_drops_new_without_interrupt() {
    let mut m = mixer();
    let mut e = entry();
    e.limit = 1;
    let a = m
        .request(prep(0, e.clone(), 1), Where::Screen, FULL)
        .unwrap();
    m.service(0);
    // Within ⌊e / 10⌋ of each other: equally loud.
    let b = m.request(prep(0, e, 1), Where::Screen, FULL - 100).unwrap();
    m.service(100);
    assert!(m.is_playing(a));
    assert!(!m.is_alive(b));
}

// spec: S-0701 claim 8 (with interrupt the oldest is cut)
#[test]
fn limit_cuts_oldest_with_interrupt() {
    let mut m = mixer();
    let mut e = entry();
    e.limit = 1;
    e.control.interrupt = true;
    let a = m
        .request(prep(0, e.clone(), 1), Where::Screen, FULL)
        .unwrap();
    m.service(0);
    let b = m.request(prep(0, e, 1), Where::Screen, FULL).unwrap();
    m.service(100);
    assert!(!m.is_alive(a));
    assert!(m.is_playing(b));
}

// spec: S-0701 claim 8 (ranked loudest first: the quietest goes, new or not)
#[test]
fn limit_cuts_quietest() {
    let mut m = mixer();
    let mut e = entry();
    e.limit = 2;
    e.control.interrupt = true;
    let a = m
        .request(prep(0, e.clone(), 1), Where::Screen, FULL / 2)
        .unwrap();
    let b = m
        .request(prep(0, e.clone(), 1), Where::Screen, FULL)
        .unwrap();
    m.service(0);
    let c = m.request(prep(0, e, 1), Where::Screen, FULL).unwrap();
    m.service(100);
    assert!(!m.is_alive(a));
    assert!(m.is_playing(b));
    assert!(m.is_playing(c));
}

fn with_priority(p: Priority) -> SoundEntry {
    let mut e = entry();
    e.priority = p;
    e
}

/// Fills the 16 channels with normal-priority sounds of entries 0 … 15.
fn fill(m: &mut Mixer, quiet: Option<usize>, waiting: Option<usize>, low: Option<usize>) {
    for c in 0..CHANNELS {
        let mut e = with_priority(if low == Some(c) {
            Priority::Low
        } else {
            Priority::Normal
        });
        if waiting == Some(c) {
            e.control.predelay = true;
            e.delay = (5000, 5000);
        }
        let scale = if quiet == Some(c) { FULL / 2 } else { FULL };
        m.request(prep(c as u32, e, 1), Where::Screen, scale)
            .unwrap();
    }
    m.service(0);
    assert_eq!(m.busy_channels(), CHANNELS);
}

// spec: S-0701 claim 9 (a candidate of higher priority than the new instance: the new one is discarded, not retried)
#[test]
fn channels_lower_priority_discarded() {
    let mut m = mixer();
    fill(&mut m, None, None, None);
    let id = m
        .request(
            prep(99, with_priority(Priority::Low), 1),
            Where::Screen,
            FULL,
        )
        .unwrap();
    m.service(100);
    assert!(!m.is_alive(id));
    m.service(200);
    assert!(!m.channel_entries().contains(&Some(EntryId(99))));
}

// spec: S-0701 claim 9 (equal priority playing channels: the quietest is replaced; equal levels keep the first)
#[test]
fn channels_quietest_playing_replaced() {
    let mut m = mixer();
    fill(&mut m, Some(5), None, None);
    m.request(
        prep(99, with_priority(Priority::Normal), 1),
        Where::Screen,
        FULL,
    )
    .unwrap();
    m.service(100);
    assert_eq!(m.channel_entries()[5], Some(EntryId(99)));
    let mut m = mixer();
    fill(&mut m, None, None, None);
    m.request(
        prep(99, with_priority(Priority::High), 1),
        Where::Screen,
        FULL,
    )
    .unwrap();
    m.service(100);
    assert_eq!(m.channel_entries()[0], Some(EntryId(99)));
}

// spec: S-0701 claim 9 (the playing candidate only if its priority is strictly lower than the non-playing one's)
#[test]
fn channels_waiting_before_playing() {
    let mut m = mixer();
    fill(&mut m, Some(5), Some(3), None);
    m.request(
        prep(99, with_priority(Priority::Normal), 1),
        Where::Screen,
        FULL,
    )
    .unwrap();
    m.service(100);
    assert_eq!(m.channel_entries()[3], Some(EntryId(99)));
    let mut m = mixer();
    fill(&mut m, None, Some(3), Some(5));
    m.request(
        prep(99, with_priority(Priority::Normal), 1),
        Where::Screen,
        FULL,
    )
    .unwrap();
    m.service(100);
    assert_eq!(m.channel_entries()[5], Some(EntryId(99)));
}

// spec: S-0701 claim 10 (at most 300 instances; 200 follow-placed ones)
#[test]
fn instance_pool_limits() {
    let mut m = mixer();
    for k in 0..POOL {
        m.request(prep(k as u32, entry(), 1), Where::Screen, FULL)
            .unwrap();
    }
    assert_eq!(
        m.request(prep(999, entry(), 1), Where::Screen, FULL),
        Err(Refused::PoolFull)
    );
    let mut m = mixer();
    m.set_view(view((0, 0)));
    for k in 0..FOLLOW_POOL {
        m.request(
            prep(k as u32, entry(), 1),
            Where::Follow(at(400, 300)),
            FULL,
        )
        .unwrap();
    }
    assert_eq!(
        m.request(prep(999, entry(), 1), Where::Follow(at(400, 300)), FULL),
        Err(Refused::PoolFull)
    );
    assert!(
        m.request(prep(999, entry(), 1), Where::Fixed(at(400, 300)), FULL)
            .is_ok()
    );
}

// spec: S-0701 claim 10 (dead instances are cleared before the pools are counted)
#[test]
fn dead_instances_free_pool_places() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut follow = Vec::new();
    for k in 0..FOLLOW_POOL {
        follow.push(
            m.request(
                prep(k as u32, entry(), 1),
                Where::Follow(at(400, 300)),
                FULL,
            )
            .unwrap(),
        );
    }
    let mut screen = Vec::new();
    for k in FOLLOW_POOL..POOL {
        screen.push(
            m.request(prep(k as u32, entry(), 1), Where::Screen, FULL)
                .unwrap(),
        );
    }
    // Both pools are full; a stopped instance of each frees its place.
    m.stop(follow[7]);
    assert!(
        m.request(prep(900, entry(), 1), Where::Follow(at(400, 300)), FULL)
            .is_ok()
    );
    assert_eq!(
        m.request(prep(901, entry(), 1), Where::Screen, FULL),
        Err(Refused::PoolFull)
    );
    m.stop(screen[3]);
    m.stop(screen[4]);
    assert!(
        m.request(prep(902, entry(), 1), Where::Screen, FULL)
            .is_ok()
    );
    assert_eq!(
        m.request(prep(903, entry(), 1), Where::Follow(at(400, 300)), FULL),
        Err(Refused::PoolFull)
    );
    assert!(
        m.request(prep(904, entry(), 1), Where::Screen, FULL)
            .is_ok()
    );
    assert_eq!(m.alive(), POOL);
}

// spec: S-0701 claim 12 (a pass only when more than 33 ms have elapsed; channel allocation waits for a pass)
#[test]
fn passes_on_the_audio_clock() {
    let mut m = mixer();
    assert!(m.service(1000));
    assert!(!m.service(1033));
    let id = m.request(prep(0, entry(), 1), Where::Screen, FULL).unwrap();
    assert!(!m.service(1033));
    assert!(!m.is_playing(id));
    assert!(m.service(1034));
    assert!(m.is_playing(id));
}

// spec: S-0701 claim 13 (pitch, volume shift, then pre-delay, in this order; a pre-delay of 33 ms or more is waited)
#[test]
fn instance_draws_in_order() {
    let mut m = mixer();
    let mut e = entry();
    e.fshift = (-10, 10);
    e.vshift = 20;
    e.control.predelay = true;
    e.delay = (40, 80);
    let mut r = m.rng().clone();
    let id = m.request(prep(0, e, 1), Where::Screen, FULL).unwrap();
    m.service(1000);
    let pitch = 100 + r.ranged(-10, 10, true);
    let shift = r.ranged(0, 20, true);
    let pre = r.ranged(40, 80, true);
    // Delayed mode, one sample: no further draws.
    assert_eq!(m.rng(), &r);
    assert_eq!(m.draws(id), Some((pitch, shift)));
    assert!(!m.is_playing(id));
    m.service(1000 + i64::from(pre) - 1);
    assert!(!m.is_playing(id));
    m.service(1000 + i64::from(pre));
    assert!(m.is_playing(id));
}

// spec: S-0701 claim 13 (no pitch shift and no volume shift: no raw value; ambient: a = 33; a short pre-delay is no wait)
#[test]
fn instance_draws_ambient_and_none() {
    let mut m = mixer();
    let before = m.rng().taken();
    let plain = m.request(prep(0, entry(), 1), Where::Screen, FULL).unwrap();
    m.service(0);
    assert_eq!(m.rng().taken(), before);
    assert!(m.is_playing(plain));
    let mut e = entry();
    e.control.ambient = true;
    e.delay = (0, 50);
    let mut r = m.rng().clone();
    let id = m.request(prep(1, e, 1), Where::Screen, FULL).unwrap();
    m.service(100);
    let pre = r.ranged(33, 50, true);
    assert!(pre >= 33);
    assert_eq!(m.rng(), &r);
    assert!(!m.is_playing(id));
    let mut e = entry();
    e.control.predelay = true;
    e.delay = (10, 20);
    let short = m.request(prep(2, e, 1), Where::Screen, FULL).unwrap();
    m.service(200);
    assert!(m.is_playing(short));
}

// spec: S-0701 claim 14 (immediate mode: attack R(0, A − 1), body R(A, n − D − 1) with random, decay R(n − D, n − 1))
#[test]
fn sample_order_attack_body_decay() {
    let mut m = mixer();
    let mut e = entry();
    e.attack = 2;
    e.decay = 2;
    e.control.attack = true;
    e.control.decay = true;
    e.control.random = true;
    let mut r = m.rng().clone();
    let id = m.request(prep(0, e, 6), Where::Screen, FULL).unwrap();
    m.service(0);
    let a = r.ranged(0, 1, true) as usize;
    let b = r.ranged(2, 3, true) as usize;
    let d = r.ranged(4, 5, true) as usize;
    assert_eq!(m.rng(), &r);
    // The attack sample is playing; the body and decay follow.
    assert_eq!(m.sample_order(id), Some(vec![b, d]));
    assert!(a <= 1);
}

fn shuffled(r: &mut Rng, mut left: Vec<usize>) -> Vec<usize> {
    let mut out = Vec::new();
    while !left.is_empty() {
        let k = r.ranged(0, left.len() as i32 - 1, true) as usize;
        out.push(left.remove(k));
    }
    out
}

// spec: S-0701 claim 14 and Edge cases (all and random: without repetition; quirks.sound_order_startup_draw: one discarded R(0, m − 1) first)
#[test]
fn sample_order_all_random_with_startup_draw() {
    for quirk in [true, false] {
        let mut m = Mixer::new(
            RATE,
            7,
            MixQuirks {
                sound_order_startup_draw: quirk,
                ranged_draw_half_span: true,
            },
        );
        let mut e = entry();
        e.control.all = true;
        e.control.random = true;
        let mut r = m.rng().clone();
        let id = m.request(prep(0, e, 4), Where::Screen, FULL).unwrap();
        m.service(0);
        if quirk {
            let _ = r.ranged(0, 3, true);
        }
        let order = shuffled(&mut r, vec![0, 1, 2, 3]);
        assert_eq!(m.rng(), &r, "quirk {quirk}");
        // The first is playing.
        assert_eq!(m.sample_order(id), Some(order[1..].to_vec()));
    }
}

// spec: S-0701 claim 14 (all without random: every body sample in list order; otherwise the first body sample)
#[test]
fn sample_order_all_in_list_order() {
    let mut m = mixer();
    let mut e = entry();
    e.control.all = true;
    let id = m.request(prep(0, e, 3), Where::Screen, FULL).unwrap();
    m.service(0);
    assert_eq!(m.sample_order(id), Some(vec![1, 2]));
    let one = m.request(prep(1, entry(), 3), Where::Screen, FULL).unwrap();
    m.service(100);
    assert_eq!(m.sample_order(one), Some(vec![]));
}

// spec: S-0701 claim 14 (with loop: that many passes in total, or forever at loop count 0); claim 23 (finish looping)
#[test]
fn loops_counted_and_forever() {
    let mut m = mixer();
    let mut e = entry();
    e.control.all = true;
    e.control.looped = true;
    e.loop_count = 2;
    let clips = vec![clip(100, 1000), clip(100, 1000)];
    let id = m
        .request(prep_with(0, e.clone(), clips.clone()), Where::Screen, FULL)
        .unwrap();
    m.service(0);
    let b = render(&mut m, 1000);
    assert_eq!(nonzero_left(&b), 400);
    assert!(!m.is_alive(id));
    e.loop_count = 0;
    m.set_view(view((0, 0)));
    let id = m
        .request(
            prep_with(1, e, clips),
            Where::Attached {
                anchor: 1,
                pos: at(0, 0),
            },
            FULL,
        )
        .unwrap();
    m.service(100);
    assert_eq!(nonzero_left(&render(&mut m, 1000)), 1000);
    assert!(m.is_alive(id));
    // Finishing ends the current body pass, not the current sample.
    m.finish_anchor(1);
    let b = render(&mut m, 1000);
    assert!(nonzero_left(&b) > 0 && nonzero_left(&b) <= 200);
    assert!(!m.is_alive(id));
}

// spec: S-0701 F3 (σ = 16384 − ⌊s × 16384 / 100⌋; the truncation chain)
#[test]
fn heard_level_chain() {
    assert_eq!(heard(FULL, FULL, 0, FULL, FULL), FULL);
    assert_eq!(heard(FULL, FULL / 2, 0, FULL, FULL), FULL / 2);
    // s = 50: σ = 8192.
    assert_eq!(heard(FULL, FULL, 50, FULL, FULL), 8192);
    // ⌊⌊13107 × 8192 / 16384⌋ × 16383 / 16384⌋ = ⌊6553 × 16383 / 16384⌋ = 6552.
    assert_eq!(heard(13107, 8192, 0, 16383, FULL), 6552);
}

// spec: S-0701 F4 (T(k) = round(1000 × log₂(k / 100)), T(0) = −10000; halving costs 10 dB)
#[test]
fn attenuation_law() {
    assert_eq!(attenuation(100), 0);
    assert_eq!(attenuation(50), -1000);
    assert_eq!(attenuation(25), -2000);
    assert_eq!(attenuation(0), -10000);
    assert_eq!(amplitude(0), 65536);
    assert_eq!(amplitude(-10000), 0);
    assert_eq!(amplitude(-1000), 20724);
}

// spec: S-0701 F4 (precomputed ATTENUATION[0..=100] matches round(1000 × log₂(k / 100)) bit-for-bit)
#[test]
fn attenuation_table_matches_formula_for_every_percent() {
    assert_eq!(attenuation(-10), -10000);
    assert_eq!(attenuation(0), -10000);
    for k in 1..=100 {
        let exact = (1000.0 * (f64::from(k) / 100.0).log2()).round() as i32;
        assert_eq!(attenuation(k), exact, "mismatch at k={k}");
    }
    assert_eq!(attenuation(101), 0);
    assert_eq!(attenuation(500), 0);
}

// spec: S-0701 claim 30, S-0703 claim 3 (idle only when nothing advances; active unheld music at volume 0 is NOT idle)
#[test]
fn mixer_is_idle_respects_active_held_and_zero_volume_music() {
    let mut m = mixer();
    assert!(m.is_idle());

    // A requested (not yet serviced) or pre-delayed (waiting) channel does not advance in render.
    let mut delayed = entry();
    delayed.control.predelay = true;
    delayed.delay = (100, 100);
    m.request(prep(0, delayed, 1), Where::Screen, FULL).unwrap();
    assert!(m.is_idle(), "requested instance is not playing yet");
    m.service(0);
    assert!(m.is_idle(), "pre-delayed waiting instance is not playing");

    // Once playing, the mixer is not idle unless sounds are held.
    m.service(100);
    assert!(!m.is_idle(), "playing channel is not idle");
    m.hold_sounds(true);
    assert!(m.is_idle(), "held sounds with no music are idle");
    m.hold_sounds(false);
    assert!(!m.is_idle());
    render(&mut m, RATE as usize + 10);
    assert!(m.is_idle(), "idle once channel finishes");

    // Speech voice makes mixer non-idle even at voice volume 0, unless sounds are held.
    m.set_voice_volume(0);
    m.speak(clip(10, 1000));
    assert!(!m.is_idle(), "speech at volume 0 still advances");
    m.hold_sounds(true);
    assert!(m.is_idle());
    m.hold_sounds(false);
    render(&mut m, 20);
    assert!(m.is_idle());

    // Critical S-0703 claim 3 invariant: active unheld music at volume 0 is NEVER idle.
    let wav = glasnost_fmt::pcm::Pcm::synthetic_tone(RATE, 1, 20, 8, 8000, 1).to_wav();
    let info = glasnost_fmt::wav::WavInfo::parse(&wav).unwrap();
    m.set_music_volume(0);
    m.set_music(Some(crate::music::MusicVoice::new(
        info,
        Arc::new(wav),
        RATE,
    )));
    assert!(!m.is_idle(), "unheld music at volume 0 must not be idle");
    m.hold_music(true);
    assert!(m.is_idle(), "held music with no playing sounds is idle");
    m.hold_music(false);
    assert!(!m.is_idle());
    render(&mut m, 30);
    assert!(m.is_idle(), "idle once music finishes");
}

// spec: S-0701 claim 15 and F3/F4 (cached gains track level, pan, master, and volume option changes)
#[test]
fn cached_gains_update_when_pan_or_volume_changes() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.level = FULL;
    e.control.looped = true;
    m.request(
        prep_with(0, e, vec![clip(1000, 10000)]),
        Where::Attached {
            anchor: 1,
            pos: at(400, 300),
        },
        FULL,
    )
    .unwrap();
    m.service(0);
    let b0 = render(&mut m, 4);
    assert_eq!((b0[0], b0[1]), (10000, 10000));

    // Move anchor to right edge: pan changes to 12288, left drops by 10 dB.
    m.move_anchor(1, at(800, 300));
    let b1 = render(&mut m, 4);
    assert_eq!((b1[0], b1[1]), (3162, 10000));

    // Lower sound volume option to half: both channels drop.
    m.set_volume(FULL / 2);
    let b2 = render(&mut m, 4);
    let (gl, gr) = gains(heard(FULL, FULL, 0, FULL, FULL / 2), 12288);
    assert_eq!(
        (b2[0], b2[1]),
        (((10000 * gl) >> 16) as i16, ((10000 * gr) >> 16) as i16)
    );
}

#[test]
fn mix_matches_scalar_reference_across_shapes_and_rates() {
    fn ref_mix(
        v: &mut Voice,
        acc: &mut [i64],
        from: usize,
        frames: usize,
        gl: i64,
        gr: i64,
    ) -> usize {
        let clip = &v.clip;
        let n = clip.frames();
        let mut f = from;
        while f < frames {
            let i = (v.pos >> 32) as usize;
            if i >= n {
                break;
            }
            let frac = (v.pos & 0xFFFF_FFFF) as i64;
            let j = (i + 1).min(n - 1);
            let lerp = |c: usize| {
                let a = clip.at(i, c);
                let b = clip.at(j, c);
                a + (((b - a) * frac) >> 32)
            };
            let (sl, sr) = if clip.channels == 1 {
                let s = lerp(0);
                (s, s)
            } else {
                (lerp(0), lerp(1))
            };
            acc[2 * f] += (sl * gl) >> 16;
            acc[2 * f + 1] += (sr * gr) >> 16;
            v.pos += v.step;
            f += 1;
        }
        f
    }

    for channels in [1u16, 2] {
        for clip_frames in [1usize, 2, 7, 137] {
            let pcm = glasnost_fmt::pcm::Pcm::synthetic_tone(
                22_050,
                channels,
                clip_frames,
                8,
                14_000,
                clip_frames as u64 + u64::from(channels),
            );
            let c = Arc::new(Clip::from_pcm(pcm).unwrap());
            for out_rate in [8_000u32, 22_050, 48_000] {
                let step = ((u64::from(c.sample_rate) << 32) / u64::from(out_rate)).max(1);
                for (gl, gr) in [(65536i64, 65536), (20724, 65536), (0, 0)] {
                    let mut v_opt = Voice {
                        clip: Arc::clone(&c),
                        pos: 0,
                        step,
                    };
                    let mut v_ref = v_opt.clone();
                    let mut acc_opt = vec![17i64; 600];
                    let mut acc_ref = acc_opt.clone();
                    let f_opt = mix(&mut v_opt, &mut acc_opt, 3, 300, gl, gr);
                    let f_ref = ref_mix(&mut v_ref, &mut acc_ref, 3, 300, gl, gr);
                    assert_eq!(f_opt, f_ref);
                    assert_eq!(v_opt.pos, v_ref.pos);
                    assert_eq!(acc_opt, acc_ref);
                }
            }
        }
    }
}

// spec: S-0701 claim 15 and F4 (the far side attenuated on the same law: pan 12288 is 10 dB quieter on the left)
#[test]
fn balance_law() {
    assert_eq!(gains(FULL, CENTRE), (65536, 65536));
    assert_eq!(gains(FULL, 12288), (20724, 65536));
    assert_eq!(gains(FULL, 4096), (65536, 20724));
    assert_eq!(gains(8192, CENTRE), (20724, 20724));
    assert_eq!(gains(0, CENTRE), (0, 0));
}

// spec: S-0701 claim 15 (rendered: level, pan and pitch of what is heard)
#[test]
fn rendered_level_pan_and_pitch() {
    let mut m = mixer();
    m.set_view(view((0, 0)));
    let mut e = entry();
    e.level = FULL;
    m.request(
        prep_with(0, e.clone(), vec![clip(100, 10000)]),
        Where::Screen,
        FULL,
    )
    .unwrap();
    m.service(0);
    let b = render(&mut m, 10);
    assert_eq!((b[0], b[1]), (10000, 10000));
    let mut m = mixer();
    m.set_view(view((0, 0)));
    m.request(
        prep_with(0, e.clone(), vec![clip(100, 10000)]),
        Where::Fixed(at(800, 300)),
        FULL,
    )
    .unwrap();
    m.service(0);
    let b = render(&mut m, 10);
    assert_eq!((b[0], b[1]), (3162, 10000));
    // Pitch 200: the sample plays twice as fast.
    let mut m = mixer();
    e.fshift = (100, 100);
    m.request(prep_with(0, e, vec![clip(100, 10000)]), Where::Screen, FULL)
        .unwrap();
    m.service(0);
    assert_eq!(nonzero_left(&render(&mut m, 200)), 50);
}

// spec: S-0701 F3 (C = Σ ⌊20 × e / 16384⌋; master 16384 when C ≤ 100, else ⌊1638400 / C⌋)
#[test]
fn master_level() {
    let mut m = mixer();
    let mut e = entry();
    e.level = FULL;
    for k in 0..5 {
        m.request(prep(k, e.clone(), 1), Where::Screen, FULL)
            .unwrap();
    }
    m.service(0);
    assert_eq!(m.master(), FULL);
    m.request(prep(5, e, 1), Where::Screen, FULL).unwrap();
    m.service(100);
    assert_eq!(m.master(), 1_638_400 / 120);
}

// spec: S-0701 claim 27 (announcements play separate from the 16 channels)
#[test]
fn announcement_voice_is_separate() {
    let mut m = mixer();
    fill(&mut m, None, None, None);
    m.speak(clip(100, 1000));
    assert!(m.speaking());
    render(&mut m, 200);
    assert!(!m.speaking());
    assert_eq!(m.busy_channels(), CHANNELS);
}

// spec: S-0701 claim 35 (the voice option is at full by default); the person's voice volume setting (M8 C2) scales it and zero silences it
#[test]
fn voice_volume_option_scales_announcements() {
    let level = |option: Option<i32>| {
        let mut m = mixer();
        if let Some(o) = option {
            m.set_voice_volume(o);
        }
        m.speak(clip(100, 1000));
        render(&mut m, 4)[0]
    };
    let full = level(None);
    assert_eq!(full, level(Some(FULL)));
    assert_eq!(level(Some(FULL / 2)), full / 2);
    assert_eq!(level(Some(0)), 0);
}

// spec: S-0701 claim 30 (during a stand-still sound playback does not advance: held, the instances and the announcement are silent and resume from the point they had reached, with no sample ending and no per-instance draw)
#[test]
fn held_sounds_resume_from_the_same_point() {
    let run = |hold: bool| {
        let mut m = mixer();
        let mut e = entry();
        e.control.all = true;
        let clips = vec![clip(100, 1000), clip(100, 2000), clip(100, 3000)];
        let id = m
            .request(prep_with(0, e, clips), Where::Screen, FULL)
            .unwrap();
        m.service(0);
        m.speak(clip(300, 500));
        let mut out = render(&mut m, 150);
        let taken = m.rng().taken();
        if hold {
            m.hold_sounds(true);
            assert!(m.sounds_held());
            for _ in 0..10 {
                assert!(render(&mut m, 100).iter().all(|&x| x == 0), "held silent");
            }
            assert_eq!(m.rng().taken(), taken, "no draw while held");
            assert!(m.is_alive(id) && m.speaking());
            m.hold_sounds(false);
        }
        out.extend(render(&mut m, 400));
        (out, m.rng().taken())
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn clear_sounds_drops_instances_and_speech_but_keeps_music() {
    let mut m = mixer();
    let id = m.request(prep(0, entry(), 1), Where::Screen, FULL).unwrap();
    assert!(m.service(0));
    assert!(m.is_playing(id));
    m.speak(clip(100, 1000));
    assert!(m.speaking());

    let wav = glasnost_fmt::pcm::Pcm::synthetic_tone(RATE, 1, 200, 40, 8000, 1).to_wav();
    let info = glasnost_fmt::wav::WavInfo::parse(&wav).expect("wav header");
    m.set_music(Some(crate::music::MusicVoice::new(
        info,
        Arc::new(wav),
        RATE,
    )));
    assert!(m.music.is_some());

    m.clear_sounds();
    assert_eq!(m.alive(), 0);
    assert!(!m.speaking());
    assert!(m.music.is_some(), "music survives clear_sounds");
    assert!(nonzero_left(&render(&mut m, 64)) > 0);

    m.clear();
    assert!(m.music.is_none(), "full clear drops music");
}

fn wav_const(frames: usize, v: i16) -> Arc<Vec<u8>> {
    Arc::new(
        glasnost_fmt::pcm::Pcm {
            sample_rate: RATE,
            channels: 1,
            samples: vec![v; frames],
        }
        .to_wav(),
    )
}

fn music_voice_from(samples: Vec<i16>) -> crate::music::MusicVoice {
    let wav = Arc::new(
        glasnost_fmt::pcm::Pcm {
            sample_rate: RATE,
            channels: 1,
            samples,
        }
        .to_wav(),
    );
    let info = glasnost_fmt::wav::WavInfo::parse(&wav).expect("valid wav");
    crate::music::MusicVoice::new(info, wav, RATE)
}

// nocite: design #631
#[test]
fn cue_play_replace_stop_and_complete_on_both_buses() {
    let mut m = mixer();
    assert!(!m.has_cue());
    assert!(!m.has_music_cue());

    // Invalid WAV is rejected without setting a cue.
    assert!(
        m.play_cue(Arc::new(b"bad".to_vec()), CueBus::Voice)
            .is_err()
    );
    assert!(!m.has_cue());

    // Voice cue plays and scales with voice_option (full by default).
    m.play_cue(wav_const(40, 2000), CueBus::Voice).unwrap();
    assert!(m.has_cue());
    assert!(!m.has_music_cue());
    let b = render(&mut m, 10);
    assert!(b.iter().all(|&s| s == 2000));

    // Invalid replacement leaves the existing cue untouched.
    assert!(
        m.play_cue(Arc::new(b"bad".to_vec()), CueBus::Music)
            .is_err()
    );
    assert!(m.has_cue());
    assert!(!m.has_music_cue());

    // Valid replacement swaps immediately and finishes at EOF.
    m.play_cue(wav_const(20, 4000), CueBus::Voice).unwrap();
    let b = render(&mut m, 10);
    assert!(b.iter().all(|&s| s == 4000));
    assert!(m.has_cue());
    let b = render(&mut m, 10);
    assert!(b.iter().all(|&s| s == 4000));
    assert!(!m.has_cue());

    // Music cue plays at music_option and stop_cue drops it immediately.
    m.set_music_volume(FULL);
    m.play_cue(wav_const(30, 3000), CueBus::Music).unwrap();
    assert!(m.has_cue());
    assert!(m.has_music_cue());
    let b = render(&mut m, 10);
    assert!(b.iter().all(|&s| s == 3000));
    m.stop_cue();
    assert!(!m.has_cue());
    assert!(!m.has_music_cue());
    assert!(render(&mut m, 10).iter().all(|&s| s == 0));
}

// nocite: design #631
#[test]
fn music_cue_holds_playlist_and_resumes_seamlessly() {
    let mut m = mixer();
    m.set_music_volume(FULL);
    let ramp: Vec<i16> = (1000..1200).collect();
    m.set_music(Some(music_voice_from(ramp)));

    // Advance playlist 20 frames -> 1000..1020.
    let pre = render(&mut m, 20);
    for f in 0..20 {
        assert_eq!(pre[2 * f], 1000 + f as i16);
    }

    // Start a 30-frame music cue; playlist must stay paused at 1020.
    m.play_cue(wav_const(30, 7000), CueBus::Music).unwrap();
    let first = render(&mut m, 15);
    assert!(first.iter().all(|&s| s == 7000));
    assert!(m.has_music_cue());
    assert!(m.has_music());

    // Render 25 frames spanning cue EOF (15 frames left) -> seamless resume at 1020..1030.
    let span = render(&mut m, 25);
    assert!(span[..30].iter().all(|&s| s == 7000));
    for f in 0..10 {
        assert_eq!(span[30 + 2 * f], 1020 + f as i16);
        assert_eq!(span[30 + 2 * f + 1], 1020 + f as i16);
    }
    assert!(!m.has_cue());
    assert!(!m.has_music_cue());
    assert!(m.has_music());

    // Stopping a music cue early also resumes playlist from its exact paused frame (1030).
    m.play_cue(wav_const(50, 9000), CueBus::Music).unwrap();
    assert!(render(&mut m, 10).iter().all(|&s| s == 9000));
    m.stop_cue();
    let after_stop = render(&mut m, 10);
    for f in 0..10 {
        assert_eq!(after_stop[2 * f], 1030 + f as i16);
    }

    // Even at volume 0, an active music cue holds the playlist and finishes deterministically.
    m.set_music_volume(0);
    m.play_cue(wav_const(20, 6000), CueBus::Music).unwrap();
    assert!(render(&mut m, 20).iter().all(|&s| s == 0));
    assert!(!m.has_cue());
    m.set_music_volume(FULL);
    let after_zero = render(&mut m, 5);
    for f in 0..5 {
        assert_eq!(after_zero[2 * f], 1040 + f as i16);
    }
}

// nocite: design #631
#[test]
fn voice_cue_mixes_alongside_speech_and_music_and_respects_hold() {
    let mut m = mixer();
    m.set_music_volume(FULL);
    m.set_music(Some(music_voice_from(vec![500; 80])));
    m.speak(clip(40, 1000));
    m.play_cue(wav_const(30, 2000), CueBus::Voice).unwrap();

    // Voice cue mixes with speech and does not silence playlist music.
    let b0 = render(&mut m, 10);
    assert!(b0.iter().all(|&s| s == 3500));
    assert!(m.speaking() && m.has_cue() && m.has_music());

    // Half voice volume scales both speech and voice cue while music stays full.
    m.set_voice_volume(FULL / 2);
    let b1 = render(&mut m, 10);
    assert!(b1.iter().all(|&s| s == 2000));

    // Holding sounds pauses speech and voice cue while music keeps playing.
    m.hold_sounds(true);
    let b2 = render(&mut m, 10);
    assert!(b2.iter().all(|&s| s == 500));
    assert!(m.speaking() && m.has_cue());

    // Zero voice volume still advances voice cue to EOF once unheld.
    m.hold_sounds(false);
    m.set_voice_volume(0);
    let b3 = render(&mut m, 10);
    assert!(b3.iter().all(|&s| s == 500));
    assert!(!m.has_cue(), "voice cue finished at volume 0");
    assert!(m.speaking(), "speech still has 10 frames remaining");
}

// nocite: design #631
#[test]
fn mixer_is_idle_respects_campaign_cues_held_and_zero_volume() {
    let mut m = mixer();
    assert!(m.is_idle());

    // Voice cue: non-idle while unheld (even at voice volume 0), idle when sounds_held.
    m.play_cue(wav_const(15, 2000), CueBus::Voice).unwrap();
    assert!(!m.is_idle());
    m.hold_sounds(true);
    assert!(m.is_idle());
    m.hold_sounds(false);
    m.set_voice_volume(0);
    assert!(
        !m.is_idle(),
        "unheld voice cue at volume 0 must not be idle"
    );
    render(&mut m, 20);
    assert!(!m.has_cue());
    assert!(m.is_idle());

    // Music cue: non-idle while unheld (even with sounds_held or music volume 0), idle when music_held.
    m.set_music_volume(0);
    m.play_cue(wav_const(15, 2000), CueBus::Music).unwrap();
    assert!(
        !m.is_idle(),
        "unheld music cue at volume 0 must not be idle"
    );
    m.hold_sounds(true);
    assert!(
        !m.is_idle(),
        "music cue stays non-idle when only sounds are held (Stand::Menu)"
    );
    m.hold_music(true);
    assert!(m.is_idle());
    m.hold_music(false);
    assert!(!m.is_idle());
    render(&mut m, 20);
    assert!(!m.has_cue());
    assert!(!m.has_music_cue());
    assert!(m.is_idle());
}

// nocite: design #631
#[test]
fn clear_drops_cue_while_clear_sounds_preserves_cue() {
    for bus in [CueBus::Voice, CueBus::Music] {
        let mut m = mixer();
        let id = m.request(prep(0, entry(), 1), Where::Screen, FULL).unwrap();
        assert!(m.service(0));
        assert!(m.is_playing(id));
        m.speak(clip(100, 1000));
        m.play_cue(wav_const(64, 2500), bus).unwrap();

        m.clear_sounds();
        assert_eq!(m.alive(), 0);
        assert!(!m.speaking());
        assert!(m.has_cue(), "clear_sounds must preserve {bus:?} cue");
        assert_eq!(m.has_music_cue(), bus == CueBus::Music);

        m.clear();
        assert!(!m.has_cue(), "clear must drop {bus:?} cue");
        assert!(!m.has_music_cue());
    }
}

/// Benchmarks `Mixer::render` with 16 active channels (mono + stereo, resampled,
/// panned, looping), announcement speech, and stereo music at 48 kHz.
#[test]
#[ignore]
fn bench_mixer_render() {
    use std::time::Instant;

    let out_rate = 48_000u32;
    let mut m = Mixer::new(out_rate, 42, MixQuirks::default());
    m.set_view(view((0, 0)));
    for ch in 0..CHANNELS {
        let mut e = entry();
        e.control.looped = true;
        e.limit = 0;
        e.fshift = (-5, 5);
        e.vshift = 10;
        let src_rate = match ch % 3 {
            0 => 22_050,
            1 => 11_025,
            _ => 44_100,
        };
        let channels = if ch % 2 == 0 { 1 } else { 2 };
        let pcm = glasnost_fmt::pcm::Pcm::synthetic_tone(
            src_rate,
            channels,
            4096,
            32 + ch as u32 * 2,
            3000,
            ch as u64 + 1,
        );
        let c = Arc::new(Clip::from_pcm(pcm).unwrap());
        let x = 100 + (ch as i32) * 60;
        m.request(
            prep_with(ch as u32, e, vec![c]),
            Where::Fixed(at(x, 300)),
            FULL,
        )
        .unwrap();
    }
    assert!(m.service(0));
    assert_eq!(m.busy_channels(), CHANNELS);

    let speech_pcm = glasnost_fmt::pcm::Pcm::synthetic_tone(22_050, 1, 220_500, 40, 4000, 99);
    m.speak(Arc::new(Clip::from_pcm(speech_pcm).unwrap()));

    let music_pcm = glasnost_fmt::pcm::Pcm::synthetic_tone(22_050, 2, 230_000, 44, 6000, 77);
    let music_wav = Arc::new(music_pcm.to_wav());
    let music_info = glasnost_fmt::wav::WavInfo::parse(&music_wav).unwrap();
    m.set_music(Some(crate::music::MusicVoice::new(
        music_info, music_wav, out_rate,
    )));

    let chunk_frames = 1024usize;
    let total_frames = 48_000 * 10;
    let mut buf = vec![0i16; chunk_frames * 2];
    let mut digest: u64 = 0xcbf2_9ce4_8422_2325;
    let start = Instant::now();
    let mut mixed = 0;
    while mixed < total_frames {
        let n = (total_frames - mixed).min(chunk_frames);
        let slice = &mut buf[..n * 2];
        m.render(slice);
        for &s in slice.iter() {
            digest ^= s as u16 as u64;
            digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
        }
        mixed += n;
    }
    let elapsed = start.elapsed();
    assert_eq!(digest, 0x60f3_1606_1f38_646c);
    let bufs = total_frames / chunk_frames;
    println!(
        "bench_mixer_render: 10s (16ch+speech+music) @ 48kHz in {:.3} ms ({:.2} us/1024f), digest {digest:016x}",
        elapsed.as_secs_f64() * 1000.0,
        elapsed.as_secs_f64() * 1e6 / bufs as f64
    );
}
