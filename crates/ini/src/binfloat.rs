//! Binary floating-point values computed with exact integer arithmetic.
//!
//! S-0003 fixes how decimal text becomes a single or double (claims 6 and
//! 13) and how a percentage is multiplied by the double nearest to 0.01 and
//! rounded toward zero (claims 7 and 17). The importer reproduces those
//! results bit for bit without using floating-point types: a value is kept
//! as its IEEE 754 bit pattern, and every conversion uses integer
//! arithmetic. Nothing here depends on the host's floating-point unit.

use num_bigint::BigUint;
use num_integer::Integer;

/// A binary floating-point format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Format {
    /// 24-bit significand (S-0003 Terms, *single*).
    Single,
    /// 53-bit significand (S-0003 Terms, *double*).
    Double,
}

impl Format {
    /// Significand bits *P*, hidden bit included.
    pub fn precision(self) -> u32 {
        // nocite: IEEE 754 binary32 and binary64 layouts, not game behaviour
        match self {
            Self::Single => 24,
            Self::Double => 53,
        }
    }

    /// Exponent of the smallest normal value (2^emin).
    fn emin(self) -> i64 {
        // nocite: IEEE 754 layout
        match self {
            Self::Single => -126,
            Self::Double => -1022,
        }
    }

    /// Exponent of the largest finite value's leading bit.
    fn emax(self) -> i64 {
        // nocite: IEEE 754 layout
        match self {
            Self::Single => 127,
            Self::Double => 1023,
        }
    }

    fn total_bits(self) -> u32 {
        // nocite: IEEE 754 layout
        match self {
            Self::Single => 32,
            Self::Double => 64,
        }
    }

    fn exp_mask(self) -> u64 {
        // nocite: IEEE 754 layout (all-ones exponent field)
        match self {
            Self::Single => 255,
            Self::Double => 2047,
        }
    }
}

/// An IEEE 754 value held as its bit pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Binary {
    /// Its format.
    pub format: Format,
    /// Bit pattern in the low 32 (single) or 64 (double) bits.
    pub bits: u64,
}

/// A finite or infinite value, decoded: `(-1)^neg × m × 2^e`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decoded {
    Finite { neg: bool, m: u64, e: i64 },
    Infinite { neg: bool },
    NaN,
}

impl Binary {
    /// Positive or negative zero.
    pub fn zero(format: Format, neg: bool) -> Self {
        Self::encode_sign(format, neg, 0)
    }

    /// One (1.0).
    pub fn one(format: Format) -> Self {
        Self::round_toward_zero(format, false, 1, 0)
    }

    /// Positive or negative infinity.
    pub fn infinity(format: Format, neg: bool) -> Self {
        let p = u64::from(format.precision());
        Self::encode_sign(format, neg, format.exp_mask() << (p - 1))
    }

    fn sign_bit(format: Format) -> u64 {
        1 << (format.total_bits() - 1)
    }

    fn encode_sign(format: Format, neg: bool, magnitude: u64) -> Self {
        let bits = if neg {
            magnitude | Self::sign_bit(format)
        } else {
            magnitude
        };
        Self { format, bits }
    }

    /// Whether the sign bit is set.
    pub fn is_negative(&self) -> bool {
        self.bits & Self::sign_bit(self.format) != 0
    }

    fn decode(&self) -> Decoded {
        let p = u64::from(self.format.precision());
        let neg = self.is_negative();
        let frac = self.bits & ((1 << (p - 1)) - 1);
        let exp_field = (self.bits >> (p - 1)) & self.format.exp_mask();
        let e_shift = self.format.emin() - (p as i64 - 1);
        if exp_field == self.format.exp_mask() {
            return if frac == 0 {
                Decoded::Infinite { neg }
            } else {
                Decoded::NaN
            };
        }
        if exp_field == 0 {
            // Zero or subnormal: frac × 2^(emin - (P - 1)).
            return Decoded::Finite {
                neg,
                m: frac,
                e: e_shift,
            };
        }
        Decoded::Finite {
            neg,
            m: frac | (1 << (p - 1)),
            e: exp_field as i64 - 1 + e_shift,
        }
    }

    /// `(-1)^neg × m × 2^e` rounded toward zero to `format` (RZ of S-0003
    /// Formulas): excess bits are dropped, values below the smallest
    /// normal become subnormal by truncation, and values above the largest
    /// finite value become the largest finite value.
    pub fn round_toward_zero(format: Format, neg: bool, m: u128, e: i64) -> Self {
        if m == 0 {
            return Self::zero(format, neg);
        }
        let p = i64::from(format.precision());
        let bitlen = i64::from(128 - m.leading_zeros());
        // Leading bit's exponent.
        let top = e + bitlen - 1;
        let sub_unit = format.emin() - (p - 1);
        if top < format.emin() {
            // Subnormal: truncate to a multiple of 2^sub_unit.
            let shift = sub_unit - e;
            let t = shr_u128(m, shift);
            return Self::encode_sign(format, neg, t as u64);
        }
        if top > format.emax() {
            let max = ((format.exp_mask() - 1) << (p - 1)) | ((1u64 << (p - 1)) - 1);
            return Self::encode_sign(format, neg, max);
        }
        let shift = bitlen - p;
        let t = shr_u128(m, shift) as u64;
        let biased = (top - format.emin() + 1) as u64;
        let frac = t & ((1u64 << (p - 1)) - 1);
        Self::encode_sign(format, neg, (biased << (p - 1)) | frac)
    }

    /// `(-1)^neg × m × 2^e` rounded to nearest, ties to even, to `format`
    /// (RN of S-0205): subnormals round to the nearest multiple of the
    /// smallest subnormal, and magnitudes beyond the largest finite value
    /// become infinity.
    pub fn round_nearest_even(format: Format, neg: bool, m: u128, e: i64) -> Self {
        if m == 0 {
            return Self::zero(format, neg);
        }
        let p = i64::from(format.precision());
        let bitlen = i64::from(128 - m.leading_zeros());
        let top = e + bitlen - 1;
        if top > format.emax() {
            return Self::infinity(format, neg);
        }
        let sub_unit = format.emin() - (p - 1);
        // Bits dropped by the toward-zero result.
        let shift = if top < format.emin() {
            sub_unit - e
        } else {
            bitlen - p
        };
        let down = Self::round_toward_zero(format, neg, m, e);
        if shift <= 0 || shift > 128 {
            // Exact, or far below half the smallest subnormal.
            return down;
        }
        let rem = if shift == 128 {
            m
        } else {
            m & ((1u128 << shift) - 1)
        };
        let half = 1u128 << (shift - 1);
        let odd = down.bits & 1 == 1;
        if rem > half || (rem == half && odd) {
            // The next magnitude up: one more in the bit pattern (a carry
            // into the exponent, or into infinity, is the IEEE successor).
            Self {
                format,
                bits: down.bits + 1,
            }
        } else {
            down
        }
    }

    /// The product of `self` and `other`, rounded toward zero when `chop`
    /// is set and to nearest, ties to even, otherwise (S-0205,
    /// `quirks.chop_rounding`).
    pub fn mul_rounded(&self, other: &Binary, out: Format, chop: bool) -> Self {
        if chop {
            return self.mul_rz(other, out);
        }
        match (self.decode(), other.decode()) {
            (
                Decoded::Finite {
                    neg: na,
                    m: ma,
                    e: ea,
                },
                Decoded::Finite {
                    neg: nb,
                    m: mb,
                    e: eb,
                },
            ) => Self::round_nearest_even(out, na != nb, u128::from(ma) * u128::from(mb), ea + eb),
            // Infinities and NaN do not depend on the rounding.
            _ => self.mul_rz(other, out),
        }
    }

    /// `self` converted to `out`, rounded toward zero when `chop` is set
    /// and to nearest, ties to even, otherwise.
    pub fn convert_rounded(&self, out: Format, chop: bool) -> Self {
        match self.decode() {
            Decoded::Finite { neg, m, e } if !chop => {
                Self::round_nearest_even(out, neg, u128::from(m), e)
            }
            _ => self.convert_rz(out),
        }
    }

    /// The product of `self` and `other`, rounded toward zero to `out`
    /// (exact product, one rounding). Infinity times a non-zero finite
    /// value is infinity.
    pub fn mul_rz(&self, other: &Binary, out: Format) -> Self {
        match (self.decode(), other.decode()) {
            (Decoded::NaN, _) | (_, Decoded::NaN) => Self {
                format: out,
                bits: Self::infinity(out, false).bits | 1,
            },
            (Decoded::Infinite { neg: a }, Decoded::Infinite { neg: b }) => {
                Self::infinity(out, a != b)
            }
            (Decoded::Infinite { neg: a }, Decoded::Finite { neg: b, m, .. })
            | (Decoded::Finite { neg: b, m, .. }, Decoded::Infinite { neg: a }) => {
                if m == 0 {
                    Self {
                        format: out,
                        bits: Self::infinity(out, false).bits | 1,
                    }
                } else {
                    Self::infinity(out, a != b)
                }
            }
            (
                Decoded::Finite {
                    neg: na,
                    m: ma,
                    e: ea,
                },
                Decoded::Finite {
                    neg: nb,
                    m: mb,
                    e: eb,
                },
            ) => Self::round_toward_zero(out, na != nb, u128::from(ma) * u128::from(mb), ea + eb),
        }
    }

    /// An integer as a value of `format`, rounded toward zero.
    pub fn from_i64(format: Format, v: i64) -> Self {
        Self::round_toward_zero(format, v < 0, u128::from(v.unsigned_abs()), 0)
    }

    /// The sum of `self` and `other`, computed exactly and rounded toward
    /// zero to `out` (one rounding). Infinities and NaN propagate as IEEE
    /// arithmetic does.
    pub fn add_rz(&self, other: &Binary, out: Format) -> Self {
        let nan = Self {
            format: out,
            bits: Self::infinity(out, false).bits | 1,
        };
        let (a, b) = match (self.decode(), other.decode()) {
            (Decoded::NaN, _) | (_, Decoded::NaN) => return nan,
            (Decoded::Infinite { neg: x }, Decoded::Infinite { neg: y }) => {
                return if x == y { Self::infinity(out, x) } else { nan };
            }
            (Decoded::Infinite { neg }, _) | (_, Decoded::Infinite { neg }) => {
                return Self::infinity(out, neg);
            }
            (
                Decoded::Finite { neg, m, e },
                Decoded::Finite {
                    neg: nb,
                    m: mb,
                    e: eb,
                },
            ) => ((neg, m, e), (nb, mb, eb)),
        };
        let e = a.2.min(b.2);
        let signed = |(neg, m, ex): (bool, u64, i64)| {
            let v = num_bigint::BigInt::from(m) << ((ex - e) as u64);
            if neg { -v } else { v }
        };
        let sum = signed(a) + signed(b);
        let (sign, mag) = sum.into_parts();
        let neg = sign == num_bigint::Sign::Minus;
        if mag.bits() == 0 {
            // Exact zero: +0 unless both operands are -0 (IEEE, any mode but downward).
            return Self::zero(out, a.0 && b.0);
        }
        // Truncate to at most 64 significant bits first; truncation toward zero
        // composes, so the final rounding is unchanged.
        let extra = mag.bits().saturating_sub(64);
        let m = u128::try_from(&mag >> extra).unwrap_or(0);
        Self::round_toward_zero(out, neg, m, e + extra as i64)
    }

    /// The value truncated toward zero to an integer, or `None` for
    /// infinities, NaN and magnitudes beyond `i64`.
    pub fn trunc_to_i64(&self) -> Option<i64> {
        let Decoded::Finite { neg, m, e } = self.decode() else {
            return None;
        };
        let mag: u128 = if e >= 0 {
            if e > 63 {
                return if m == 0 { Some(0) } else { None };
            }
            u128::from(m).checked_shl(e as u32)?
        } else if e <= -64 {
            0
        } else {
            u128::from(m >> (-e) as u32)
        };
        let v = i64::try_from(mag).ok()?;
        Some(if neg { -v } else { v })
    }

    /// `self` converted to `out`, rounded toward zero.
    pub fn convert_rz(&self, out: Format) -> Self {
        match self.decode() {
            Decoded::Finite { neg, m, e } => Self::round_toward_zero(out, neg, u128::from(m), e),
            Decoded::Infinite { neg } => Self::infinity(out, neg),
            Decoded::NaN => Self {
                format: out,
                bits: Self::infinity(out, false).bits | 1,
            },
        }
    }

    /// Whether the value is NaN.
    // design: perf (#576)
    pub fn is_nan(&self) -> bool {
        self.decode() == Decoded::NaN
    }

    /// The value with its sign bit cleared.
    // design: perf (#576)
    pub fn abs(&self) -> Self {
        Self {
            format: self.format,
            bits: self.bits & !Self::sign_bit(self.format),
        }
    }

    /// What [`Binary::to_exact_decimal`] shows of a finite value, without
    /// writing it out: whether it carries a `-` sign, its integer part
    /// (capped at `cap`), and whether a fraction other than zero follows.
    /// `None` for an infinity or NaN.
    // design: perf (#576)
    pub fn integer_part(&self, cap: u128) -> Option<(bool, u128, bool)> {
        let Decoded::Finite { neg, m, e } = self.decode() else {
            return None;
        };
        if m == 0 {
            return Some((neg, 0, false));
        }
        if e >= 0 {
            let int = if bitlen(u128::from(m)) + e <= 127 {
                (u128::from(m) << e).min(cap)
            } else {
                cap
            };
            return Some((neg, int, false));
        }
        let k = -e;
        if k >= 64 {
            // m < 2^53 <= 2^k: no integer part.
            return Some((neg, 0, true));
        }
        let int = u128::from(m >> k).min(cap);
        Some((neg, int, m & ((1u64 << k) - 1) != 0))
    }

    /// The exact value as decimal text: `-` for a negative sign (also of
    /// zero), the integer part, and a fraction without trailing zeros.
    /// Infinities are `inf` and `-inf`; NaN is `nan`.
    pub fn to_exact_decimal(&self) -> String {
        let (neg, m, e) = match self.decode() {
            Decoded::Finite { neg, m, e } => (neg, m, e),
            Decoded::Infinite { neg } => return if neg { "-inf".into() } else { "inf".into() },
            Decoded::NaN => return "nan".into(),
        };
        let sign = if neg { "-" } else { "" };
        if e >= 0 {
            return format!("{sign}{}", BigUint::from(m) << (e as u64));
        }
        // m × 2^e = m × 5^k / 10^k with k = -e.
        let k = (-e) as usize;
        let digits = (BigUint::from(m) * BigUint::from(5u32).pow(k as u32)).to_string();
        let digits = format!("{digits:0>width$}", width = k + 1);
        let (int, frac) = digits.split_at(digits.len() - k);
        let frac = frac.trim_end_matches('0');
        if frac.is_empty() {
            format!("{sign}{int}")
        } else {
            format!("{sign}{int}.{frac}")
        }
    }
}

fn shr_u128(m: u128, shift: i64) -> u128 {
    if shift <= 0 {
        // Callers keep the result within range: a left shift only happens
        // for values that fit the target precision.
        m << ((-shift).min(127) as u32)
    } else if shift >= 128 {
        0
    } else {
        m >> shift as u32
    }
}

/// `c` of S-0003: the double nearest to 1/100 (round to nearest, ties to
/// even), computed exactly.
pub fn percent_factor() -> Binary {
    // spec: S-0003 Constants (percent_factor = RN53(1/100))
    let hundred = 100u128;
    // 1/100 = t × 2^-59 with 2^52 <= t < 2^53.
    let e = -59i64;
    let num = 1u128 << 59;
    let mut t = num / hundred;
    let rem = num % hundred;
    if 2 * rem > hundred || (2 * rem == hundred && t & 1 == 1) {
        t += 1;
    }
    Binary::round_toward_zero(Format::Double, false, t, e)
}

/// The digits and exponent of a decimal number as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecimalText {
    /// A `-` sign was read.
    pub neg: bool,
    /// All digits, integer and fraction parts together (ASCII `0`-`9`).
    pub digits: Vec<u8>,
    /// Power of ten applied to `digits` read as an integer.
    pub exp10: i64,
}

/// Outcome of converting decimal text to binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conversion {
    /// The value.
    pub value: Binary,
    /// The importer warning test of S-0003 Formulas fired: the value lies
    /// in one of claim 6's three uncovered cases (or close to one).
    pub uncovered: bool,
}

/// Magnitudes far outside both formats' ranges are settled without big
/// integers: `10^LIMIT` overflows a double and `10^-LIMIT` is below its
/// smallest subnormal.
const DECIMAL_EXPONENT_LIMIT: i64 = 400; // nocite: engineering bound beyond both formats' ranges

/// Converts decimal text by the rule of S-0003 Formulas (claim 6), at the
/// precision of `format` (claim 13 uses the double format).
pub fn decimal_to_binary(text: &DecimalText, format: Format) -> Conversion {
    decimal_to_binary_rounded(text, format, true)
}

/// [`decimal_to_binary`] as `quirks.decimal_conversion_rounding` says: on
/// (`rule`), claim 6's rule; off, correctly rounded to `format` (nearest,
/// ties to even, subnormals included). Warnings use the same test either way.
pub fn decimal_to_binary_rounded(text: &DecimalText, format: Format, rule: bool) -> Conversion {
    convert_digits(&text.digits, text.exp10, text.neg, format, rule)
}

/// The same conversion for readers that already have a slice of digits.
pub(crate) fn convert_digits(
    digits: &[u8],
    exp10: i64,
    neg: bool,
    format: Format,
    rule: bool,
) -> Conversion {
    let Some(first) = digits.iter().position(|&d| d != b'0') else {
        return Conversion {
            value: Binary::zero(format, neg),
            uncovered: false,
        };
    };
    let digits = &digits[first..];
    let magnitude = exp10.saturating_add(digits.len() as i64);
    if magnitude > DECIMAL_EXPONENT_LIMIT {
        return Conversion {
            value: Binary::infinity(format, neg),
            uncovered: false,
        };
    }
    if magnitude < -DECIMAL_EXPONENT_LIMIT {
        return Conversion {
            value: Binary::zero(format, neg),
            uncovered: true,
        };
    }

    // Remove decimal factors of ten. A nonzero value is now whole exactly
    // when the remaining exponent is nonnegative (S-0003 Formulas, W).
    let end = digits.iter().rposition(|&d| d != b'0').unwrap_or(0) + 1;
    let digits = &digits[..end];
    let exp10 = magnitude - end as i64;
    let scaled = small_quotient(digits, exp10, format)
        .unwrap_or_else(|| big_quotient(digits, exp10, format));
    scaled.round(format, neg, exp10 >= 0, rule)
}

/// spec: S-0003 Formulas (the warning margin is 2^(P-60) of a kept unit).
const WARNING_BITS: i64 = 60;

/// One division suffices for both the rounding decision and the warning.
/// `q` is floor(x / 2^scale), with `sticky` recording a nonzero remainder.
struct Scaled {
    q: u64,
    sticky: bool,
    scale: i64,
}

/// x = (n / d) × 2^exp10, having put the factors of five in n or d.
/// The bit length difference estimates the leading exponent exactly or
/// one high. Keep 60 or 61 bits so every warning boundary falls on an
/// integer, clamping the scale for subnormals (which always warn).
fn scale_for(n_bits: i64, d_bits: i64, exp10: i64, format: Format) -> i64 {
    (n_bits - d_bits + exp10).max(format.emin()) - WARNING_BITS
}

/// Common case (#576). Check the bits shifted out as well as the shift
/// count: checked_shl alone would allow loss of high bits.
fn small_quotient(digits: &[u8], exp10: i64, format: Format) -> Option<Scaled> {
    let mut n = std::str::from_utf8(digits).ok()?.parse::<u128>().ok()?;
    let mut d = 1u128;
    let five = 5u128.checked_pow(u32::try_from(exp10.unsigned_abs()).ok()?)?;
    if exp10 >= 0 {
        n = n.checked_mul(five)?;
    } else {
        d = five;
    }
    let scale = scale_for(bitlen(n), bitlen(d), exp10, format);
    let shift = exp10 - scale;
    let operand = if shift >= 0 { &mut n } else { &mut d };
    if shift.abs() > i64::from(operand.leading_zeros()) {
        return None;
    }
    *operand <<= shift.unsigned_abs();
    Some(Scaled {
        q: (n / d) as u64,
        sticky: !n.is_multiple_of(d),
        scale,
    })
}

fn big_quotient(digits: &[u8], exp10: i64, format: Format) -> Scaled {
    let mut n = BigUint::parse_bytes(digits, 10).unwrap_or_default();
    let mut d = BigUint::from(1u32);
    let five = BigUint::from(5u32).pow(exp10.unsigned_abs() as u32);
    if exp10 >= 0 {
        n *= five;
    } else {
        d = five;
    }
    let scale = scale_for(n.bits() as i64, d.bits() as i64, exp10, format);
    if exp10 >= scale {
        n <<= (exp10 - scale) as u64;
    } else {
        d <<= (scale - exp10) as u64;
    }
    let (q, rem) = n.div_rem(&d);
    Scaled {
        q: u64::try_from(q).unwrap_or(0),
        sticky: rem.bits() != 0,
        scale,
    }
}

impl Scaled {
    fn round(self, format: Format, neg: bool, whole: bool, rule: bool) -> Conversion {
        let p = i64::from(format.precision());
        let top = self.scale + bitlen(u128::from(self.q)) - 1;
        let below_normal = top < format.emin();
        let e = top.max(format.emin()) - (p - 1);

        // All thresholds are integer multiples of 2^scale. In half-units
        // of that scale, an odd value denotes strictly between adjacent
        // multiples. Thus even exact endpoints compare correctly.
        let scaled = (self.q << 1) | u64::from(self.sticky);
        let unit = 1u64 << (e - self.scale + 1);
        let t = scaled / unit;
        let r = scaled % unit;
        let half = unit / 2;
        let three_quarters = 3 * unit / 4;

        // spec: S-0003 Formulas (W and the inclusive importer warning test)
        let w = whole && top < 64;
        let margin = unit >> (WARNING_BITS - p);
        let uncovered = below_normal
            || (!w && (r.abs_diff(half) <= margin || r.abs_diff(three_quarters) <= margin));

        // spec: S-0003 claims 6 and 13, Edge cases. Claim 6 truncates
        // subnormals. With the switch off, ties go to the even neighbour.
        let increment = if rule {
            !below_normal && r > half && !(w && r == three_quarters)
        } else {
            r > half || (r == half && t & 1 == 1)
        };
        let rounded = u128::from(t + u64::from(increment));
        let value = if e + bitlen(rounded) - 1 > format.emax() {
            Binary::infinity(format, neg)
        } else {
            Binary::round_toward_zero(format, neg, rounded, e)
        };
        Conversion { value, uncovered }
    }
}

fn bitlen(t: u128) -> i64 {
    i64::from(128 - t.leading_zeros())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> DecimalText {
        let (neg, s) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s),
        };
        let (mant, exp) = match s.split_once('e') {
            Some((m, x)) => (m, x.parse::<i64>().unwrap()),
            None => (s, 0),
        };
        let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
        DecimalText {
            neg,
            digits: format!("{int}{frac}").into_bytes(),
            exp10: exp - frac.len() as i64,
        }
    }

    /// spec: S-0003 Formulas (claims 6 and 13). Reference using the full
    /// power-of-ten ratio, normalizing directly at the target precision
    /// and comparing unreduced remainders by cross multiplication.
    fn reference(text: &DecimalText, format: Format, rule: bool) -> Conversion {
        let mut n = BigUint::parse_bytes(&text.digits, 10).unwrap();
        let mut d = BigUint::from(1u32);
        if n.bits() == 0 {
            return Conversion {
                value: Binary::zero(format, text.neg),
                uncovered: false,
            };
        }
        // Preserve the original early exit, even for an enormous
        // overflow whose exact discarded fraction would trigger a warning.
        if n.to_string().len() as i64 + text.exp10 > 400 {
            return Conversion {
                value: Binary::infinity(format, text.neg),
                uncovered: false,
            };
        }
        let ten = BigUint::from(10u32).pow(text.exp10.unsigned_abs() as u32);
        if text.exp10 < 0 {
            d = ten;
        } else {
            n *= ten;
        }
        let w = (&n % &d).bits() == 0 && n < (&d << 64u32);
        let mut top = n.bits() as i64 - d.bits() as i64;
        if (&n << (-top).max(0) as u64) < (&d << top.max(0) as u64) {
            top -= 1;
        }
        let p = format.precision();
        let subnormal = top < format.emin();
        let e = top.max(format.emin()) - (i64::from(p) - 1);
        n <<= (-e).max(0) as u64;
        d <<= e.max(0) as u64;
        let t = u128::try_from(&n / &d).unwrap();
        let rem = &n % &d;
        let near = |a: u32, b: u32| {
            let lhs = &rem * b;
            let rhs = &d * a;
            let delta = if lhs > rhs { lhs - rhs } else { rhs - lhs };
            (delta << (60 - p)) <= &d * b
        };
        let uncovered = subnormal || (!w && (near(1, 2) || near(3, 4)));
        let up = if rule {
            !subnormal && &rem * 2u32 > d && !(w && &rem * 4u32 == &d * 3u32)
        } else {
            &rem * 2u32 > d || (&rem * 2u32 == d && t % 2 == 1)
        };
        let rounded = t + u128::from(up);
        let value = if top > format.emax() || (top == format.emax() && rounded == 1u128 << p) {
            Binary::infinity(format, text.neg)
        } else {
            Binary::round_toward_zero(format, text.neg, rounded, e)
        };
        Conversion { value, uncovered }
    }

    fn check(text: &DecimalText, format: Format) {
        for rule in [true, false] {
            assert_eq!(
                decimal_to_binary_rounded(text, format, rule),
                reference(text, format, rule),
                "{text:?} {format:?} rule={rule}"
            );
        }
    }

    /// spec: S-0003 claims 6 and 13. Include coefficients, powers and
    /// shifts that independently outgrow u128, and both sides of 2^64.
    #[test]
    fn decimal_paths_match_full_ratios() {
        for format in [Format::Single, Format::Double] {
            for s in [
                "-0",
                "00067.10887000e6",
                "16777219",
                "33554435",
                "18446744073709551615",
                "18446744073709551616",
                "18446744073709554688",
                "18446744073709554688.01",
                "340282366920938463463374607431768211455",
                "340282366920938463463374607431768211456",
                "1e-30",
                "1e-40",
                "-1e-400",
                "1e399",
                "1e400",
                "4252222804944715267e390",
                "3.4028235e38",
                "1.7976931348623157e308",
            ] {
                check(&dec(s), format);
            }
            check(&dec(&format!("{}e-510", "9".repeat(511))), format);
            let mut rng = glasnost_fmt::synth::SynthRng::new(576);
            for exp10 in (-401..=400).chain((-35..=35).cycle().take(2000)) {
                let digits = rng.next_u64().to_string().into_bytes();
                check(
                    &DecimalText {
                        neg: exp10 % 2 != 0,
                        digits,
                        exp10,
                    },
                    format,
                );
            }
        }
    }

    /// spec: S-0003 Formulas. Exact halves, three quarters and both
    /// inclusive edges of each warning band, plus one decimal step either
    /// side. Also probe the subnormal and overflow rounding boundaries.
    #[test]
    fn decimal_warning_and_rounding_boundaries() {
        for format in [Format::Single, Format::Double] {
            let p = format.precision();
            // Values near 1.0, expressed in units of 2^-59.
            let unit = 1u64 << (60 - p);
            let one = 1u64 << 59;
            for center in [unit / 2, unit * 3 / 4] {
                for edge in [center - 1, center, center + 1] {
                    check_neighbours(format, one + unit + edge, -59);
                }
            }
            let sub = format.emin() - i64::from(p);
            for m in [1, 3, (1u64 << p) - 1, 1u64 << p] {
                check_neighbours(format, m, sub);
            }
            check_neighbours(format, (1u64 << (p + 1)) - 1, format.emax() - i64::from(p));
        }
    }

    fn check_neighbours(format: Format, m: u64, e: i64) {
        let k = (-e).max(0) as u32;
        let exact = (BigUint::from(m) << e.max(0) as u64) * BigUint::from(5u32).pow(k);
        let n = exact * 10u32;
        for digits in [&n - 1u32, n.clone(), &n + 1u32] {
            check(
                &DecimalText {
                    neg: true,
                    digits: digits.to_string().into_bytes(),
                    exp10: -i64::from(k) - 1,
                },
                format,
            );
        }
    }

    fn single(s: &str) -> String {
        decimal_to_binary(&dec(s), Format::Single)
            .value
            .to_exact_decimal()
    }

    /// spec: S-0003 claim 6 (examples)
    #[test]
    fn claim_six_examples() {
        assert_eq!(single("0.1"), "0.100000001490116119384765625");
        assert_eq!(single("16777217"), "16777216");
        assert_eq!(single("16777219"), "16777218");
        assert_eq!(single("67108870"), "67108864");
        assert_eq!(single("67108870.0"), "67108864");
        assert_eq!(single("6710887e1"), "67108864");
        assert_eq!(single("74115990"), "74115984");
        assert_eq!(single("791e7"), "7909999616");
        assert_eq!(single("-0"), "-0");
        assert_eq!(single("1e39"), "inf");
        assert_eq!(single("-1e39"), "-inf");
        // 2^63 + 2^39 + 1: discarded part just over one half, so rounded up.
        let x = (1u128 << 63) + (1 << 39) + 1;
        assert_eq!(
            single(&x.to_string()),
            ((1u128 << 63) + (1 << 40)).to_string()
        );
    }

    /// spec: S-0003 Formulas (the importer warning test)
    #[test]
    fn warning_test() {
        let w = |s: &str| decimal_to_binary(&dec(s), Format::Single).uncovered;
        assert!(!w("0.1"));
        assert!(!w("0.35"));
        // Whole numbers below 2^64 never warn.
        assert!(!w("16777217"));
        assert!(!w("67108870"));
        // A non-whole value whose discarded part is exactly one half.
        assert!(w("8388608.5"));
        // Below the smallest normal single.
        assert!(w("1e-40"));
        assert_eq!(
            single("1e-40"),
            Binary::round_toward_zero(Format::Single, false, 71362, -149).to_exact_decimal()
        );
    }

    /// spec: S-0003 claim 6, our engine's rule for a three-quarter remainder
    /// of a value that is not a whole number below 2^64
    #[test]
    fn three_quarters_not_whole() {
        // 8388608.75: t = 8388608, r = 3/4, not whole: rounds up.
        assert_eq!(single("8388608.75"), "8388609");
        // Whole and below 2^64, r = 3/4: dropped (67108870 = t*4 + 6? see claim 6).
        assert_eq!(single("33554435"), "33554432");
    }

    /// spec: S-0003 claim 7 (percentages, RZ53 of y × c)
    #[test]
    fn percentages() {
        let c = percent_factor();
        assert_eq!(
            c.to_exact_decimal(),
            "0.01000000000000000020816681711721685132943093776702880859375"
        );
        let pct = |s: &str| {
            let y = decimal_to_binary(&dec(s), Format::Single).value;
            y.mul_rz(&c, Format::Double)
        };
        assert_eq!(pct("50").to_exact_decimal(), "0.5");
        assert_eq!(pct("100").to_exact_decimal(), "1");
        // 10%: one unit below 0.1 in double.
        let ten = pct("10");
        assert_eq!(ten.bits, 0x3FB9_9999_9999_9999);
        // Narrowed to single, toward zero: the single just below 0.1.
        assert_eq!(ten.convert_rz(Format::Single).bits, 0x3DCC_CCCC);
        assert_eq!(
            decimal_to_binary(&dec("0.1"), Format::Single).value.bits,
            0x3DCC_CCCD
        );
    }

    // spec: S-0205 claim 5 (round to nearest, ties to even, when quirks.chop_rounding is off)
    #[test]
    fn nearest_even_rounding() {
        let rn = |m: u128, e: i64| Binary::round_nearest_even(Format::Single, false, m, e).bits;
        // 2^24 + 1 is a tie between 2^24 (even) and 2^24 + 2.
        assert_eq!(
            rn((1 << 24) + 1, 0),
            Binary::from_i64(Format::Single, 1 << 24).bits
        );
        // 2^24 + 3 ties to the even 2^24 + 4.
        assert_eq!(
            rn((1 << 24) + 3, 0),
            Binary::from_i64(Format::Single, (1 << 24) + 4).bits
        );
        // Above half rounds up; below half rounds down.
        assert_eq!(
            rn((1 << 26) + 3, 0),
            Binary::from_i64(Format::Single, (1 << 26) + 4).bits
        );
        assert_eq!(
            rn((1 << 26) + 1, 0),
            Binary::from_i64(Format::Single, 1 << 26).bits
        );
        // A carry into the exponent: 2^25 − 1 rounds to 2^25.
        assert_eq!(
            rn((1 << 25) - 1, 0),
            Binary::from_i64(Format::Single, 1 << 25).bits
        );
        // Beyond the largest finite value: infinity.
        assert_eq!(rn(1, 128), Binary::infinity(Format::Single, false).bits);
        assert_eq!(rn((1 << 24) - 1, 104), 0x7F7F_FFFF);
        assert_eq!(
            rn((1 << 25) - 1, 103),
            Binary::infinity(Format::Single, false).bits
        );
        // Subnormals: half the smallest subnormal ties to 0, three halves to 2.
        assert_eq!(rn(1, -150), 0);
        assert_eq!(rn(3, -150), 2);
        assert_eq!(rn(1, -300), 0);
    }

    /// spec: S-0003 claim 13 (double precision, 0.125 exact)
    #[test]
    fn double_precision() {
        let d = decimal_to_binary(&dec("0.125"), Format::Double).value;
        assert_eq!(d.to_exact_decimal(), "0.125");
        assert_eq!(
            decimal_to_binary(&dec("0.1"), Format::Double).value.bits,
            0x3FB9_9999_9999_999A
        );
    }

    #[test]
    fn addition_and_truncation() {
        let d = |t: &str| decimal_to_binary(&dec(t), Format::Double).value;
        let tenth = d("0.1");
        // -3000 + 0.1 = -2999.9, truncated toward zero: -2999 (S-0006 claim 5 example).
        let x = Binary::from_i64(Format::Double, -3000).add_rz(&tenth, Format::Double);
        assert_eq!(x.trunc_to_i64(), Some(-2999));
        let y = Binary::from_i64(Format::Double, -2000).add_rz(&tenth, Format::Double);
        assert_eq!(y.trunc_to_i64(), Some(-1999));
        // 0.5 × 1000 + 0.1 = 500.1 → 500.
        let half = decimal_to_binary(&dec("0.5"), Format::Single).value;
        let k = half
            .mul_rz(&Binary::from_i64(Format::Double, 1000), Format::Double)
            .add_rz(&tenth, Format::Double);
        assert_eq!(k.trunc_to_i64(), Some(500));
        assert_eq!(Binary::infinity(Format::Double, false).trunc_to_i64(), None);
        assert_eq!(d("-0.9").trunc_to_i64(), Some(0));
        // RZ addition: 1 + 2^-60 stays 1 (round to nearest would too, but 1 - 2^-60 drops to below 1).
        let tiny = Binary::round_toward_zero(Format::Double, true, 1, -60);
        let one = Binary::one(Format::Double);
        assert_eq!(
            one.add_rz(&tiny, Format::Double).bits,
            0x3FEF_FFFF_FFFF_FFFF
        );
    }

    // spec: S-0003 Edge cases (quirks.decimal_conversion_rounding off: correctly rounded, ties to even, subnormals included; warnings unchanged)
    #[test]
    fn decimal_conversion_rounding_off_rounds_correctly() {
        let both = |s: &str, f: Format| {
            let on = decimal_to_binary_rounded(&dec(s), f, true);
            let off = decimal_to_binary_rounded(&dec(s), f, false);
            assert_eq!(on, decimal_to_binary(&dec(s), f), "{s}");
            assert_eq!(on.uncovered, off.uncovered, "{s}");
            (on.value.to_exact_decimal(), off.value.to_exact_decimal())
        };
        let s = Format::Single;
        // Exact halves: claim 6 drops them; off, ties go to the even neighbour.
        assert_eq!(both("16777219", s), ("16777218".into(), "16777220".into()));
        assert_eq!(both("33554435", s), ("33554432".into(), "33554436".into()));
        assert_eq!(both("8388609.5", s), ("8388609".into(), "8388610".into()));
        assert_eq!(both("8388608.5", s), ("8388608".into(), "8388608".into()));
        assert_eq!(both("16777217", s), ("16777216".into(), "16777216".into()));
        // Not a tie: both agree.
        assert_eq!(both("0.1", s).0, both("0.1", s).1);
        assert_eq!(both("8388608.75", s), ("8388609".into(), "8388609".into()));
        // Subnormals: claim 6's engine truncates; off rounds to nearest.
        let (on, off) = both("1e-45", s);
        assert_eq!(on, "0");
        let smallest = Binary::round_toward_zero(s, false, 1, -149);
        assert_eq!(off, smallest.to_exact_decimal());
        assert_eq!(both("1e-40", s).0, both("1e-40", s).1);
        assert_eq!(both("-1e-46", s).1, "-0");
        // Overflow: past the largest finite value plus half a unit, infinity.
        let largest = Binary {
            bits: 0x7F7F_FFFF,
            format: s,
        };
        assert_eq!(both("3.4028235e38", s).1, largest.to_exact_decimal());
        assert_eq!(both("3.4028236e38", s).1, "inf");
        assert_eq!(both("-1e39", s).1, "-inf");
        assert_eq!(both("0", s).1, "0");
        // Double (claim 13): 2^53 + 3 is a tie.
        let d = Format::Double;
        assert_eq!(
            both("9007199254740995", d),
            ("9007199254740994".into(), "9007199254740996".into())
        );
        assert_eq!(both("9007199254740993", d).1, "9007199254740992");
    }

    #[test]
    fn rz_edges() {
        let one = Binary::one(Format::Single);
        assert_eq!(one.bits, 0x3F80_0000);
        assert_eq!(Binary::one(Format::Double).to_exact_decimal(), "1");
        let tiny = Binary::round_toward_zero(Format::Single, false, 1, -149);
        assert_eq!(tiny.bits, 1);
        let big = Binary::round_toward_zero(Format::Single, false, 1, 200);
        assert_eq!(big.bits, 0x7F7F_FFFF);
    }
}
