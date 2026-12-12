//! Arbitrary-width canonical unsigned base-10 integer representation.

use std::cmp::Ordering;
use std::collections::TryReserveError;
use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// Error returned when parsing a string into an [`UnsignedInt`] fails.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ParseUnsignedIntError(());

impl fmt::Display for ParseUnsignedIntError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid unsigned base-10 integer")
    }
}

impl Error for ParseUnsignedIntError {}

/// Base used to pack 9 decimal digits into each `u32` limb during exact bit-width division.
const LIMB_BASE: u64 = 1_000_000_000;
const DIGITS_PER_LIMB: usize = 9;
/// Tight rational bracket around `log2(10) = 3.3219280948873623...`.
const LOG2_10_NUM_LO: u128 = 3_321_928_094;
const LOG2_10_NUM_HI: u128 = 3_321_928_095;
const LOG2_10_DEN: u128 = 1_000_000_000;

/// Canonical base-10 non-negative integer (no leading zeros; `"0"` for zero).
///
/// Ordering ([`Ord`] / [`PartialOrd`]) compares numeric values rather than
/// lexicographical strings.
///
/// # Examples
///
/// ```
/// use qasmkit_common::UnsignedInt;
///
/// let a = UnsignedInt::from(42u64);
/// let b: UnsignedInt = "100".parse().unwrap();
/// assert!(a < b);
/// assert!(!a.exceeds_bit_width(6));
/// assert!(b.exceeds_bit_width(6));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnsignedInt {
    digits: String,
}

impl UnsignedInt {
    /// Parses a non-empty string of ASCII decimal digits, stripping leading zeros.
    ///
    /// Returns `None` if `raw` is empty or contains any byte outside `'0'..='9'`.
    pub fn from_decimal_str(raw: &str) -> Option<Self> {
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let trimmed = raw.trim_start_matches('0');
        let digits = if trimmed.is_empty() {
            "0".to_owned()
        } else {
            trimmed.to_owned()
        };
        Some(Self { digits })
    }

    /// Returns the canonical base-10 text (no leading zeros; `"0"` for zero).
    pub fn as_str(&self) -> &str {
        &self.digits
    }

    /// Fallibly clones the underlying digit buffer without aborting on OOM.
    pub fn try_clone(&self) -> Result<Self, TryReserveError> {
        let mut digits = String::new();
        digits.try_reserve_exact(self.digits.len())?;
        digits.push_str(&self.digits);
        Ok(Self { digits })
    }

    /// Returns `true` if this integer equals zero.
    pub fn is_zero(&self) -> bool {
        self.digits == "0"
    }

    /// Converts the integer to `u64`, returning `None` on overflow.
    pub fn to_u64(&self) -> Option<u64> {
        self.digits.parse().ok()
    }

    /// Converts the integer to `u128`, returning `None` on overflow.
    pub fn to_u128(&self) -> Option<u128> {
        self.digits.parse().ok()
    }

    /// Returns `true` if `self >= 2^bits`.
    ///
    /// Zero satisfies `0 < 2^bits` for every `bits` (including `0`) and always
    /// returns `false`. Uses a tight `O(1)` rational bracket on `log2(10)` before
    /// computing the exact binary bit length in `O(d^2)` worst-case time when
    /// `bits` lands on the boundary for a `d`-digit integer.
    pub fn exceeds_bit_width(&self, bits: usize) -> bool {
        self.exceeds_bit_width_with_budget(bits, &mut None)
            .unwrap_or(false)
    }

    /// Exact comparison with a shared limit on decimal limb visits.
    /// Each group of up to nine digits costs one unit to pack and one per
    /// division pass while active. Fast comparisons cost nothing. Returns
    /// `None` before a pass would exceed the budget. `None` as input is unlimited.
    pub fn exceeds_bit_width_with_budget(
        &self,
        bits: usize,
        remaining: &mut Option<usize>,
    ) -> Option<bool> {
        if self.digits == "0" {
            return Some(false);
        }
        let d = self.digits.len() as u128;
        let bits_u128 = bits as u128;
        // 10^(d - 1) <= n < 10^d and LOG2_10_NUM_LO / DEN < log2(10) < LOG2_10_NUM_HI / DEN.
        if d.checked_mul(LOG2_10_NUM_HI)
            .and_then(|p| p.checked_add(LOG2_10_DEN - 1))
            .is_some_and(|p| bits_u128 >= p / LOG2_10_DEN)
        {
            return Some(false);
        }
        if (d - 1)
            .checked_mul(LOG2_10_NUM_LO)
            .is_none_or(|p| p / LOG2_10_DEN >= bits_u128)
        {
            return Some(true);
        }
        if let Some(value) = self.to_u128() {
            let bit_len = (128 - value.leading_zeros()) as usize;
            return Some(bit_len > bits);
        }
        // Compare the leading digits against outward-rounded bounds on 2^bits.
        // Only numbers extremely close to a power of two need long division.
        let prefix = self.digits[..18].parse::<u128>().ok()?;
        let key = (self.digits.len() - 18, prefix);
        if key < power_bound(bits, false) {
            return Some(false);
        }
        if key > power_bound(bits, true) {
            return Some(true);
        }
        self.bit_len_exceeds(bits, remaining)
    }

    /// Computes exact binary width via repeated division by `2^32` on base-`10^9` limbs,
    /// terminating early once the width exceeds `bits`.
    fn bit_len_exceeds(&self, bits: usize, remaining: &mut Option<usize>) -> Option<bool> {
        let bytes = self.digits.as_bytes();
        let first_len = match bytes.len() % DIGITS_PER_LIMB {
            0 => DIGITS_PER_LIMB,
            rem => rem,
        };
        let count = bytes.len().div_ceil(DIGITS_PER_LIMB);
        charge(remaining, count)?;
        let mut limbs = Vec::with_capacity(count);
        limbs.push(parse_limb(&bytes[..first_len]));
        let mut offset = first_len;
        while offset < bytes.len() {
            limbs.push(parse_limb(&bytes[offset..offset + DIGITS_PER_LIMB]));
            offset += DIGITS_PER_LIMB;
        }

        let mut start = 0usize;
        let mut total_bits = 0usize;
        while start < limbs.len() {
            if limbs.len() - start == 1 {
                let top = limbs[start];
                let top_bits = (32 - top.leading_zeros()) as usize;
                return Some(total_bits.checked_add(top_bits).is_none_or(|w| w > bits));
            }
            // Maximum `cur` is (2^32 - 1) * 10^9 + (10^9 - 1) < 4.3e18 < u64::MAX.
            let mut rem: u64 = 0;
            charge(remaining, limbs.len() - start)?;
            for limb in &mut limbs[start..] {
                let cur = rem * LIMB_BASE + u64::from(*limb);
                *limb = (cur >> 32) as u32;
                rem = cur & 0xffff_ffff;
            }
            while start < limbs.len() && limbs[start] == 0 {
                start += 1;
            }
            if start < limbs.len() {
                let Some(next_bits) = total_bits.checked_add(32) else {
                    return Some(true);
                };
                total_bits = next_bits;
                // A non-empty remaining quotient contributes at least one additional bit.
                if total_bits >= bits {
                    return Some(true);
                }
            } else {
                let top_bits = (64 - rem.leading_zeros()) as usize;
                return Some(total_bits.checked_add(top_bits).is_none_or(|w| w > bits));
            }
        }
        Some(false)
    }
}

fn charge(remaining: &mut Option<usize>, amount: usize) -> Option<()> {
    if let Some(left) = remaining {
        *left = left.checked_sub(amount)?;
    }
    Some(())
}

// Return (decimal exponent, 18-digit significand). Start at 1 x 10^17,
// accounting for the scale implicitly until the power reaches 18 digits.
// Each step squares the previous bound and optionally doubles it, then
// rounds in the same direction. Products stay below 2 x 10^36.
fn power_bound(bits: usize, round_up: bool) -> (usize, u128) {
    const SCALE: u128 = 100_000_000_000_000_000;
    let mut sig = SCALE;
    let mut exp = 0usize;
    for shift in (0..usize::BITS - bits.leading_zeros()).rev() {
        let product = (sig * sig) << ((bits >> shift) & 1);
        exp *= 2;
        let mut divisor = SCALE;
        while product >= divisor * SCALE * 10 {
            divisor *= 10;
            exp += 1;
        }
        sig = if round_up {
            product.div_ceil(divisor)
        } else {
            product / divisor
        };
        if sig == SCALE * 10 {
            sig = SCALE;
            exp += 1;
        }
    }
    (exp.saturating_sub(17), sig)
}

impl fmt::Display for UnsignedInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.digits)
    }
}

impl AsRef<str> for UnsignedInt {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl PartialOrd for UnsignedInt {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for UnsignedInt {
    fn cmp(&self, other: &Self) -> Ordering {
        self.digits
            .len()
            .cmp(&other.digits.len())
            .then_with(|| self.digits.cmp(&other.digits))
    }
}

impl FromStr for UnsignedInt {
    type Err = ParseUnsignedIntError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_decimal_str(s).ok_or(ParseUnsignedIntError(()))
    }
}

macro_rules! impl_from_unsigned {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl From<$ty> for UnsignedInt {
                fn from(value: $ty) -> Self {
                    Self {
                        digits: value.to_string(),
                    }
                }
            }
        )+
    };
}

impl_from_unsigned!(u8, u16, u32, u64, u128, usize);

fn parse_limb(chunk: &[u8]) -> u32 {
    chunk
        .iter()
        .fold(0u32, |acc, &b| acc * 10 + u32::from(b - b'0'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uint(s: &str) -> UnsignedInt {
        UnsignedInt::from_decimal_str(s).expect("valid unsigned decimal")
    }

    #[test]
    fn parses_canonical_and_rejects_invalid() {
        assert_eq!(uint("0").as_str(), "0");
        assert_eq!(uint("0000").as_str(), "0");
        assert_eq!(uint("00042").as_str(), "42");
        assert_eq!(uint("42").to_u64(), Some(42));
        assert_eq!(uint("18446744073709551615").to_u64(), Some(u64::MAX));
        assert_eq!(uint("18446744073709551616").to_u64(), None);
        assert_eq!(
            uint("340282366920938463463374607431768211455").to_u128(),
            Some(u128::MAX)
        );
        assert_eq!(
            uint("340282366920938463463374607431768211456").to_u128(),
            None
        );

        for bad in ["", "+1", "-1", "1_000", "0x10", "1.0", " 1", "1 ", "1a"] {
            assert!(UnsignedInt::from_decimal_str(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn bit_width_boundaries_small_and_u128() {
        let zero = uint("0");
        assert!(!zero.exceeds_bit_width(0));
        assert!(!zero.exceeds_bit_width(1));

        let one = uint("1");
        assert!(one.exceeds_bit_width(0));
        assert!(!one.exceeds_bit_width(1));

        assert!(!uint("7").exceeds_bit_width(3));
        assert!(uint("8").exceeds_bit_width(3));
        assert!(!uint("255").exceeds_bit_width(8));
        assert!(uint("256").exceeds_bit_width(8));

        let u128_max = uint("340282366920938463463374607431768211455");
        let two_pow_128 = uint("340282366920938463463374607431768211456");
        assert!(!u128_max.exceeds_bit_width(128));
        assert!(u128_max.exceeds_bit_width(127));
        assert!(two_pow_128.exceeds_bit_width(128));
        assert!(!two_pow_128.exceeds_bit_width(129));
    }

    #[test]
    fn bit_width_boundaries_beyond_u128() {
        // 2^256 - 1 and 2^256.
        let max_256 =
            uint("115792089237316195423570985008687907853269984665640564039457584007913129639935");
        let pow_256 =
            uint("115792089237316195423570985008687907853269984665640564039457584007913129639936");
        assert!(!max_256.exceeds_bit_width(256));
        assert!(max_256.exceeds_bit_width(255));
        assert!(pow_256.exceeds_bit_width(256));
        assert!(!pow_256.exceeds_bit_width(257));
        assert!(!max_256.bit_len_exceeds(256, &mut None).unwrap());
        assert!(pow_256.bit_len_exceeds(256, &mut None).unwrap());

        // 2^32 - 1 and 2^32 directly against the limb path.
        assert!(!uint("4294967295").bit_len_exceeds(32, &mut None).unwrap());
        assert!(uint("4294967296").bit_len_exceeds(32, &mut None).unwrap());
        assert!(!uint("4294967296").bit_len_exceeds(33, &mut None).unwrap());

        // Short-circuits instantaneously on huge widths or huge digit strings.
        assert!(!pow_256.exceeds_bit_width(1_000_000_000));
        assert!(!pow_256.exceeds_bit_width(usize::MAX));
        let huge = uint(&format!("1{}", "0".repeat(10_000)));
        assert!(huge.exceeds_bit_width(1_000));
        assert!(!huge.exceeds_bit_width(1_000_000));
        // Tight rational bracket resolves widths just outside floor/ceil(10_000 * log2(10)).
        assert!(huge.exceeds_bit_width(33_219));
        assert!(!huge.exceeds_bit_width(33_220));
    }

    #[test]
    fn limb_segment_boundaries_and_powers_of_two() {
        // 9-, 18-, and 27-digit boundaries (10^d - 1 and 10^d).
        for d in [9usize, 18, 27] {
            let ten_pow = uint(&format!("1{}", "0".repeat(d)));
            let below = uint(&"9".repeat(d));
            let expected_bits = ((d as f64) * std::f64::consts::LOG2_10).floor() as usize + 1;
            assert!(ten_pow.exceeds_bit_width(expected_bits - 1), "10^{d}");
            assert!(!ten_pow.exceeds_bit_width(expected_bits), "10^{d}");
            assert!(
                ten_pow
                    .bit_len_exceeds(expected_bits - 1, &mut None)
                    .unwrap(),
                "10^{d}"
            );
            assert!(
                !ten_pow.bit_len_exceeds(expected_bits, &mut None).unwrap(),
                "10^{d}"
            );
            assert_eq!(
                below.exceeds_bit_width(expected_bits - 1),
                below.bit_len_exceeds(expected_bits - 1, &mut None).unwrap()
            );
            assert!(!below.exceeds_bit_width(expected_bits));
        }

        // Exact 2^512 and 2^1024 computed by repeated decimal doubling.
        let mut dec = vec![1u8];
        for exp in 1..=1024usize {
            let mut carry = 0u8;
            for digit in &mut dec {
                let v = *digit * 2 + carry;
                *digit = v % 10;
                carry = v / 10;
            }
            if carry > 0 {
                dec.push(carry);
            }
            if matches!(exp, 128 | 256 | 512 | 1024) {
                let pow_str: String = dec.iter().rev().map(|d| char::from(b'0' + d)).collect();
                let mut minus_one = dec.clone();
                for digit in &mut minus_one {
                    if *digit > 0 {
                        *digit -= 1;
                        break;
                    }
                    *digit = 9;
                }
                let max_str: String = minus_one
                    .iter()
                    .rev()
                    .map(|d| char::from(b'0' + d))
                    .collect();
                let pow = uint(&pow_str);
                let max = uint(&max_str);
                assert!(pow.exceeds_bit_width(exp), "2^{exp}");
                assert!(!pow.exceeds_bit_width(exp + 1), "2^{exp}");
                assert!(!max.exceeds_bit_width(exp), "2^{exp} - 1");
                assert!(max.exceeds_bit_width(exp - 1), "2^{exp} - 1");
            }
        }
    }

    #[test]
    fn exact_division_charges_packing_and_each_active_limb() {
        let n = uint("340282366920938463463374607431768211456");
        // 5 limbs to pack, then 5, 4, 3 and 2 on successive passes.
        let mut left = Some(19);
        assert_eq!(n.exceeds_bit_width_with_budget(128, &mut left), Some(true));
        assert_eq!(left, Some(0));
        assert_eq!(n.exceeds_bit_width_with_budget(128, &mut Some(18)), None);
        assert_eq!(n.try_clone().unwrap(), n);
    }

    #[test]
    fn from_unsigned_from_str_is_zero_and_numeric_ordering() {
        assert!(UnsignedInt::from(0u8).is_zero());
        assert!(!UnsignedInt::from(1u16).is_zero());
        assert_eq!(UnsignedInt::from(42u32).as_ref(), "42");
        assert_eq!(UnsignedInt::from(u64::MAX).to_u64(), Some(u64::MAX));
        assert_eq!(UnsignedInt::from(u128::MAX).to_u128(), Some(u128::MAX));
        assert_eq!(
            UnsignedInt::from(usize::MAX).as_str(),
            usize::MAX.to_string()
        );

        let parsed: UnsignedInt = "000123".parse().unwrap();
        assert_eq!(parsed.as_str(), "123");
        let err = "12a".parse::<UnsignedInt>().unwrap_err();
        assert_eq!(err.to_string(), "invalid unsigned base-10 integer");

        // Numeric ordering, not lexicographical.
        let mut vals = [
            uint("100"),
            uint("2"),
            uint("0"),
            uint("10"),
            uint("99999999999999999999999999999999999999999"),
            uint("100000000000000000000000000000000000000000"),
        ];
        vals.sort();
        let ordered: Vec<&str> = vals.iter().map(UnsignedInt::as_str).collect();
        assert_eq!(
            ordered,
            [
                "0",
                "2",
                "10",
                "100",
                "99999999999999999999999999999999999999999",
                "100000000000000000000000000000000000000000",
            ]
        );
    }
}
