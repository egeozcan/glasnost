//! IEEE 754 binary32 and binary64 arithmetic computed with integers only.
//!
//! S-0205 (number domains) fixes how the original computes in floating
//! point: every arithmetic result is formed with a 53-bit significand
//! (claim 4) and rounded toward zero (claim 5), and a narrowing to single
//! precision rounds toward zero too. With `quirks.chop_rounding` off, results
//! round to nearest, ties to even. A conversion to an integer truncates and
//! wraps (claim 7).
//!
//! The simulation must give bit-identical results on every platform, so no
//! host floating-point unit is involved: values are kept as their bit
//! patterns ([`F64`], [`F32`]) and every operation works on `u64`/`u128`.
//! Results are exact IEEE 754 results under the chosen [`Rounding`], gradual
//! underflow included. NaN results are the canonical quiet NaN.
//!
//! The numeric literals in this file describe the IEEE 754 formats (field
//! widths, exponent bias), not game behaviour.

use serde::{Deserialize, Serialize};

/// How an arithmetic result or a narrowing is rounded (S-0205 claim 5,
/// `quirks.chop_rounding`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Rounding {
    /// Round toward zero (RZ): the original's program-wide mode.
    #[default]
    TowardZero,
    /// Round to nearest, ties to even (RN).
    Nearest,
}

/// A double (binary64) held as its bit pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct F64(pub u64);

/// A single (binary32) held as its bit pattern.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct F32(pub u32);

/// A binary floating-point format.
#[derive(Clone, Copy, Debug)]
struct Fmt {
    /// Significand bits, hidden bit included.
    p: u32,
    /// Exponent of the smallest normal value.
    emin: i32,
    /// Exponent of the largest finite value.
    emax: i32,
}

// nocite: IEEE 754 binary64 layout
const DOUBLE: Fmt = Fmt {
    p: 53,
    emin: -1022,
    emax: 1023,
};

// nocite: IEEE 754 binary32 layout
const SINGLE: Fmt = Fmt {
    p: 24,
    emin: -126,
    emax: 127,
};

impl Fmt {
    fn frac_bits(self) -> u32 {
        self.p - 1
    }

    fn exp_mask(self) -> u64 {
        // nocite: IEEE 754 layout (all-ones exponent field)
        let ebits = if self.p == DOUBLE.p { 11 } else { 8 };
        (1u64 << ebits) - 1
    }

    fn sign_bit(self) -> u64 {
        // nocite: IEEE 754 layout (sign is the top bit)
        let total = if self.p == DOUBLE.p { 64 } else { 32 };
        1u64 << (total - 1)
    }

    fn quiet_nan(self) -> u64 {
        (self.exp_mask() << self.frac_bits()) | (1u64 << (self.frac_bits() - 1))
    }

    fn infinity(self, neg: bool) -> u64 {
        let m = self.exp_mask() << self.frac_bits();
        if neg { m | self.sign_bit() } else { m }
    }

    fn zero(self, neg: bool) -> u64 {
        if neg { self.sign_bit() } else { 0 }
    }

    fn max_finite(self, neg: bool) -> u64 {
        let m = ((self.exp_mask() - 1) << self.frac_bits()) | ((1u64 << self.frac_bits()) - 1);
        if neg { m | self.sign_bit() } else { m }
    }
}

/// A decoded value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Val {
    Zero(bool),
    /// `(-1)^neg × m × 2^e`, with `m` nonzero (normalised or subnormal).
    Finite {
        neg: bool,
        m: u64,
        e: i32,
    },
    Inf(bool),
    NaN,
}

fn decode(f: Fmt, bits: u64) -> Val {
    let neg = bits & f.sign_bit() != 0;
    let fb = f.frac_bits();
    let frac = bits & ((1u64 << fb) - 1);
    let ef = (bits >> fb) & f.exp_mask();
    let bias = f.emax;
    if ef == f.exp_mask() {
        return if frac == 0 { Val::Inf(neg) } else { Val::NaN };
    }
    if ef == 0 {
        if frac == 0 {
            return Val::Zero(neg);
        }
        return Val::Finite {
            neg,
            m: frac,
            e: f.emin - fb as i32,
        };
    }
    Val::Finite {
        neg,
        m: frac | (1u64 << fb),
        e: ef as i32 - bias - fb as i32,
    }
}

/// Rounds `(-1)^neg × m × 2^e` to format `f`. When `m`'s lowest bit is a
/// *jam* bit (set because nonzero bits were shifted out), the caller must
/// leave at least two bits below the precision kept, which every operation
/// here does by working with a wide `m`.
fn round_pack(f: Fmt, neg: bool, m: u128, e: i32, mode: Rounding) -> u64 {
    if m == 0 {
        return f.zero(neg);
    }
    let bits = 128 - m.leading_zeros() as i32;
    let p = f.p as i32;
    let mut shift = bits - p;
    // Exponent of the lowest kept bit.
    let mut e_lo = e + shift;
    let e_lo_min = f.emin - (p - 1);
    if e_lo < e_lo_min {
        shift += e_lo_min - e_lo;
        e_lo = e_lo_min;
    }
    let mut q: u128;
    if shift <= 0 {
        q = m << (-shift) as u32;
    } else if shift >= 128 {
        // Everything is below the kept precision.
        q = match mode {
            Rounding::TowardZero => 0,
            Rounding::Nearest => 0,
        };
    } else {
        let s = shift as u32;
        q = m >> s;
        let rem = m & ((1u128 << s) - 1);
        if mode == Rounding::Nearest {
            let half = 1u128 << (s - 1);
            if rem > half || (rem == half && q & 1 == 1) {
                q += 1;
            }
        }
    }
    if q >> f.p != 0 {
        q >>= 1;
        e_lo += 1;
    }
    // Leading bit's exponent.
    let top = e_lo + p - 1;
    if q == 0 {
        return f.zero(neg);
    }
    if q >> (f.p - 1) != 0 && top > f.emax {
        return match mode {
            Rounding::TowardZero => f.max_finite(neg),
            Rounding::Nearest => f.infinity(neg),
        };
    }
    let fb = f.frac_bits();
    let q = q as u64;
    let magnitude = if q >> fb == 0 {
        // Subnormal (e_lo is at its minimum).
        q
    } else {
        let biased = (top + f.emax) as u64;
        (biased << fb) | (q & ((1u64 << fb) - 1))
    };
    if neg {
        magnitude | f.sign_bit()
    } else {
        magnitude
    }
}

/// Shifts `m` right by `s` with a jam bit.
fn shr_jam(m: u128, s: u32) -> u128 {
    if s == 0 {
        m
    } else if s >= 128 {
        u128::from(m != 0)
    } else {
        let lost = m & ((1u128 << s) - 1);
        (m >> s) | u128::from(lost != 0)
    }
}

// nocite: IEEE 754 binary64 field layout masks
const F64_SIGN_BIT: u64 = 1u64 << 63;
const F64_MAG_MASK: u64 = !F64_SIGN_BIT;
const F64_EXP_MASK: u64 = 0x7ff;
const F64_FRAC_MASK: u64 = (1u64 << 52) - 1;
const F64_HIDDEN_BIT: u64 = 1u64 << 52;
const F64_INF_MAG: u64 = 0x7ff0_0000_0000_0000;
const F64_MAX_FINITE_MAG: u64 = 0x7fef_ffff_ffff_ffff;

// nocite: IEEE 754 binary32 field layout masks
const F32_MAG_MASK: u32 = 0x7fff_ffff;
const F32_INF_MAG: u32 = 0x7f80_0000;

/// Extra bits kept below the operands in additions and divisions.
// nocite: working precision of this implementation, not game behaviour
const GUARD: u32 = 70;

/// Fast `u64` addition for normal finite binary64 operands (and signed zeros),
/// falling back to [`add_impl_slow`] for subnormals, infinities, NaNs and
/// subnormal underflow.
fn add_f64(a: u64, b: u64, mode: Rounding) -> u64 {
    let mag_a = a & F64_MAG_MASK;
    let mag_b = b & F64_MAG_MASK;
    let exp_a = mag_a >> 52;
    let exp_b = mag_b >> 52;

    if exp_a.wrapping_sub(1) >= 0x7fe || exp_b.wrapping_sub(1) >= 0x7fe {
        if mag_a == 0 {
            if mag_b == 0 {
                // -0.0 + -0.0 = -0.0; every other signed-zero sum is +0.0.
                return a & b;
            }
            if exp_b < F64_EXP_MASK {
                return b;
            }
        } else if mag_b == 0 && exp_a < F64_EXP_MASK {
            return a;
        }
        return add_impl_slow(DOUBLE, a, b, mode);
    }

    let (sign_big, mag_big, exp_big, mag_small, exp_small) = if mag_a >= mag_b {
        (a & F64_SIGN_BIT, mag_a, exp_a, mag_b, exp_b)
    } else {
        (b & F64_SIGN_BIT, mag_b, exp_b, mag_a, exp_a)
    };
    let same_sign = (a ^ b) & F64_SIGN_BIT == 0;
    let d = exp_big - exp_small;

    // 53-bit significands aligned to 56 bits: 53 significand + guard/round/sticky.
    let a_big = ((mag_big & F64_FRAC_MASK) | F64_HIDDEN_BIT) << 3;
    let m_small = (mag_small & F64_FRAC_MASK) | F64_HIDDEN_BIT;
    let a_small = if d <= 3 {
        m_small << (3 - d)
    } else if d < 55 {
        let s = d - 3;
        let lost = m_small & ((1u64 << s) - 1);
        (m_small >> s) | u64::from(lost != 0)
    } else {
        1
    };

    let (sig, exp_out) = if same_sign {
        let sum = a_big + a_small;
        if sum >= (1u64 << 56) {
            let e = exp_big + 1;
            if e >= F64_EXP_MASK {
                return match mode {
                    Rounding::TowardZero => sign_big | F64_MAX_FINITE_MAG,
                    Rounding::Nearest => sign_big | F64_INF_MAG,
                };
            }
            ((sum >> 1) | (sum & 1), e)
        } else {
            (sum, exp_big)
        }
    } else {
        let diff = a_big - a_small;
        if diff == 0 {
            // Exact cancellation x + (-x) is +0.0 under both RN and RZ.
            return 0;
        }
        let shift = u64::from(diff.leading_zeros() - 8);
        if exp_big <= shift {
            return add_impl_slow(DOUBLE, a, b, mode);
        }
        (diff << shift, exp_big - shift)
    };

    // sig is normalised in [2^55, 2^56) with 1 <= exp_out <= 0x7fe.
    let q = sig >> 3;
    let rem = sig & 7;
    let round_up = mode == Rounding::Nearest && (rem + (q & 1) > 4);
    // q carries the hidden bit at bit 52, so ((exp_out - 1) << 52) + q packs exp_out
    // and frac, and adding 1 on carry increments exp_out (into 0x7ff = Inf under RN).
    sign_big | (((exp_out - 1) << 52) + q + u64::from(round_up))
}

#[cold]
#[inline(never)]
fn add_impl_slow(f: Fmt, a: u64, b: u64, mode: Rounding) -> u64 {
    let (va, vb) = (decode(f, a), decode(f, b));
    match (va, vb) {
        (Val::NaN, _) | (_, Val::NaN) => f.quiet_nan(),
        (Val::Inf(x), Val::Inf(y)) => {
            if x == y {
                f.infinity(x)
            } else {
                f.quiet_nan()
            }
        }
        (Val::Inf(x), _) | (_, Val::Inf(x)) => f.infinity(x),
        (Val::Zero(x), Val::Zero(y)) => f.zero(x && y),
        (Val::Zero(_), _) => b,
        (_, Val::Zero(_)) => a,
        (
            Val::Finite {
                neg: na,
                m: ma,
                e: ea,
            },
            Val::Finite {
                neg: nb,
                m: mb,
                e: eb,
            },
        ) => {
            // Order by magnitude exponent of the leading bit.
            let lead = |m: u64, e: i32| e + 64 - m.leading_zeros() as i32;
            let (big, small) = if (lead(ma, ea), ma << ma.leading_zeros())
                >= (lead(mb, eb), mb << mb.leading_zeros())
            {
                ((na, ma, ea), (nb, mb, eb))
            } else {
                ((nb, mb, eb), (na, ma, ea))
            };
            let (nbig, mbig, ebig) = big;
            let (nsmall, msmall, esmall) = small;
            let base = ebig - GUARD as i32;
            let abig = u128::from(mbig) << GUARD;
            let d = esmall - base;
            let asmall = if d >= 0 {
                let d = d as u32;
                if d >= 64 {
                    // Cannot happen for finite inputs of one format with the
                    // big operand chosen above; keep exact anyway.
                    u128::from(msmall) << d.min(GUARD + 53)
                } else {
                    u128::from(msmall) << d
                }
            } else {
                shr_jam(u128::from(msmall), (-d) as u32)
            };
            if nbig == nsmall {
                round_pack(f, nbig, abig + asmall, base, mode)
            } else if abig >= asmall {
                let diff = abig - asmall;
                if diff == 0 {
                    return f.zero(false);
                }
                round_pack(f, nbig, diff, base, mode)
            } else {
                round_pack(f, nsmall, asmall - abig, base, mode)
            }
        }
    }
}

fn mul_impl(f: Fmt, a: u64, b: u64, mode: Rounding) -> u64 {
    let (va, vb) = (decode(f, a), decode(f, b));
    match (va, vb) {
        (Val::NaN, _) | (_, Val::NaN) => f.quiet_nan(),
        (Val::Inf(x), Val::Zero(_)) | (Val::Zero(_), Val::Inf(x)) => {
            let _ = x;
            f.quiet_nan()
        }
        (Val::Inf(x), Val::Inf(y)) => f.infinity(x != y),
        (Val::Inf(x), Val::Finite { neg, .. }) | (Val::Finite { neg, .. }, Val::Inf(x)) => {
            f.infinity(x != neg)
        }
        (Val::Zero(x), Val::Zero(y)) => f.zero(x != y),
        (Val::Zero(x), Val::Finite { neg, .. }) | (Val::Finite { neg, .. }, Val::Zero(x)) => {
            f.zero(x != neg)
        }
        (
            Val::Finite {
                neg: na,
                m: ma,
                e: ea,
            },
            Val::Finite {
                neg: nb,
                m: mb,
                e: eb,
            },
        ) => {
            // The exact product; widen so that a jam-free result keeps two
            // bits below the precision even for subnormal operands.
            let m = u128::from(ma) * u128::from(mb);
            round_pack(f, na != nb, m << 2, ea + eb - 2, mode)
        }
    }
}

fn div_impl(f: Fmt, a: u64, b: u64, mode: Rounding) -> u64 {
    let (va, vb) = (decode(f, a), decode(f, b));
    match (va, vb) {
        (Val::NaN, _) | (_, Val::NaN) => f.quiet_nan(),
        (Val::Inf(_), Val::Inf(_)) | (Val::Zero(_), Val::Zero(_)) => f.quiet_nan(),
        (Val::Inf(x), Val::Zero(y)) => f.infinity(x != y),
        (Val::Inf(x), Val::Finite { neg, .. }) => f.infinity(x != neg),
        (Val::Zero(x), Val::Inf(y)) => f.zero(x != y),
        (Val::Finite { neg, .. }, Val::Inf(y)) => f.zero(neg != y),
        (Val::Zero(x), Val::Finite { neg, .. }) => f.zero(x != neg),
        (Val::Finite { neg, .. }, Val::Zero(y)) => f.infinity(neg != y),
        (
            Val::Finite {
                neg: na,
                m: ma,
                e: ea,
            },
            Val::Finite {
                neg: nb,
                m: mb,
                e: eb,
            },
        ) => {
            // Normalise both significands to 64 bits.
            let sa = ma.leading_zeros();
            let sb = mb.leading_zeros();
            let na_m = u128::from(ma << sa);
            let nb_m = u128::from(mb << sb);
            let num = na_m << 63;
            let q = num / nb_m;
            let r = num % nb_m;
            let q = (q << 1) | u128::from(r != 0);
            let e = (ea - sa as i32) - (eb - sb as i32) - 63 - 1;
            round_pack(f, na != nb, q, e, mode)
        }
    }
}

/// Monotone signed ordering key for a non-NaN binary64 value (`mag = bits & F64_MAG_MASK`).
/// Maps both `-0.0` and `+0.0` to `0` while preserving exact numeric order on `[-Inf, +Inf]`.
#[inline]
fn order_key_f64(bits: u64, mag: u64) -> i64 {
    if (bits as i64) < 0 {
        -(mag as i64)
    } else {
        mag as i64
    }
}

impl F64 {
    /// Positive zero.
    pub const ZERO: F64 = F64(0);

    /// Whether the value is a NaN.
    #[inline]
    pub fn is_nan(self) -> bool {
        (self.0 & F64_MAG_MASK) > F64_INF_MAG
    }

    /// Whether the sign bit is set.
    pub fn is_sign_negative(self) -> bool {
        self.0 & DOUBLE.sign_bit() != 0
    }

    /// The exact value of an integer, rounded when its magnitude needs more
    /// than 53 bits.
    pub fn from_i64(v: i64, mode: Rounding) -> F64 {
        let neg = v < 0;
        let a = v.unsigned_abs();
        if a == 0 {
            return F64(0);
        }
        if a < 1 << 53 {
            // Exact: the leading bit sets the exponent, the rest is the fraction.
            let lead = 63 - a.leading_zeros();
            let frac = (a << (52 - lead)) & ((1 << 52) - 1);
            let bits = ((u64::from(lead) + 1023) << 52) | frac;
            return F64(if neg { bits | 1 << 63 } else { bits });
        }
        F64(round_pack(
            DOUBLE,
            neg,
            u128::from(v.unsigned_abs()) << 2,
            -2,
            mode,
        ))
    }

    /// `m × 2^e` exactly, rounded to a double.
    pub fn from_parts(neg: bool, m: u128, e: i32, mode: Rounding) -> F64 {
        let lead = 128 - m.leading_zeros();
        if m == 0 {
            return F64(DOUBLE.zero(neg));
        }
        // Make room for two rounding bits when `m` is narrow.
        if lead < 126 {
            F64(round_pack(DOUBLE, neg, m << 2, e - 2, mode))
        } else {
            F64(round_pack(DOUBLE, neg, m, e, mode))
        }
    }

    /// `self + other`.
    #[inline]
    pub fn add(self, other: F64, mode: Rounding) -> F64 {
        F64(add_f64(self.0, other.0, mode))
    }

    /// `self − other`.
    #[inline]
    pub fn sub(self, other: F64, mode: Rounding) -> F64 {
        F64(add_f64(self.0, other.negated().0, mode))
    }

    /// `self × other`.
    pub fn mul(self, other: F64, mode: Rounding) -> F64 {
        F64(mul_impl(DOUBLE, self.0, other.0, mode))
    }

    /// `self ÷ other`.
    pub fn div(self, other: F64, mode: Rounding) -> F64 {
        F64(div_impl(DOUBLE, self.0, other.0, mode))
    }

    /// The negation (sign flip, exact).
    pub fn negated(self) -> F64 {
        F64(self.0 ^ DOUBLE.sign_bit())
    }

    /// The magnitude (sign cleared, exact).
    pub fn abs(self) -> F64 {
        F64(self.0 & !DOUBLE.sign_bit())
    }

    /// The narrowing to single precision (S-0205 claim 5).
    #[inline]
    pub fn to_f32(self, mode: Rounding) -> F32 {
        let bits = self.0;
        let sign = ((bits >> 32) as u32) & 0x8000_0000;
        let exp = ((bits >> 52) & F64_EXP_MASK) as u32;
        if (897..=1150).contains(&exp) {
            let frac = bits & F64_FRAC_MASK;
            let frac23 = (frac >> 29) as u32;
            let mut mag = ((exp - 896) << 23) | frac23;
            if mode == Rounding::Nearest {
                let rem = frac & 0x1fff_ffff;
                mag += u32::from(rem + u64::from(frac23 & 1) > 0x1000_0000);
            }
            return F32(sign | mag);
        }
        if (bits & F64_MAG_MASK) == 0 {
            return F32(sign);
        }
        to_f32_slow(bits, mode)
    }

    /// Truncation toward zero to a whole number, as an `i128` (exact for
    /// every finite double below 2^127 in magnitude); `None` for NaN,
    /// infinities and larger values.
    pub fn trunc_i128(self) -> Option<i128> {
        match decode(DOUBLE, self.0) {
            Val::Zero(_) => Some(0),
            Val::Finite { neg, m, e } => {
                let mag: i128 = if e >= 0 {
                    // nocite: i128 range (m < 2^53, so m × 2^74 < 2^127)
                    if e > 74 {
                        return None;
                    }
                    i128::from(m) << e
                } else if e <= -64 {
                    0
                } else {
                    i128::from(m >> (-e) as u32)
                };
                Some(if neg { -mag } else { mag })
            }
            _ => None,
        }
    }

    /// The conversion to an integer of S-0205 claim 7, common form: the
    /// value truncated toward zero and wrapped modulo 2^32 when its
    /// magnitude is below 2^63; 0 otherwise (infinities and NaN included).
    #[inline]
    pub fn to_i32_common(self) -> i32 {
        // spec: S-0205 claim 7 (zero at 2^63 and above; truncate and wrap below)
        let bits = self.0;
        let biased_exp = (bits >> 52) & F64_EXP_MASK;
        let exp = biased_exp.wrapping_sub(1023);
        if exp >= 63 {
            return 0;
        }
        let m = (bits & F64_FRAC_MASK) | F64_HIDDEN_BIT;
        let mag = if exp <= 52 {
            m >> (52 - exp)
        } else {
            m << (exp - 52)
        };
        let wrapped = mag as u32;
        if (bits as i64) < 0 {
            wrapped.wrapping_neg() as i32
        } else {
            wrapped as i32
        }
    }

    /// The conversion of S-0205 claim 7, 32-bit form: the truncated value in
    /// range, −2147483648 otherwise.
    pub fn to_i32_32bit(self) -> i32 {
        match self.trunc_i128() {
            // spec: S-0205 claim 7 (32-bit form)
            Some(t) if (i128::from(i32::MIN)..=i128::from(i32::MAX)).contains(&t) => t as i32,
            _ => i32::MIN,
        }
    }

    /// Exact numeric comparison (S-0205 claim 4); `None` when either is NaN.
    #[inline]
    pub fn cmp_num(self, other: F64) -> Option<std::cmp::Ordering> {
        let mag_a = self.0 & F64_MAG_MASK;
        let mag_b = other.0 & F64_MAG_MASK;
        if mag_a > F64_INF_MAG || mag_b > F64_INF_MAG {
            return None;
        }
        Some(order_key_f64(self.0, mag_a).cmp(&order_key_f64(other.0, mag_b)))
    }

    /// `self < other`, exact.
    pub fn lt(self, other: F64) -> bool {
        self.cmp_num(other) == Some(std::cmp::Ordering::Less)
    }

    /// `self ≤ other`, exact.
    pub fn le(self, other: F64) -> bool {
        matches!(
            self.cmp_num(other),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        )
    }

    /// `self > other`, exact.
    pub fn gt(self, other: F64) -> bool {
        other.lt(self)
    }

    /// `self ≥ other`, exact.
    pub fn ge(self, other: F64) -> bool {
        other.le(self)
    }

    /// Numeric equality, exact (+0 equals −0; NaN equals nothing).
    pub fn eq_num(self, other: F64) -> bool {
        self.cmp_num(other) == Some(std::cmp::Ordering::Equal)
    }

    /// The smaller of two values (the first when equal).
    pub fn min(self, other: F64) -> F64 {
        if other.lt(self) { other } else { self }
    }

    /// The larger of two values (the first when equal).
    pub fn max(self, other: F64) -> F64 {
        if other.gt(self) { other } else { self }
    }

    /// The exact value as `(neg, m, e)` with `value = (-1)^neg × m × 2^e`;
    /// `None` for zero, infinities and NaN.
    pub fn parts(self) -> Option<(bool, u64, i32)> {
        match decode(DOUBLE, self.0) {
            Val::Finite { neg, m, e } => Some((neg, m, e)),
            _ => None,
        }
    }
}

impl F32 {
    /// Positive zero.
    pub const ZERO: F32 = F32(0);

    /// The exact widening to double precision (S-0205 claim 4).
    #[inline]
    pub fn to_f64(self) -> F64 {
        let exp = (self.0 >> 23) & 0xff;
        if (1..0xff).contains(&exp) {
            // A normal single: rebias the exponent, widen the fraction.
            let sign = u64::from(self.0 >> 31) << 63;
            let frac = u64::from(self.0 & 0x7f_ffff) << 29;
            return F64(sign | ((u64::from(exp) + 1023 - 127) << 52) | frac);
        }
        match decode(SINGLE, u64::from(self.0)) {
            Val::NaN => F64(DOUBLE.quiet_nan()),
            Val::Inf(n) => F64(DOUBLE.infinity(n)),
            Val::Zero(n) => F64(DOUBLE.zero(n)),
            Val::Finite { neg, m, e } => F64(round_pack(
                DOUBLE,
                neg,
                u128::from(m) << 2,
                e - 2,
                Rounding::TowardZero,
            )),
        }
    }

    /// Whether the value is a NaN.
    #[inline]
    pub fn is_nan(self) -> bool {
        (self.0 & F32_MAG_MASK) > F32_INF_MAG
    }

    /// Computes `self.to_f64().add(rhs.to_f64(), mode).to_f32(mode)` directly
    /// in `u64` integer arithmetic for non-negative normal operands (the
    /// common case in path search), falling back to the full binary64 path
    /// for zeros, negatives, subnormals, infinities, NaNs and overflow.
    ///
    /// Exact bit-for-bit proof: for two positive normal `F32`s with `a >= b`
    /// and exponent difference `d = ea - eb`:
    /// - If `d >= 25`, `0 < b < 0.5 * ulp_f32(a)`, so neither `TowardZero` nor
    ///   `Nearest` changes `a` (even through an exact intermediate `F64` sum).
    /// - If `d <= 24`, `(ma << d) + mb` has at most `24 + 24 + 1 = 49 <= 53`
    ///   bits, so the binary64 sum is mathematically exact with zero rounding
    ///   error, and rounding directly to 24 bits is bit-identical to rounding
    ///   via binary64.
    #[inline]
    pub fn add_via_f64(self, rhs: F32, mode: Rounding) -> F32 {
        let a = self.0;
        let b = rhs.0;
        // Fast path: both non-negative normal finite binary32 values.
        // nocite: IEEE 754 binary32 sign bit, exponent mask and field layout
        if ((a | b) & 0x8000_0000) == 0 {
            let ea = a >> 23; // nocite: IEEE 754 binary32 fraction width
            let eb = b >> 23; // nocite: IEEE 754 binary32 fraction width
            // nocite: IEEE 754 binary32 normal biased exponent range [1, 254]
            if ea.wrapping_sub(1) < 254 && eb.wrapping_sub(1) < 254 {
                let (big, e_big, small, e_small) = if a >= b {
                    (a, ea, b, eb)
                } else {
                    (b, eb, a, ea)
                };
                let d = e_big - e_small;
                // nocite: IEEE 754 binary32 significand width + 1 (d >= 25 => b < 0.5 ulp(a))
                if d >= 25 {
                    return F32(big);
                }
                // nocite: IEEE 754 binary32 fraction mask and implicit leading bit
                let m_big = u64::from((big & 0x7f_ffff) | 0x80_0000);
                // nocite: IEEE 754 binary32 fraction mask and implicit leading bit
                let m_small = u64::from((small & 0x7f_ffff) | 0x80_0000);
                let sum = (m_big << d) + m_small;
                // `sum` has top bit at bit `23 + d` or `24 + d` (carry).
                let carry = u32::from((sum >> (24 + d)) != 0); // nocite: IEEE 754 binary32 significand width
                let shift = d + carry;
                let mut e_out = e_big + carry;
                let mut q = (sum >> shift) as u32;
                if mode == Rounding::Nearest && shift > 0 {
                    let rem = sum & ((1u64 << shift) - 1);
                    let half = 1u64 << (shift - 1);
                    if rem > half || (rem == half && (q & 1) == 1) {
                        q += 1;
                        // nocite: IEEE 754 binary32 significand carry threshold (2^24)
                        if q >= 0x0100_0000 {
                            q >>= 1;
                            e_out += 1;
                        }
                    }
                }
                // nocite: IEEE 754 binary32 max finite biased exponent is 254
                if e_out >= 255 {
                    return match mode {
                        // nocite: IEEE 754 binary32 max finite and +infinity bit patterns
                        Rounding::TowardZero => F32(0x7f7f_ffff),
                        Rounding::Nearest => F32(F32_INF_MAG),
                    };
                }
                // nocite: IEEE 754 binary32 exponent shift and fraction mask
                return F32((e_out << 23) | (q & 0x7f_ffff));
            }
            // Fast handle for +0.0 + finite (or +0.0 + +0.0).
            if a == 0 && eb < 255 {
                // nocite: IEEE 754 binary32 non-NaN/Inf biased exponent check
                return rhs;
            }
            if b == 0 && ea < 255 {
                // nocite: IEEE 754 binary32 non-NaN/Inf biased exponent check
                return self;
            }
        }
        self.to_f64().add(rhs.to_f64(), mode).to_f32(mode)
    }
}

#[cold]
#[inline(never)]
fn to_f32_slow(bits: u64, mode: Rounding) -> F32 {
    match decode(DOUBLE, bits) {
        Val::NaN => F32(SINGLE.quiet_nan() as u32),
        Val::Inf(n) => F32(SINGLE.infinity(n) as u32),
        Val::Zero(n) => F32(SINGLE.zero(n) as u32),
        Val::Finite { neg, m, e } => {
            F32(round_pack(SINGLE, neg, u128::from(m) << 2, e - 2, mode) as u32)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RZ: Rounding = Rounding::TowardZero;
    const RN: Rounding = Rounding::Nearest;

    // Host floats are allowed in tests: they serve as an RN oracle.
    #[allow(clippy::disallowed_types, clippy::float_arithmetic)]
    fn h(x: f64) -> F64 {
        F64(x.to_bits())
    }

    #[allow(clippy::disallowed_types)]
    fn back(x: F64) -> f64 {
        f64::from_bits(x.0)
    }

    /// A small deterministic generator for test inputs.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }
    }

    #[allow(clippy::disallowed_types, clippy::float_arithmetic, clippy::float_cmp)]
    #[test]
    fn nearest_matches_host_on_random_bits() {
        let mut g = Lcg(12345);
        for i in 0..200_000 {
            let mut a = g.next();
            let mut b = g.next();
            if i % 3 == 0 {
                // Keep exponents close so that cancellation is exercised.
                b = (a & 0xFFF0_0000_0000_0000) | (b & 0x000F_FFFF_FFFF_FFFF);
            }
            if i % 7 == 0 {
                a &= 0x800F_FFFF_FFFF_FFFF; // subnormal
            }
            let (x, y) = (f64::from_bits(a), f64::from_bits(b));
            let check = |got: F64, want: f64| {
                if want.is_nan() {
                    assert!(got.is_nan());
                } else {
                    assert_eq!(got.0, want.to_bits(), "{x:e} {y:e}");
                }
            };
            check(F64(a).add(F64(b), RN), x + y);
            check(F64(a).sub(F64(b), RN), x - y);
            check(F64(a).mul(F64(b), RN), x * y);
            check(F64(a).div(F64(b), RN), x / y);
            let n = F64(a).to_f32(RN);
            let want = x as f32;
            if want.is_nan() {
                assert!(n.is_nan());
            } else {
                assert_eq!(n.0, want.to_bits());
            }
        }
    }

    /// Toward zero: the result never exceeds the exact value in magnitude
    /// and is within one ulp of the nearest result.
    #[allow(clippy::disallowed_types, clippy::float_arithmetic)]
    #[test]
    fn toward_zero_is_nearest_or_one_below() {
        let mut g = Lcg(999);
        for _ in 0..100_000 {
            let a = (g.next() >> 2) | 0x3000_0000_0000_0000; // moderate range
            let b = (g.next() >> 2) | 0x3000_0000_0000_0000;
            for (rz, rn) in [
                (F64(a).add(F64(b), RZ), F64(a).add(F64(b), RN)),
                (F64(a).mul(F64(b), RZ), F64(a).mul(F64(b), RN)),
                (F64(a).div(F64(b), RZ), F64(a).div(F64(b), RN)),
            ] {
                let d = rn.0 as i128 - rz.0 as i128;
                assert!(d == 0 || d == 1, "positive values: RZ is RN or one below");
            }
        }
    }

    // spec: S-0205 claim 5 (rounding toward zero vs to nearest)
    #[test]
    fn third_toward_zero_and_nearest() {
        let one = F64::from_i64(1, RZ);
        let three = F64::from_i64(3, RZ);
        let rz = one.div(three, RZ);
        let rn = one.div(three, RN);
        assert_eq!(rz.0, 0x3FD5_5555_5555_5555);
        assert_eq!(rn.0, 0x3FD5_5555_5555_5555);
        let ten = F64::from_i64(10, RZ);
        assert_eq!(one.div(ten, RZ).0, 0x3FB9_9999_9999_9999);
        assert_eq!(one.div(ten, RN).0, 0x3FB9_9999_9999_999A);
    }

    // spec: S-0205 claim 7 (the conversion examples)
    #[allow(clippy::disallowed_types)]
    #[test]
    fn conversion_examples() {
        let c = |x: i64| F64::from_i64(x, RZ).to_i32_common();
        assert_eq!(c(2147483648), -2147483648);
        assert_eq!(c(3000000000), -1294967296);
        assert_eq!(c(-3000000000), 1294967296);
        assert_eq!(c(4294967301), 5);
        assert_eq!(h(2.9).to_i32_common(), 2);
        assert_eq!(h(-2.9).to_i32_common(), -2);
        assert_eq!(h(9.3e18).to_i32_common(), 0);
        assert_eq!(h(f64::INFINITY).to_i32_common(), 0);
        assert_eq!(h(f64::NAN).to_i32_common(), 0);
        assert_eq!(h(3e9).to_i32_32bit(), i32::MIN);
        assert_eq!(h(-2.5).to_i32_32bit(), -2);
    }

    // spec: S-0205 Formulas (adding one half: 0.49999999999999994 gives 0 under RZ, 1 under RN)
    #[allow(clippy::disallowed_types)]
    #[test]
    fn adding_one_half() {
        let x = h(0.49999999999999994);
        let half = h(0.5);
        assert_eq!(x.add(half, RZ).to_i32_common(), 0);
        assert_eq!(x.add(half, RN).to_i32_common(), 1);
        assert_eq!(h(-1.2).add(half, RZ).to_i32_common(), 0);
        assert_eq!(h(-1.7).add(half, RZ).to_i32_common(), -1);
    }

    // spec: S-0205 Formulas (adding one half: an out-of-range rounded sum takes claim 7's common form, wrap and zero result)
    #[allow(clippy::disallowed_types)]
    #[test]
    fn adding_one_half_out_of_range() {
        let half = h(0.5);
        // 2^32 + 5 wraps to 5 (claim 7 wrap from 2^31 up).
        assert_eq!(h(4294967301.0).add(half, RZ).to_i32_common(), 5);
        assert_eq!(h(4294967301.0).add(half, RN).to_i32_common(), 5);
        // 2^63 and above give zero.
        assert_eq!(h(1e19).add(half, RZ).to_i32_common(), 0);
        assert_eq!(h(f64::INFINITY).add(half, RZ).to_i32_common(), 0);
    }

    #[test]
    fn overflow_saturates_toward_zero() {
        let max = F64(0x7FEF_FFFF_FFFF_FFFF);
        assert_eq!(max.add(max, RZ).0, max.0);
        assert_eq!(max.add(max, RN).0, 0x7FF0_0000_0000_0000);
    }

    #[allow(clippy::disallowed_types)]
    #[test]
    fn widen_and_compare() {
        let s = F32(0.3f32.to_bits());
        assert_eq!(back(s.to_f64()), f64::from(0.3f32));
        assert!(h(1.0).lt(h(2.0)));
        assert!(h(-0.0).eq_num(h(0.0)));
        assert!(!h(f64::NAN).le(h(1.0)));
    }

    // Exact conversions: widening every kind of single, and integers on both
    // sides of 2^53, agree with the host.
    #[test]
    #[allow(clippy::disallowed_types, clippy::cast_precision_loss)]
    fn exact_conversions_match_host() {
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..200_000 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let b = (x >> 32) as u32;
            let host = f64::from(f32::from_bits(b));
            if !host.is_nan() {
                assert_eq!(F32(b).to_f64().0, host.to_bits(), "{b:#x}");
            }
            let v = x as i64 >> (x % 40);
            assert_eq!(
                F64::from_i64(v, Rounding::Nearest).0,
                (v as f64).to_bits(),
                "{v}"
            );
        }
        for v in [
            0i64,
            1,
            -1,
            (1 << 53) - 1,
            1 << 53,
            -(1 << 53),
            i64::MIN,
            i64::MAX,
        ] {
            assert_eq!(
                F64::from_i64(v, Rounding::Nearest).0,
                (v as f64).to_bits(),
                "{v}"
            );
        }
    }

    /// Reference `to_i32_common` using `trunc_i128` + `decode`, matching the
    /// pre-fast-path implementation bit-for-bit.
    fn ref_to_i32_common(x: F64) -> i32 {
        let limit: i128 = 1 << 63;
        let at_least_2_63 = match decode(DOUBLE, x.0) {
            Val::Finite { m, e, .. } => e + 64 - m.leading_zeros() as i32 > 63,
            Val::Inf(_) | Val::NaN => true,
            Val::Zero(_) => false,
        };
        match x.trunc_i128() {
            Some(t) if t.abs() < limit && !at_least_2_63 => t as i32,
            _ => 0,
        }
    }

    // spec: S-0205 claims 4 and 5 (double-precision addition and subtraction under round-toward-zero and round-to-nearest)
    #[allow(clippy::disallowed_types, clippy::float_arithmetic, clippy::float_cmp)]
    #[test]
    fn add_fast_path_matches_slow_and_host_matrix_and_fuzz() {
        let check_pair = |a: u64, b: u64| {
            for mode in [RZ, RN] {
                let got = add_f64(a, b, mode);
                let want = add_impl_slow(DOUBLE, a, b, mode);
                assert_eq!(
                    got, want,
                    "add mismatch ({mode:?}): a={a:#018x}, b={b:#018x}"
                );
                // Also verify subtraction via F64::sub.
                let got_sub = F64(a).sub(F64(b), mode).0;
                let want_sub = add_impl_slow(DOUBLE, a, b ^ F64_SIGN_BIT, mode);
                assert_eq!(
                    got_sub, want_sub,
                    "sub mismatch ({mode:?}): a={a:#018x}, b={b:#018x}"
                );
            }
            let (xa, xb) = (f64::from_bits(a), f64::from_bits(b));
            let host_sum = xa + xb;
            let got_rn = F64(a).add(F64(b), RN);
            if host_sum.is_nan() {
                assert!(got_rn.is_nan(), "expected NaN for {a:#018x} + {b:#018x}");
            } else {
                assert_eq!(
                    got_rn.0,
                    host_sum.to_bits(),
                    "host RN mismatch: a={a:#018x} ({xa:e}), b={b:#018x} ({xb:e})"
                );
            }
        };

        // Signed zeros, infinities, NaNs (including signaling/negative/payload NaNs),
        // subnormals, normal boundaries, and max_finite.
        let specials: [u64; 18] = [
            0x0000_0000_0000_0000, // +0.0
            0x8000_0000_0000_0000, // -0.0
            0x0000_0000_0000_0001, // +min subnormal
            0x8000_0000_0000_0001, // -min subnormal
            0x000f_ffff_ffff_ffff, // +max subnormal
            0x800f_ffff_ffff_ffff, // -max subnormal
            0x0010_0000_0000_0000, // +min normal
            0x8010_0000_0000_0000, // -min normal
            0x001f_ffff_ffff_ffff, // exp=1 max frac
            0x0020_0000_0000_0000, // exp=2 min frac
            0x3ff0_0000_0000_0000, // +1.0
            0xbff0_0000_0000_0000, // -1.0
            0x7fef_ffff_ffff_ffff, // +max finite
            0xffef_ffff_ffff_ffff, // -max finite
            0x7ff0_0000_0000_0000, // +Inf
            0xfff0_0000_0000_0000, // -Inf
            0x7ff0_0000_0000_0001, // +sNaN
            0xfff8_0000_0000_0042, // -qNaN with payload
        ];
        for &a in &specials {
            for &b in &specials {
                check_pair(a, b);
            }
        }

        // Every critical exponent difference d in 0..=60, testing power-of-2 big
        // (m_big = 2^52), big = 2^52 + 1, big = 2^53 - 1, and small fractions that
        // hit exact ties, ties ± 1 bit, and odd/even q with sticky bits.
        let big_fracs: [u64; 5] = [0, 1, 2, F64_FRAC_MASK - 1, F64_FRAC_MASK];
        let small_fracs: [u64; 9] = [
            0,
            1,
            2,
            1 << 50,
            (1 << 51) - 1,
            1 << 51,
            (1 << 51) + 1,
            F64_FRAC_MASK - 1,
            F64_FRAC_MASK,
        ];
        for exp_big in [1u64, 2, 3, 52, 53, 54, 55, 1023, 0x7fd, 0x7fe] {
            for d in 0u64..=60 {
                if exp_big <= d {
                    continue;
                }
                let exp_small = exp_big - d;
                for &fb in &big_fracs {
                    for &fs in &small_fracs {
                        let a_pos = (exp_big << 52) | fb;
                        let b_pos = (exp_small << 52) | fs;
                        for (sa, sb) in [
                            (0u64, 0u64),
                            (0, F64_SIGN_BIT),
                            (F64_SIGN_BIT, 0),
                            (F64_SIGN_BIT, F64_SIGN_BIT),
                        ] {
                            check_pair(a_pos | sa, b_pos | sb);
                            check_pair(b_pos | sb, a_pos | sa);
                        }
                    }
                }
            }
        }

        // Adversarial near-cancellation across subnormal boundary and normal range.
        for exp in [1u64, 2, 10, 52, 53, 54, 1023] {
            for shift in 0u32..=52 {
                let delta = 1u64 << shift;
                let a = (exp << 52) | (delta & F64_FRAC_MASK);
                let b = F64_SIGN_BIT | (exp << 52);
                check_pair(a, b);
                check_pair(b, a);
                // Exact cancellation -> +0.0.
                check_pair(a, a ^ F64_SIGN_BIT);
            }
        }

        // Pseudo-random fuzz across all exponent differences and special classes.
        let mut g = Lcg(0xadd5_0f7f_10a7_0001);
        for i in 0..200_000 {
            let mut a = g.next();
            let mut b = g.next();
            let exps = match i % 6 {
                0 => {
                    // Close exponents (d in 0..=4) to hit cancellation & carry.
                    let ea = ((a >> 52) & F64_EXP_MASK).clamp(1, 0x7fe);
                    let eb = ea.saturating_sub(g.next() % 5).max(1);
                    Some((ea, eb))
                }
                1 => {
                    // Boundary d in 50..=58 (guard/round/sticky transition).
                    let ea = ((a >> 52) & F64_EXP_MASK).clamp(60, 0x7fe);
                    let eb = ea - (50 + (g.next() % 9));
                    Some((ea, eb))
                }
                2 => {
                    // Low exponents (1..=60) for subnormal cancellation fallback.
                    Some((1 + (g.next() % 60), 1 + (g.next() % 60)))
                }
                3 => {
                    // High exponents (0x7fc..=0x7fe) for overflow rounding.
                    Some((0x7fc + (g.next() % 3), 0x7fc + (g.next() % 3)))
                }
                _ => None,
            };
            if let Some((ea, eb)) = exps {
                let keep = F64_SIGN_BIT | F64_FRAC_MASK;
                a = (a & keep) | (ea << 52);
                b = (b & keep) | (eb << 52);
            }
            check_pair(a, b);
        }
    }

    // spec: S-0205 claims 4 and 5 (narrowing from double to single precision under round-toward-zero and round-to-nearest)
    #[allow(clippy::disallowed_types, clippy::float_arithmetic, clippy::float_cmp)]
    #[test]
    fn to_f32_fast_path_matches_slow_and_host_matrix() {
        let check = |bits: u64| {
            for mode in [RZ, RN] {
                assert_eq!(
                    F64(bits).to_f32(mode),
                    to_f32_slow(bits, mode),
                    "to_f32 mismatch ({mode:?}): bits={bits:#018x}"
                );
            }
            let host = f64::from_bits(bits) as f32;
            let got = F64(bits).to_f32(RN);
            if host.is_nan() {
                assert!(got.is_nan(), "expected NaN for {bits:#018x}");
            } else {
                assert_eq!(
                    got.0,
                    host.to_bits(),
                    "to_f32 RN host mismatch: bits={bits:#018x}"
                );
            }
        };

        // Every critical exponent including subnormal, underflow/normal boundary (896/897),
        // normal/overflow boundary (1150/1151), and Inf/NaN (2047).
        let exps: [u64; 18] = [
            0, 1, 872, 873, 874, 895, 896, 897, 898, 1022, 1023, 1024, 1149, 1150, 1151, 1152,
            2046, 2047,
        ];
        // Test even/odd frac23 values (0, 1, 2, max-1, max) combined with every
        // critical 29-bit remainder around 0, half (0x1000_0000), and max (0x1fff_ffff).
        let frac23s: [u64; 5] = [0, 1, 2, 0x7f_fffe, 0x7f_ffff];
        let rems: [u64; 7] = [
            0,
            1,
            0x0fff_ffff,
            0x1000_0000,
            0x1000_0001,
            0x1fff_fffe,
            0x1fff_ffff,
        ];
        for sign in [0u64, F64_SIGN_BIT] {
            for &exp in &exps {
                for &f23 in &frac23s {
                    for &rem in &rems {
                        check(sign | (exp << 52) | (f23 << 29) | rem);
                    }
                }
            }
        }
    }

    // spec: S-0205 claim 7 (common-form conversion to integer: truncate and wrap below 2^63, zero at 2^63 and above)
    #[test]
    fn to_i32_common_matches_reference_at_every_exponent() {
        let fracs: [u64; 8] = [
            0,
            1,
            2,
            (1 << 20) + 1,
            1 << 51,
            (1 << 51) | 1,
            F64_FRAC_MASK - 1,
            F64_FRAC_MASK,
        ];
        for sign in [0u64, F64_SIGN_BIT] {
            for exp in 0u64..=2047 {
                for &frac in &fracs {
                    let x = F64(sign | (exp << 52) | frac);
                    assert_eq!(
                        x.to_i32_common(),
                        ref_to_i32_common(x),
                        "to_i32_common mismatch: bits={:#018x} (exp={exp})",
                        x.0
                    );
                }
            }
        }
        // Specific boundary values around 2^63: largest double below 2^63 is 2^63 - 1024.
        let below_2_63 = F64((1085u64 << 52) | F64_FRAC_MASK);
        let at_2_63 = F64(1086u64 << 52);
        assert_eq!(below_2_63.to_i32_common(), -1024);
        assert_eq!(below_2_63.negated().to_i32_common(), 1024);
        assert_eq!(at_2_63.to_i32_common(), 0);
        assert_eq!(at_2_63.negated().to_i32_common(), 0);
    }

    // spec: S-0205 claim 4 (exact numeric comparisons and NaN classification)
    #[allow(clippy::disallowed_types)]
    #[test]
    fn cmp_num_and_is_nan_match_host_matrix() {
        let vals: [u64; 22] = [
            0xfff0_0000_0000_0000, // -Inf
            0xffef_ffff_ffff_ffff, // -max finite
            0xc000_0000_0000_0000, // -2.0
            0xbff0_0000_0000_0000, // -1.0
            0x8010_0000_0000_0000, // -min normal
            0x800f_ffff_ffff_ffff, // -max subnormal
            0x8000_0000_0000_0001, // -min subnormal
            0x8000_0000_0000_0000, // -0.0
            0x0000_0000_0000_0000, // +0.0
            0x0000_0000_0000_0001, // +min subnormal
            0x000f_ffff_ffff_ffff, // +max subnormal
            0x0010_0000_0000_0000, // +min normal
            0x3ff0_0000_0000_0000, // +1.0
            0x4000_0000_0000_0000, // +2.0
            0x7fef_ffff_ffff_ffff, // +max finite
            0x7ff0_0000_0000_0000, // +Inf
            0x7ff0_0000_0000_0001, // +sNaN
            0x7ff8_0000_0000_0000, // +qNaN
            0x7fff_ffff_ffff_ffff, // +max NaN
            0xfff0_0000_0000_0001, // -sNaN
            0xfff8_0000_0000_0000, // -qNaN
            0xffff_ffff_ffff_ffff, // -max NaN
        ];
        for &a in &vals {
            let fa = f64::from_bits(a);
            assert_eq!(F64(a).is_nan(), fa.is_nan(), "F64::is_nan({a:#018x})");
            for &b in &vals {
                let fb = f64::from_bits(b);
                assert_eq!(
                    F64(a).cmp_num(F64(b)),
                    fa.partial_cmp(&fb),
                    "cmp_num({a:#018x}, {b:#018x})"
                );
            }
        }

        let f32_vals: [u32; 10] = [
            0x0000_0000,
            0x8000_0000,
            0x7f7f_ffff,
            0x7f80_0000,
            0x7f80_0001,
            0x7fff_ffff,
            0xff7f_ffff,
            0xff80_0000,
            0xff80_0001,
            0xffff_ffff,
        ];
        for bits in f32_vals {
            assert_eq!(
                F32(bits).is_nan(),
                f32::from_bits(bits).is_nan(),
                "F32::is_nan({bits:#010x})"
            );
        }
    }

    // spec: S-0205 claims 4 and 5 (deterministic canonical quiet NaN bit patterns on arithmetic and narrowing)
    #[test]
    fn nan_canonicalization_exact_bit_patterns() {
        // nocite: IEEE 754 canonical quiet NaN bit patterns (binary64 and binary32)
        const CANON_F64_QNAN: u64 = 0x7ff8_0000_0000_0000;
        const CANON_F32_QNAN: u32 = 0x7fc0_0000;

        let nans: [u64; 8] = [
            0x7ff0_0000_0000_0001, // +sNaN (min payload)
            0x7ff7_ffff_ffff_ffff, // +sNaN (max payload)
            0xfff0_0000_0000_0001, // -sNaN (min payload)
            0xfff7_ffff_ffff_ffff, // -sNaN (max payload)
            0x7ff8_0000_0000_0000, // +qNaN (canonical)
            0x7ff8_1234_5678_9abc, // +qNaN (payload)
            0xfff8_0000_0000_0000, // -qNaN (zero payload)
            0xffff_ffff_ffff_ffff, // -qNaN (all-ones payload)
        ];
        let others: [u64; 6] = [
            0x0000_0000_0000_0000, // +0.0
            0x8000_0000_0000_0000, // -0.0
            0x3ff0_0000_0000_0000, // +1.0
            0xbff0_0000_0000_0000, // -1.0
            0x7ff0_0000_0000_0000, // +Inf
            0xfff0_0000_0000_0000, // -Inf
        ];

        for mode in [RZ, RN] {
            for &nan in &nans {
                assert_eq!(
                    F64(nan).to_f32(mode).0,
                    CANON_F32_QNAN,
                    "to_f32({nan:#018x}, {mode:?})"
                );
                for &other in others.iter().chain(nans.iter()) {
                    assert_eq!(
                        F64(nan).add(F64(other), mode).0,
                        CANON_F64_QNAN,
                        "add({nan:#018x}, {other:#018x}, {mode:?})"
                    );
                    assert_eq!(
                        F64(other).add(F64(nan), mode).0,
                        CANON_F64_QNAN,
                        "add({other:#018x}, {nan:#018x}, {mode:?})"
                    );
                    assert_eq!(
                        F64(nan).sub(F64(other), mode).0,
                        CANON_F64_QNAN,
                        "sub({nan:#018x}, {other:#018x}, {mode:?})"
                    );
                    assert_eq!(
                        F64(other).sub(F64(nan), mode).0,
                        CANON_F64_QNAN,
                        "sub({other:#018x}, {nan:#018x}, {mode:?})"
                    );
                }
            }

            let pos_inf = F64(0x7ff0_0000_0000_0000);
            let neg_inf = F64(0xfff0_0000_0000_0000);
            assert_eq!(pos_inf.add(neg_inf, mode).0, CANON_F64_QNAN);
            assert_eq!(neg_inf.add(pos_inf, mode).0, CANON_F64_QNAN);
            assert_eq!(pos_inf.sub(pos_inf, mode).0, CANON_F64_QNAN);
            assert_eq!(neg_inf.sub(neg_inf, mode).0, CANON_F64_QNAN);
        }
    }

    // spec: S-0205 claims 4 and 5 (F32::add_via_f64 matches widening to F64, adding, and narrowing to F32 bit-for-bit)
    #[test]
    fn add_via_f64_matches_full_f64_matrix() {
        let check = |a: u32, b: u32| {
            for mode in [RZ, RN] {
                let fa = F32(a);
                let fb = F32(b);
                let got = fa.add_via_f64(fb, mode);
                let want = fa.to_f64().add(fb.to_f64(), mode).to_f32(mode);
                assert_eq!(
                    got.0, want.0,
                    "add_via_f64 mismatch ({mode:?}): a={a:#010x} b={b:#010x}"
                );
            }
        };

        // Special, zero, subnormal, negative, boundary, and overflow values.
        // nocite: IEEE 754 binary32 test vectors
        let specials: [u32; 16] = [
            0x0000_0000,
            0x8000_0000,
            0x0000_0001,
            0x007f_ffff,
            0x0080_0000,
            0x3f80_0000,
            0xbf80_0000,
            0x3f80_0001,
            0x3fff_ffff,
            0x7f00_0000,
            0x7f7f_fffe,
            0x7f7f_ffff,
            0xff7f_ffff,
            0x7f80_0000,
            0xff80_0000,
            0x7fc0_0000,
        ];
        for &a in &specials {
            for &b in &specials {
                check(a, b);
            }
        }

        // Every exponent difference d in 0..=28 across tie, tie±1, carry, and odd/even fractions.
        // nocite: IEEE 754 binary32 fraction boundary patterns
        let fracs: [u32; 9] = [
            0, 1, 2, 0x3f_ffff, 0x40_0000, 0x40_0001, 0x7f_fffd, 0x7f_fffe, 0x7f_ffff,
        ];
        // nocite: representative binary32 biased exponents including min/max normal
        for e_big in [1u32, 2, 25, 26, 127, 130, 253, 254] {
            for d in 0u32..=28 {
                if e_big <= d {
                    continue;
                }
                let e_small = e_big - d;
                for &fa in &fracs {
                    for &fb in &fracs {
                        let a = (e_big << 23) | fa;
                        let b = (e_small << 23) | fb;
                        check(a, b);
                        check(b, a);
                    }
                }
            }
        }

        // Deterministic PRNG sweep across all positive normal pairs.
        let mut g = Lcg(0xadd3_2f64_0000_0001);
        for _ in 0..50_000 {
            let a = (g.next() as u32) & 0x7fff_ffff;
            let b = (g.next() as u32) & 0x7fff_ffff;
            check(a, b);
        }
    }
}
