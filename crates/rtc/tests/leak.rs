//! A closed attempt gives back its sockets (#498): every attempt's
//! WebRTC connection gathers UDP sockets for ICE (and multicast DNS), and
//! ending the attempt, by `Pair::close` or by dropping it, must close them.
//! Counted in-process from the open UDP and TCP socket descriptors
//! (Linux's `/proc/self/fd` and `/proc/self/net`), not from a timing. Real UDP on the machine's
//! addresses, so opt-in (`--ignored`), and alone in its own test binary so
//! no other test's sockets are counted. Our own netcode; no spec applies.

#![cfg(all(target_os = "linux", not(target_arch = "wasm32")))]

use std::time::{Duration, Instant};

use glasnost_rtc::{Ice, Pair, State};

/// How long a link may take to open, and how long the sockets of the
/// closed attempts may take to go.
// nocite: our own test (the client's own connect timeout)
const WAIT_S: u64 = 10;

/// The open UDP and TCP sockets of this process: its socket descriptors
/// whose inode the kernel's UDP and TCP tables list. A runtime's own
/// process-wide sockets (a unix socket pair for signals, made once) are
/// not an attempt's.
fn sockets() -> usize {
    let mut net = String::new();
    for t in ["udp", "udp6", "tcp", "tcp6"] {
        net.push_str(&std::fs::read_to_string(format!("/proc/self/net/{t}")).unwrap_or_default());
    }
    let inodes: std::collections::BTreeSet<&str> = net
        .lines()
        .filter_map(|l| l.split_whitespace().nth(9))
        .collect();
    std::fs::read_dir("/proc/self/fd")
        .expect("/proc/self/fd")
        .filter_map(Result::ok)
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .filter_map(|t| {
            let t = t.to_string_lossy().into_owned();
            let n = t.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned();
            Some(n)
        })
        .filter(|n| inodes.contains(n.as_str()))
        .count()
}

fn carry(from: &mut Pair, to: &mut Pair) {
    while let Some(s) = from.take_signal() {
        to.signal(s);
    }
}

/// Two ends linked through hand-carried signals.
fn linked() -> (Pair, Pair) {
    let ice = Ice::default();
    let mut a = Pair::open(&ice, true);
    let mut b = Pair::open(&ice, false);
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(WAIT_S) {
        carry(&mut a, &mut b);
        carry(&mut b, &mut a);
        a.poll();
        b.poll();
        if a.state() == State::Open && b.state() == State::Open {
            return (a, b);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no link: {:?} {:?}", a.state(), b.state());
}

#[test]
#[ignore = "opens real UDP sockets"]
fn closed_attempts_give_back_their_sockets() {
    let before = sockets();
    // Links that opened, ended by close and by drop.
    for _ in 0..3 {
        let (mut a, b) = linked();
        a.close();
        drop((a, b));
    }
    // An offer nobody answers (an attempt that times out): it gathers its
    // candidates, then ends.
    let mut lone = Pair::open(&Ice::default(), true);
    let t = Instant::now();
    while lone.take_signal().is_none() && t.elapsed() < Duration::from_secs(WAIT_S) {
        lone.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(lone);
    let mut now = sockets();
    let t = Instant::now();
    while now > before && t.elapsed() < Duration::from_secs(WAIT_S) {
        std::thread::sleep(Duration::from_millis(20));
        now = sockets();
    }
    assert!(
        now <= before,
        "{before} sockets open before, {now} after every attempt ended"
    );
}
