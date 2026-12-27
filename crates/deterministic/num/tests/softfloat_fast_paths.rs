//! Differential oracle tests and opt-in microbenchmarks for the soft-float and
//! geometry fast paths in `glasnost-num`.
//!
//! Finite index domains (all 4097 arctangent table indices and all 14-bit
//! `table_root` buckets across bit widths `1..=64`) are checked exhaustively;
//! wider floating-point and integer domains use targeted boundary matrices and
//! independent reference oracles.
//!
//! Host floating point (`f64`/`f32`) and `std::time::Instant` are used here
//! strictly as test oracles and ignored timing measurements, never in
//! simulation code.

#![allow(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::float_arithmetic,
    clippy::float_cmp,
    clippy::cast_precision_loss
)]

use std::hint::black_box;
use std::time::Instant;

use glasnost_num::geom::{
    ATAN_EXCEPTIONS, direction, facing_of_angle, pitch_of_angle, root_floor, table_angle_real,
    table_root, table_root_parts, table_root_real,
};
use glasnost_num::tables::ATAN;
use glasnost_num::trig::{cos_t, sin_t, table_index};
use glasnost_num::{F32, F64, Rounding};

/// SplitMix64 deterministic generator for synthetic inputs.
struct Mix(u64);

impl Mix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// Runs a rounding-mode-paired microbenchmark, keeping `Rounding::TowardZero`
/// and `Rounding::Nearest` constant-specialized in separate closures.
fn bench_modes<F>(bench: &impl Fn(&str, &mut dyn FnMut() -> u64), base: &str, mut run: F)
where
    F: FnMut(Rounding) -> u64,
{
    bench(&format!("{base}(RZ)"), &mut || run(Rounding::TowardZero));
    bench(&format!("{base}(RN)"), &mut || run(Rounding::Nearest));
}

/// Prints the best of 5 batch averages (nanoseconds per call, after 1 warmup
/// batch of 500,000 calls) across the optimized soft-float and geometry hot
/// paths in `glasnost-num`. Run in release mode with `-- --ignored --nocapture`.
///
/// Synthetic input distributions:
/// - `pairs`: normal binary64 values with biased exponents in `1005..1040` for
///   `a` and equal exponent (25%) or exponent difference `0..30` (75%) for `b`
///   (all within binary32 normal range `[897, 1150]`).
/// - `nan_mix`: 75% normal doubles from `pairs`, 12.5% signed infinities, and
///   12.5% signaling/quiet NaNs.
/// - `dirs`: integer displacements `dx, dy` in `-20_000..=20_000` (small
///   coordinate `u64` fast path).
/// - `dists`: squared distances `dx^2 + dy^2` for `dx, dy` in `1..=20_000`.
/// - `angles`: doubles in `[-pi, pi)` stepped by `1e-5` rad.
/// - `indices`: table indices in `0..=4096`.
#[test]
#[ignore]
fn perf_microbench() {
    let mut g = Mix(0x50f7_f10a_7000_0001);
    let n_ops: usize = 500_000;

    let mut pairs: Vec<(F64, F64)> = Vec::with_capacity(n_ops);
    for i in 0..n_ops {
        let sa = g.next() & 1;
        let sb = g.next() & 1;
        let ea = 1005 + (g.next() % 35);
        let eb = if i % 4 == 0 {
            ea
        } else {
            ea.saturating_sub(g.next() % 30)
        };
        let fa = g.next() & ((1u64 << 52) - 1);
        let fb = g.next() & ((1u64 << 52) - 1);
        pairs.push((
            F64((sa << 63) | (ea << 52) | fa),
            F64((sb << 63) | (eb << 52) | fb),
        ));
    }

    let mut nan_mix: Vec<F64> = Vec::with_capacity(n_ops);
    for (i, &(a, _)) in pairs.iter().enumerate() {
        let v = match i & 7 {
            6 => F64(if (i & 8) == 0 {
                0x7ff0_0000_0000_0000
            } else {
                0xfff0_0000_0000_0000
            }),
            7 => F64(if (i & 8) == 0 {
                0x7ff0_0000_0000_0001
            } else {
                0xfff8_0000_0000_0042
            }),
            _ => a,
        };
        nan_mix.push(v);
    }

    let mut dirs: Vec<(i64, i64)> = Vec::with_capacity(n_ops);
    for _ in 0..n_ops {
        let dx = ((g.next() % 40_001) as i64) - 20_000;
        let dy = ((g.next() % 40_001) as i64) - 20_000;
        dirs.push((dx, dy));
    }

    let mut dists: Vec<u64> = Vec::with_capacity(n_ops);
    for _ in 0..n_ops {
        let dx = (g.next() % 20_000) + 1;
        let dy = (g.next() % 20_000) + 1;
        dists.push(dx * dx + dy * dy);
    }

    let mut angles: Vec<F64> = Vec::with_capacity(n_ops);
    for _ in 0..n_ops {
        let rad = ((g.next() % 628_318) as f64) * 1e-5 - std::f64::consts::PI;
        angles.push(F64(rad.to_bits()));
    }

    let mut indices: Vec<u32> = Vec::with_capacity(n_ops);
    for _ in 0..n_ops {
        indices.push((g.next() % 4097) as u32);
    }

    let bench = |name: &str, f: &mut dyn FnMut() -> u64| {
        // Warmup
        black_box(f());
        let mut best_ns = u128::MAX;
        for _ in 0..5 {
            let t0 = Instant::now();
            black_box(f());
            let ns = t0.elapsed().as_nanos();
            if ns < best_ns {
                best_ns = ns;
            }
        }
        let per = best_ns as f64 / n_ops as f64;
        println!(
            "{name:<28} {per:>7.2} ns/op (best of 5 batch averages; {best_ns} ns for {n_ops})"
        );
    };

    bench("geom::direction(table)", &mut || {
        let mut acc = 0u64;
        for &(dx, dy) in &dirs {
            acc = acc.wrapping_add(u64::from(direction(dx, dy, true)));
        }
        acc
    });

    bench_modes(&bench, "geom::table_root", |mode| {
        let mut acc = 0u64;
        for &d in &dists {
            acc = acc.wrapping_add(u64::from(table_root(d, mode).0));
        }
        acc
    });

    bench("geom::table_root_real(RZ)", &mut || {
        let mut acc = 0u64;
        for &(a, _) in &pairs {
            acc = acc.wrapping_add(table_root_real(a, true, Rounding::TowardZero).0);
        }
        acc
    });

    bench("geom::table_angle_real(RZ)", &mut || {
        let mut acc = 0u64;
        for &(a, b) in &pairs {
            let (t, idx) = table_angle_real(a, b, Rounding::TowardZero);
            acc = acc.wrapping_add(t.0 ^ u64::from(idx.unwrap_or(0)));
        }
        acc
    });

    bench("geom::facing_of_angle(RZ)", &mut || {
        let mut acc = 0u64;
        for (&a, &idx) in angles.iter().zip(&indices) {
            acc =
                acc.wrapping_add(facing_of_angle(a, Some(idx), true, Rounding::TowardZero) as u64);
        }
        acc
    });

    bench("geom::pitch_of_angle(RZ)", &mut || {
        let mut acc = 0u64;
        for (&a, &idx) in angles.iter().zip(&indices) {
            acc = acc.wrapping_add(pitch_of_angle(a, Some(idx), Rounding::TowardZero) as u64);
        }
        acc
    });

    bench("trig::table_index(RZ)", &mut || {
        let mut acc = 0u64;
        for &a in &angles {
            acc = acc.wrapping_add(u64::from(table_index(a, Rounding::TowardZero)));
        }
        acc
    });

    bench("trig::sin_t + cos_t(RZ)", &mut || {
        let mut acc = 0u64;
        for &a in &angles {
            acc = acc.wrapping_add(sin_t(a, Rounding::TowardZero).0);
            acc = acc.wrapping_add(cos_t(a, Rounding::TowardZero).0);
        }
        acc
    });

    bench_modes(&bench, "F64::to_f32", |mode| {
        let mut acc = 0u64;
        for &(a, _) in &pairs {
            acc = acc.wrapping_add(u64::from(a.to_f32(mode).0));
        }
        acc
    });

    bench_modes(&bench, "F64::add", |mode| {
        let mut acc = 0u64;
        for &(a, b) in &pairs {
            acc = acc.wrapping_add(a.add(b, mode).0);
        }
        acc
    });

    bench_modes(&bench, "F64::sub", |mode| {
        let mut acc = 0u64;
        for &(a, b) in &pairs {
            acc = acc.wrapping_add(a.sub(b, mode).0);
        }
        acc
    });

    bench("F64::to_i32_common", &mut || {
        let mut acc = 0u64;
        for &(a, _) in &pairs {
            acc = acc.wrapping_add(a.to_i32_common() as u64);
        }
        acc
    });

    bench("F64::cmp_num", &mut || {
        let mut acc = 0u64;
        for &(a, b) in &pairs {
            acc = acc.wrapping_add(a.cmp_num(b).map_or(3, |o| o as u64));
        }
        acc
    });

    bench("F64::is_nan", &mut || {
        let mut acc = 0u64;
        for &a in &nan_mix {
            acc = acc.wrapping_add(u64::from(a.is_nan()));
        }
        acc
    });
}

/// Independent `u128` Newton integer square root (floor).
fn ref_isqrt(n: u128) -> u128 {
    if n < 2 {
        return n;
    }
    let mut x = 1u128 << (128 - n.leading_zeros()).div_ceil(2);
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            return x;
        }
        x = y;
    }
}

/// Independent `u128` reference for rounding a non-negative integer `n` to
/// single precision (24 significant bits) under `mode`.
fn ref_single_of_integer(n: u64, mode: Rounding) -> u128 {
    if n == 0 {
        return 0;
    }
    let n128 = u128::from(n);
    let len = 128 - n128.leading_zeros();
    if len <= 24 {
        return n128;
    }
    let sh = len - 24;
    let q = n128 >> sh;
    let rem = n128 & ((1u128 << sh) - 1);
    let rounded_q = match mode {
        Rounding::TowardZero => q,
        Rounding::Nearest => {
            let half = 1u128 << (sh - 1);
            if rem > half || (rem == half && (q & 1) == 1) {
                q + 1
            } else {
                q
            }
        }
    };
    rounded_q << sh
}

/// Decodes a non-negative finite integer-valued host `f32` to its exact `u128`.
fn host_f32_to_u128(f: f32) -> u128 {
    let bits = f.to_bits();
    if bits == 0 {
        return 0;
    }
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let sig = u128::from((bits & 0x7f_ffff) | 0x80_0000);
    if exp >= 23 {
        sig << (exp - 23) as u32
    } else {
        sig >> (23 - exp) as u32
    }
}

/// Independent `u128` reference implementation of S-0204 F1 `table_root_parts`.
fn ref_table_root_parts(n: u64, mode: Rounding) -> Option<(u32, u32)> {
    if n == 0 {
        return None;
    }
    let n = ref_single_of_integer(n, mode);
    let len = 128 - n.leading_zeros();
    let z = (len - 1) / 2;
    let r = if len > 14 {
        let top = n >> (len - 14);
        ref_isqrt(top << (len - 14 + 46 - 2 * z))
    } else {
        ref_isqrt(n << (46 - 2 * z))
    };
    Some((r as u32, z))
}

/// Independent reference implementation of S-0204 F1 `table_root`.
fn ref_table_root(n: u64, mode: Rounding) -> F32 {
    match ref_table_root_parts(n, mode) {
        None => F32::ZERO,
        Some((r, z)) => {
            assert!((1 << 23..1 << 24).contains(&r), "R out of range for n={n}");
            assert!(z <= 32, "z out of range for n={n}: z={z}");
            F64::from_parts(false, u128::from(r), z as i32 - 23, Rounding::TowardZero)
                .to_f32(Rounding::TowardZero)
        }
    }
}

/// Independent reference implementation of S-0204 F1 `root_floor` (`table = true`).
fn ref_root_floor(n: u64, mode: Rounding) -> u64 {
    match ref_table_root_parts(n, mode) {
        None => 0,
        Some((r, z)) => {
            if z <= 23 {
                u64::from(r >> (23 - z))
            } else {
                u64::from(r) << (z - 23)
            }
        }
    }
}

/// Verifies `table_root_parts`, `table_root`, and `root_floor` against the
/// independent `u128` S-0204 F1 oracle (and host `u64 as f32` for nearest
/// rounding): exhaustively over `n <= 2^14` and every 14-bit bucket across bit
/// widths `15..=64`, plus halfway, `half - 1`, `half + 1`, and 14-bit bucket /
/// width carry boundaries at every bit width `25..=64`.
// spec: S-0204 F1, S-0205 claims 4 and 5 (table square root of integers: single-precision rounding, 14-bit truncation, 24-bit root)
#[test]
fn table_root_matches_independent_oracle_across_buckets_and_rounding_boundaries() {
    let check = |n: u64| {
        // Cross-check the independent nearest-rounding oracle against host `u64 as f32`.
        assert_eq!(
            ref_single_of_integer(n, Rounding::Nearest),
            host_f32_to_u128(n as f32),
            "oracle single_of_integer(Nearest) mismatch at n={n:#x}"
        );
        for mode in [Rounding::TowardZero, Rounding::Nearest] {
            assert_eq!(
                table_root_parts(n, mode),
                ref_table_root_parts(n, mode),
                "table_root_parts mismatch: n={n:#x}, mode={mode:?}"
            );
            assert_eq!(
                table_root(n, mode),
                ref_table_root(n, mode),
                "table_root mismatch: n={n:#x}, mode={mode:?}"
            );
            assert_eq!(
                root_floor(n, true, mode),
                ref_root_floor(n, mode),
                "root_floor(table=true) mismatch: n={n:#x}, mode={mode:?}"
            );
        }
    };

    // Exhaustive over n <= 2^14 (exact short-argument branch).
    for n in 0..=(1u64 << 14) {
        check(n);
    }

    // Exhaustive over every 14-bit bucket at every bit width 15..=64.
    for len in 15u32..=64 {
        let sh = len - 14;
        for top in (1u64 << 13)..(1u64 << 14) {
            check(top << sh);
        }
    }

    // Rounding boundaries at every bit width 25..=64 where single-precision
    // rounding drops `sh = len - 24` bits: even/odd `t`, halfway (`rem == half`),
    // `half - 1`, `half + 1`, and carries across 14-bit bucket and width boundaries.
    for len in 25u32..=64 {
        let sh = len - 24;
        let half = 1u64 << (sh - 1);
        let max_rem = (1u64 << sh) - 1;
        let ts: [u64; 8] = [
            1u64 << 23,
            (1u64 << 23) + 1,
            (1u64 << 23) | 0x3fe,
            (1u64 << 23) | 0x3ff,
            (((1u64 << 13) + 1234) << 10) | 0x3fe,
            (((1u64 << 13) + 1234) << 10) | 0x3ff,
            (1u64 << 24) - 2,
            (1u64 << 24) - 1,
        ];
        let rems: [u64; 5] = [0, half - 1, half, (half + 1).min(max_rem), max_rem];
        for t in ts {
            for rem in rems {
                check((t << sh) | rem);
            }
        }
    }

    // Explicit nearest-rounding witnesses:
    // - 2^26 - 2 rounds up to 2^26 under Nearest (floor root 8192 vs 8191 under TowardZero).
    let witness_26 = (1u64 << 26) - 2;
    check(witness_26);
    assert_eq!(root_floor(witness_26, true, Rounding::Nearest), 8192);
    assert_eq!(root_floor(witness_26, true, Rounding::TowardZero), 8191);

    // - Nearest-rounding carry boundary into 2^64 (z = 32) and top of u64.
    let carry_at = (1u64 << 39).wrapping_neg();
    for n in [
        carry_at - 2,
        carry_at - 1,
        carry_at,
        carry_at + 1,
        u64::MAX - 1,
        u64::MAX,
    ] {
        check(n);
    }
    assert_eq!(
        table_root_parts(carry_at - 1, Rounding::Nearest).map(|(_, z)| z),
        Some(31)
    );
    assert_eq!(
        table_root_parts(carry_at, Rounding::Nearest).map(|(_, z)| z),
        Some(32)
    );
    assert_eq!(
        table_root_parts(carry_at, Rounding::TowardZero).map(|(_, z)| z),
        Some(31)
    );
}

/// Verifies `table_root_real` direct binary64 packing against `F64::from_parts` +
/// `to_f32` + `to_f64` across every binary32 exponent (zero, subnormal, normal, Inf, NaN)
/// and a boundary fraction matrix.
// spec: S-0105 F1, S-0205 claims 4 and 5 (table square root of real arguments: single-precision narrowing, 14-bit truncation, 24-bit root)
#[test]
fn table_root_real_direct_pack_matches_reference() {
    let reference = |x: F64, table: bool, mode: Rounding| -> F64 {
        let s = x.abs().to_f32(mode);
        let bits = s.0;
        let exp = (bits >> 23) & 0xff;
        let frac = bits & 0x7f_ffff;
        if exp == 0xff {
            return s.to_f64();
        }
        if exp == 0 && frac == 0 {
            return F64::ZERO;
        }
        let (mut m, mut k): (u64, i32) = if exp == 0 {
            (u64::from(frac), -149)
        } else {
            (u64::from(frac | 0x80_0000), exp as i32 - 150)
        };
        while m < (1 << 23) {
            m <<= 1;
            k -= 1;
        }
        let zeta = (23 + k).div_euclid(2);
        let e = k - 2 * zeta + 10 + 46;
        let radicand = if table {
            u128::from(m >> 10) << e
        } else {
            u128::from(m) << (e - 10)
        };
        let r = ref_isqrt(radicand);
        F64::from_parts(false, r, zeta - 23, Rounding::TowardZero)
            .to_f32(Rounding::TowardZero)
            .to_f64()
    };

    let fracs: [u32; 7] = [0, 1, 2, 0x1000, 0x40_0000, 0x7f_fffe, 0x7f_ffff];
    for sign in [0u32, 1u32 << 31] {
        for exp in 0u32..=255 {
            for &frac in &fracs {
                let x = F32(sign | (exp << 23) | frac).to_f64();
                for table in [true, false] {
                    for mode in [Rounding::TowardZero, Rounding::Nearest] {
                        assert_eq!(
                            table_root_real(x, table, mode),
                            reference(x, table, mode),
                            "bits={:#010x} table={table} mode={mode:?}",
                            sign | (exp << 23) | frac
                        );
                    }
                }
            }
        }
    }
}

/// Independent linear-search reference implementation of S-0204 F3 `direction`
/// (`table = true`), returning `(facing, selected_index, facing_without_exceptions)`.
fn ref_direction_f3(dx: i64, dy: i64) -> (u16, Option<u32>, u16) {
    let x = dx;
    let y = -dy;
    let rz = Rounding::TowardZero;
    let h = F64::from_parts(false, 13176795, -23, rz);
    let c1 = F64::from_parts(false, 884279719003555, -49, rz);
    let pi_d = F64::from_parts(false, 884279719003555, -48, rz);
    let c2 = F64::from_parts(true, 5733986146512111, -39, rz);

    let (theta, index) = if x == 0 {
        let t = if y > 0 {
            h
        } else if y < 0 {
            h.negated()
        } else {
            F64::ZERO
        };
        (t, None)
    } else {
        let ax = u128::from(x.unsigned_abs());
        let ay = u128::from(y.unsigned_abs());
        let i = (ay << 27) / (3276705 * ax);
        let (a, idx) = if i <= 4096 {
            (F32(ATAN[i as usize]).to_f64(), Some(i as u32))
        } else {
            (h, None)
        };
        let base = if x > 0 { a } else { pi_d.sub(a, rz) };
        let t = if y < 0 { base.negated() } else { base };
        (t, idx)
    };
    let v = theta.sub(c1, rz).mul(c2, rz);
    let t = v.trunc_i128().unwrap_or(0);
    let base_phi = t.rem_euclid(65536) as i32;
    let mut phi = base_phi;
    if let Some(i) = index
        && i <= 4096
        && ATAN_EXCEPTIONS.contains(&(i as u16))
    {
        let axis = if x > 0 { 16383 } else { 49153 };
        if phi < axis {
            phi += 1;
        } else if phi > axis {
            phi -= 1;
        }
    }
    (phi as u16, index, base_phi as u16)
}

/// Exhaustively verifies `ATAN_EXCEPTIONS` handling in `facing_of_angle` and
/// `pitch_of_angle` across all 4097 table indices plus out-of-range indices,
/// and verifies `geom::direction` on both sides of the `2^37` `u64`/`u128` split.
// spec: S-0204 F3, S-0204 F6 (arctangent table exceptions across facing_of_angle, pitch_of_angle, and direction)
#[test]
fn atan_exceptions_match_linear_search_across_all_callers() {
    let dir_c1 = F64::from_parts(false, 884279719003555, -49, Rounding::TowardZero);
    let dir_c2 = F64::from_parts(true, 5733986146512111, -39, Rounding::TowardZero);

    let ref_facing = |theta: F64, index: Option<u32>, x_pos: bool, mode: Rounding| -> i64 {
        let v = theta.sub(dir_c1, mode).mul(dir_c2, mode);
        let mut phi = v.trunc_i128().unwrap_or(0) as i64;
        if let Some(i) = index
            && i <= 4096
            && ATAN_EXCEPTIONS.contains(&(i as u16))
        {
            let axis = if x_pos { 16383 } else { 49153 };
            let p = phi.rem_euclid(65536);
            if p < axis {
                phi += 1;
            } else if p > axis {
                phi -= 1;
            }
        }
        phi
    };

    let ref_pitch = |alpha: F64, index: Option<u32>, mode: Rounding| -> i64 {
        let ps = alpha
            .sub(dir_c1, mode)
            .mul(dir_c2, mode)
            .trunc_i128()
            .unwrap_or(0) as i64;
        let exc = index.is_some_and(|i| i <= 4096 && ATAN_EXCEPTIONS.contains(&(i as u16)));
        let e = if !exc {
            0
        } else if alpha.gt(F64::ZERO) {
            1
        } else if alpha.lt(F64::ZERO) {
            -1
        } else {
            0
        };
        ps + e
    };

    for i in 0u32..=4098 {
        let a = if i <= 4096 {
            F32(ATAN[i as usize]).to_f64()
        } else {
            F32(ATAN[4096]).to_f64()
        };
        for theta in [a, a.negated(), F64::ZERO] {
            for mode in [Rounding::TowardZero, Rounding::Nearest] {
                for x_pos in [true, false] {
                    assert_eq!(
                        facing_of_angle(theta, Some(i), x_pos, mode),
                        ref_facing(theta, Some(i), x_pos, mode),
                        "facing_of_angle idx={i}"
                    );
                }
                assert_eq!(
                    pitch_of_angle(theta, Some(i), mode),
                    ref_pitch(theta, Some(i), mode),
                    "pitch_of_angle idx={i}"
                );
            }
        }
    }

    // Large integer displacements exercising both sides of the 2^37 u64/u128 split
    // in geom::direction against the independent u128 reference.
    for &(dx, dy) in &[
        (1i64 << 40, -(1i64 << 38)),
        (-(1i64 << 42), 1i64 << 41),
        (1i64 << 50, 1i64 << 48),
        (1i64 << 37, -(1i64 << 37)),
        (1i64 << 60, -(1i64 << 59)),
    ] {
        assert_eq!(dx % (1 << 30), 0);
        assert_eq!(dy % (1 << 30), 0);
        let (want, _, _) = ref_direction_f3(dx, dy);
        assert_eq!(direction(dx, dy, true), want, "dx={dx}, dy={dy}");
        assert_eq!(
            direction(dx, dy, true),
            direction(dx >> 30, dy >> 30, true),
            "dx={dx}, dy={dy}"
        );
    }
    for n in [(1i64 << 37) - 1, 1i64 << 37, i64::MAX / 4] {
        for (dx, dy) in [(n, -n), (-n, n), (n, n), (-n, -n)] {
            let (want, _, _) = ref_direction_f3(dx, dy);
            assert_eq!(direction(dx, dy, true), want, "dx={dx}, dy={dy}");
        }
    }
}

/// Verifies `geom::direction(dx, dy, true)` at every one of the 50
/// `ATAN_EXCEPTIONS` indices and their immediate neighbors `idx - 1` and
/// `idx + 1`, in all four quadrants, across small coordinates (`ax = 10_000`),
/// exact `u64`-path coordinates (`ax = 1 << 27`), and `u128`-path coordinates
/// (`ax = 1 << 37`), against the independent linear-search S-0204 F3 reference.
// spec: S-0204 F3 (direction table index, all 50 arctangent exceptions and neighbors across all four quadrants)
#[test]
fn direction_exercises_every_atan_exception_and_neighbor_in_all_quadrants() {
    let check_all_quadrants = |ax: i64, ay: i64, expected_idx: u32, expect_exception: bool| {
        for (dx, dy) in [(ax, -ay), (ax, ay), (-ax, ay), (-ax, -ay)] {
            let (want, got_idx, no_exc) = ref_direction_f3(dx, dy);
            assert_eq!(
                got_idx,
                Some(expected_idx),
                "displacements ({dx}, {dy}) did not select index {expected_idx}"
            );
            if expect_exception {
                assert_ne!(
                    want, no_exc,
                    "exception index {expected_idx} should shift facing for ({dx}, {dy})"
                );
            } else {
                assert_eq!(
                    want, no_exc,
                    "non-exception index {expected_idx} should not shift facing for ({dx}, {dy})"
                );
            }
            assert_eq!(
                direction(dx, dy, true),
                want,
                "direction({dx}, {dy}, true) mismatch at idx={expected_idx}"
            );
        }
    };

    for &exc in &ATAN_EXCEPTIONS {
        let exc = u32::from(exc);
        for idx in [exc - 1, exc, exc + 1] {
            let is_exc = ATAN_EXCEPTIONS.contains(&(idx as u16));

            // 1. Exact u64 fast-path construction: ax = 2^27, ay = 3276705 * idx + 1.
            let ax_exact = 1i64 << 27;
            let ay_exact = 3_276_705i64 * i64::from(idx) + 1;
            check_all_quadrants(ax_exact, ay_exact, idx, is_exc);

            // 2. Realistic small coordinates: ax = 10_000, smallest integer ay hitting idx.
            let ax_small = 10_000i64;
            let ay_small =
                (3_276_705u128 * (ax_small as u128) * u128::from(idx)).div_ceil(1u128 << 27) as i64;
            check_all_quadrants(ax_small, ay_small, idx, is_exc);

            // 3. Large u128-path construction: ax = 2^37, ay = (3276705 * idx + 1) << 10.
            let ax_wide = 1i64 << 37;
            let ay_wide = ay_exact << 10;
            check_all_quadrants(ax_wide, ay_wide, idx, is_exc);
        }
    }

    // Explicit regression witness for exception index 3993 at small coordinates.
    assert_eq!(direction(10_000, 974_826, true), 32659);
    assert_eq!(
        ref_direction_f3(10_000, 974_826),
        (32659, Some(3993), 32660)
    );
}
