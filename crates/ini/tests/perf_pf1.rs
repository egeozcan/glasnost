//! INI costs named by perf issue #575 (batch PF1): reading a large
//! synthetic document, layering a second one over it, and looking every
//! name up. A measurement only, on invented sections, keys and values
//! generated here; ignored by default. Run in a release build:
//!
//! ```sh
//! cargo test --release -p glasnost-ini --test perf_pf1 -- --ignored --nocapture --test-threads=1
//! ```

// The clock and the printed figures belong to the bench.
#![allow(clippy::cast_precision_loss)]

use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Instant;

use glasnost_ini::{Document, Quirks};

/// A document of `sections` sections of `keys` entries each, with names of
/// every length class, comments and blank lines: about
/// `sections × (keys + 3)` lines.
fn document(sections: usize, keys: usize, salt: &str) -> Vec<u8> {
    let mut s = String::new();
    for i in 0..sections {
        let _ = writeln!(s, "; section {i}");
        let _ = writeln!(s, "[Section{i}{}]", &"xyz"[..i % 4]);
        for k in 0..keys {
            let _ = writeln!(
                s,
                "Key{k}{}={salt}{},{},yes\r",
                &"abc"[..k % 4],
                i * k,
                k % 7
            );
        }
        s.push('\n');
    }
    s.into_bytes()
}

fn time(label: &str, rounds: usize, mut f: impl FnMut()) {
    let mut ms: Vec<f64> = (0..rounds)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    println!(
        "{label}: best {:.2} ms, median {:.2} ms ({rounds} rounds)",
        ms[0],
        ms[rounds / 2]
    );
}

#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_parse_layer_lookup() {
    let base = document(1000, 30, "v");
    let layer = document(400, 30, "w");
    let lines = base.iter().filter(|&&b| b == b'\n').count();
    println!("ini: base {lines} lines, {} bytes", base.len());
    let names: Vec<(Vec<u8>, Vec<u8>)> = (0..1000)
        .flat_map(|i| {
            (0..30).map(move |k| {
                (
                    format!("Section{i}{}", &"xyz"[..i % 4]).into_bytes(),
                    format!("Key{k}{}", &"abc"[..k % 4]).into_bytes(),
                )
            })
        })
        .collect();
    let mut found = 0;
    time("ini: parse 33000-line document", 15, || {
        let mut w = Vec::new();
        black_box(Document::parse(black_box(&base), Quirks::default(), &mut w));
    });
    time(
        "ini: parse and layer a 13200-line document over it",
        15,
        || {
            let mut w = Vec::new();
            let mut d = Document::parse(&base, Quirks::default(), &mut w);
            d.layer(black_box(&layer), &mut w);
            black_box(d);
        },
    );
    let mut w = Vec::new();
    let doc = Document::parse(&base, Quirks::default(), &mut w);
    time("ini: 30000 lookups", 15, || {
        found = 0;
        for (s, k) in &names {
            found += usize::from(doc.value(s, k).is_some());
        }
    });
    assert_eq!(found, 30_000);
}

/// A large section with no duplicates, every entry replaced (#575).
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_large_section() {
    let base = document(1, 4000, "v");
    let layer = document(1, 4000, "w");
    time("ini: parse and replace 4000 keys", 15, || {
        let mut w = Vec::new();
        let mut doc = Document::parse(&base, Quirks::default(), &mut w);
        doc.layer(black_box(&layer), &mut w);
        assert!(w.is_empty());
        black_box(doc);
    });
}
/// Decimal conversion only, excluding tokenization. Exercise both precisions
/// and both settings of the rounding switch (#576).
#[test]
#[ignore = "bench; run in release with --nocapture"]
fn bench_decimals() {
    use glasnost_ini::binfloat::{Format, decimal_to_binary_rounded};
    use glasnost_ini::value::decimal_prefix;

    for (label, cases) in [
        (
            "short",
            &[
                "0",
                "-1",
                "0.125",
                "0.1",
                "50",
                "33.3",
                "-0.0123456789012345",
                "16777219",
                "33554435",
                "1.25e8",
            ][..],
        ),
        (
            "wide",
            &[
                "1e-45",
                "2.2250738585072014e-308",
                "1.7976931348623157e308",
                "1234567890123456789012345678901234567890123456789e-45",
            ][..],
        ),
    ] {
        let inputs: Vec<_> = cases
            .iter()
            .filter_map(|s| decimal_prefix(s.as_bytes()))
            .collect();
        for rule in [true, false] {
            time(
                &format!("ini: 10000 {label} decimals, rule={rule}"),
                15,
                || {
                    for input in inputs.iter().cycle().take(5000) {
                        for format in [Format::Single, Format::Double] {
                            black_box(decimal_to_binary_rounded(black_box(input), format, rule));
                        }
                    }
                },
            );
        }
    }
}
