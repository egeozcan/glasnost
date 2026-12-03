//! Resolve time of a large synthetic collection with inheritance and a
//! patch layer (#539). Ignored: it prints a figure and a digest of the
//! resolved tree for the report. Run with
//! `cargo test --release -p glasnost-rules --test pa2_resolve_timing -- --ignored --nocapture`.

// A host-side measurement in a test that prints its figure, never in the
// simulation.
#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types
)]

use std::time::Instant;

use glasnost_rules::resolve::{Resolver, Source};

/// A base layer of `n` objects, each inheriting an abstract template and,
/// in chains of ten, the one before it, with eight leaves of its own.
fn base(n: usize) -> String {
    let mut s = String::from("{\n  \"objects\": {\n");
    s.push_str("    \"^t\": { \"x\": 1, \"y\": 2, \"z\": { \"p\": 1, \"q\": 2 } },\n");
    for i in 0..n {
        let parents = if i % 10 == 0 {
            "[\"^t\"]".to_owned()
        } else {
            format!("[\"^t\", \"o{}\"]", i - 1)
        };
        s.push_str(&format!(
            "    \"o{i}\": {{ \"inherits\": {parents}, \"a{i}\": {i}, \"b\": \"t{i}\", \"c\": true, \"d\": [{i}, 1], \"e\": 1, \"f\": 2, \"g\": 3, \"h\": 4 }},\n"
        ));
    }
    s.push_str("    \"last\": {}\n  }\n}\n");
    s
}

/// A patch layer over every object: one leaf changed, one removed.
fn patch(n: usize) -> String {
    let mut s = String::from("{\n  \"objects\": {\n");
    for i in 0..n {
        s.push_str(&format!(
            "    \"o{i}\": {{ \"e\": {i}, \"h\": null, \"z\": {{ \"q\": null }} }},\n"
        ));
    }
    s.push_str("    \"last\": {}\n  }\n}\n");
    s
}

// nocite: host resolve-time figure for our own rules format, not game behaviour
#[test]
#[ignore]
fn pa2_resolve_time() {
    for n in [1_000usize, 5_000] {
        let (b, p) = (base(n), patch(n));
        let mut best = u128::MAX;
        let mut digest = 0u64;
        for _ in 0..3 {
            let t0 = Instant::now();
            let mut r = Resolver::default();
            r.apply(&Source {
                layer: "base",
                file: "base.jsonc",
                text: &b,
            })
            .unwrap();
            r.apply(&Source {
                layer: "mod 1: patch",
                file: "patch.jsonc",
                text: &p,
            })
            .unwrap();
            let (root, provenance) = r.finish().unwrap();
            best = best.min(t0.elapsed().as_micros());
            // nocite: FNV-1a constants, a probe's digest
            digest = format!("{root:?}{provenance:?}")
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325u64, |h, x| {
                    (h ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3)
                });
        }
        println!(
            "pa2_resolve: {n} objects in a chain: best of 3 = {best} us; digest {digest:016x}"
        );
    }
}
