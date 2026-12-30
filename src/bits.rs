//! Fixed-width bit vectors.

use std::cmp::Ordering;
use std::iter::repeat_n;

use num_bigint::{BigInt, BigUint, Sign};
use smallvec::SmallVec;

/// `width` bits, least significant word first.
/// Bits above `width` are always zero, so equal values have equal words.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Bits {
    width: u32,
    words: SmallVec<u64, 2>,
}

impl Bits {
    pub fn zero(width: u32) -> Self {
        Self {
            width,
            words: repeat_n(0, word_count(width)).collect(),
        }
    }

    /// The low `width` bits of `value`.
    pub fn from_u64(value: u64, width: u32) -> Self {
        let mut bits = Self::zero(width);
        bits.words[0] = value;
        bits.masked()
    }

    /// `value` modulo 2^width, with negative values in two's complement.
    pub fn from_bigint(value: &BigInt, width: u32) -> Self {
        let (sign, magnitude) = value.to_u64_digits();
        let mut bits = Self::zero(width);

        for (word, digit) in bits.words.iter_mut().zip(magnitude) {
            *word = digit;
        }

        let bits = bits.masked();

        if sign == Sign::Minus {
            Self::zero(width).sub(&bits)
        } else {
            bits
        }
    }

    pub fn from_bool(value: bool) -> Self {
        Self::from_u64(u64::from(value), 1)
    }

    /// `width` bits from `words`, least significant first, one word per 64
    /// bits. Bits above `width` are dropped.
    pub fn from_words(width: u32, words: &[u64]) -> Self {
        assert_eq!(words.len(), word_count(width), "{width} bits");
        Self {
            width,
            words: SmallVec::from(words),
        }
        .masked()
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    /// The words, least significant first, one per 64 bits.
    pub fn words(&self) -> &[u64] {
        &self.words
    }

    pub fn bit(&self, index: u32) -> bool {
        (self.words[(index / 64) as usize] >> (index % 64)) & 1 == 1
    }

    fn sign(&self) -> bool {
        self.bit(self.width - 1)
    }

    pub fn is_zero(&self) -> bool {
        self.words.iter().all(|&word| word == 0)
    }

    pub fn to_u32(&self) -> Option<u32> {
        if self.words[1..].iter().any(|&word| word != 0) {
            return None;
        }
        u32::try_from(self.words[0]).ok()
    }

    pub fn to_biguint(&self) -> BigUint {
        self.words
            .iter()
            .rev()
            .fold(BigUint::default(), |value, &word| {
                (value << 64) | BigUint::from(word)
            })
    }

    pub fn to_bigint(&self, signed: bool) -> BigInt {
        let value = BigInt::from(self.to_biguint());
        if signed && self.sign() {
            value - (BigInt::from(1) << self.width)
        } else {
            value
        }
    }

    fn masked(mut self) -> Self {
        let unused = self.words.len() as u32 * 64 - self.width;
        if unused > 0 {
            *self.words.last_mut().expect("width is at least 1") &= u64::MAX >> unused;
        }
        self
    }

    fn zip_words(&self, other: &Self, mut f: impl FnMut(u64, u64) -> u64) -> Self {
        debug_assert_eq!(self.width, other.width);
        let words = self
            .words
            .iter()
            .zip(&other.words)
            .map(|(&a, &b)| f(a, b))
            .collect();
        Self {
            width: self.width,
            words,
        }
        .masked()
    }

    pub fn not(&self) -> Self {
        Self {
            width: self.width,
            words: self.words.iter().map(|word| !word).collect(),
        }
        .masked()
    }

    pub fn and(&self, other: &Self) -> Self {
        self.zip_words(other, |a, b| a & b)
    }

    pub fn or(&self, other: &Self) -> Self {
        self.zip_words(other, |a, b| a | b)
    }

    pub fn xor(&self, other: &Self) -> Self {
        self.zip_words(other, |a, b| a ^ b)
    }

    /// Modulo 2^width.
    pub fn add(&self, other: &Self) -> Self {
        let mut carry = false;
        self.zip_words(other, |a, b| {
            let (sum, first) = a.overflowing_add(b);
            let (sum, second) = sum.overflowing_add(u64::from(carry));
            carry = first || second;
            sum
        })
    }

    /// Modulo 2^width.
    pub fn sub(&self, other: &Self) -> Self {
        let mut borrow = false;
        self.zip_words(other, |a, b| {
            let (difference, first) = a.overflowing_sub(b);
            let (difference, second) = difference.overflowing_sub(u64::from(borrow));
            borrow = first || second;
            difference
        })
    }

    /// Modulo 2^width: schoolbook multiplication, keeping only the low words.
    pub fn mul(&self, other: &Self) -> Self {
        debug_assert_eq!(self.width, other.width);
        let count = self.words.len();
        let mut words: SmallVec<u64, 2> = repeat_n(0, count).collect();
        for (i, &a) in self.words.iter().enumerate() {
            let mut carry = 0u128;
            for (j, &b) in other.words.iter().enumerate().take(count - i) {
                let product = u128::from(a) * u128::from(b) + u128::from(words[i + j]) + carry;
                words[i + j] = product as u64;
                carry = product >> 64;
            }
        }
        Self {
            width: self.width,
            words,
        }
        .masked()
    }

    /// `self / other`, rounded toward zero. `other` must be nonzero.
    pub fn div(&self, other: &Self, signed: bool) -> Self {
        Self::from_bigint(
            &(self.to_bigint(signed) / other.to_bigint(signed)),
            self.width,
        )
    }

    /// The remainder of `self / other`, with the sign of `self`. `other` must be nonzero.
    pub fn rem(&self, other: &Self, signed: bool) -> Self {
        Self::from_bigint(
            &(self.to_bigint(signed) % other.to_bigint(signed)),
            self.width,
        )
    }

    pub fn count_ones(&self) -> u32 {
        self.words.iter().map(|word| word.count_ones()).sum()
    }

    pub fn lt_unsigned(&self, other: &Self) -> bool {
        self.words.iter().rev().cmp(other.words.iter().rev()) == Ordering::Less
    }

    /// Two's complement values with the same sign order like unsigned ones.
    pub fn lt_signed(&self, other: &Self) -> bool {
        match (self.sign(), other.sign()) {
            (true, false) => true,
            (false, true) => false,
            _ => self.lt_unsigned(other),
        }
    }

    /// Zero- or sign-extends to `width >= self.width()` bits.
    pub fn extend(&self, width: u32, signed: bool) -> Self {
        let mut bits = Self::zero(width);
        bits.words[..self.words.len()].copy_from_slice(&self.words);
        if signed && self.sign() {
            if !self.width.is_multiple_of(64) {
                bits.words[(self.width / 64) as usize] |= u64::MAX << (self.width % 64);
            }
            for word in &mut bits.words[word_count(self.width)..] {
                *word = u64::MAX;
            }
        }
        bits.masked()
    }

    /// Bits `lo .. lo + width`. Bits past the top read as zero.
    pub fn slice(&self, lo: u32, width: u32) -> Self {
        let shift = (lo / 64) as usize;
        let offset = lo % 64;
        let mut bits = Self::zero(width);
        for (index, word) in bits.words.iter_mut().enumerate() {
            let low = self.words.get(index + shift).copied().unwrap_or(0);
            let high = self.words.get(index + shift + 1).copied().unwrap_or(0);
            *word = if offset == 0 {
                low
            } else {
                (low >> offset) | (high << (64 - offset))
            };
        }
        bits.masked()
    }

    /// Requires `amount < width`.
    pub fn shl(&self, amount: u32) -> Self {
        debug_assert!(amount < self.width);
        let shift = (amount / 64) as usize;
        let offset = amount % 64;
        let mut bits = Self::zero(self.width);
        for index in shift..bits.words.len() {
            let low = self.words[index - shift];
            let lower = if index > shift {
                self.words[index - shift - 1]
            } else {
                0
            };
            bits.words[index] = if offset == 0 {
                low
            } else {
                (low << offset) | (lower >> (64 - offset))
            };
        }
        bits.masked()
    }

    /// Requires `amount < width`.
    pub fn lshr(&self, amount: u32) -> Self {
        debug_assert!(amount < self.width);
        self.slice(amount, self.width)
    }

    /// Requires `amount < width`. The surviving top bits, sign-extended back.
    pub fn ashr(&self, amount: u32) -> Self {
        debug_assert!(amount < self.width);
        self.slice(amount, self.width - amount)
            .extend(self.width, true)
    }

    /// The bits in the opposite order.
    pub fn reverse(&self) -> Self {
        let padded = self.words.len() as u32 * 64;
        let words = self
            .words
            .iter()
            .rev()
            .map(|word| word.reverse_bits())
            .collect();
        Self {
            width: padded,
            words,
        }
        .slice(padded - self.width, self.width)
    }

    /// Sets bits `lo .. lo + value.width()` to `value`. Requires them to be in range.
    pub fn set_slice(&mut self, lo: u32, value: &Self) {
        assert!(lo + value.width <= self.width, "a slice past the top");
        for (index, &word) in value.words.iter().enumerate() {
            let at = lo + 64 * index as u32;
            let width = (value.width - 64 * index as u32).min(64);
            let mask = u64::MAX >> (64 - width);
            let (target, offset) = ((at / 64) as usize, at % 64);
            let low = &mut self.words[target];
            *low = (*low & !(mask << offset)) | (word << offset);
            if offset + width > 64 {
                let high = &mut self.words[target + 1];
                let spill = 64 - offset;
                *high = (*high & !(mask >> spill)) | (word >> spill);
            }
        }
    }

    /// `self`, `count` times, one after another.
    pub fn repeat(&self, count: u32) -> Self {
        let mut repeated = Self::zero(self.width * count);
        for index in 0..count {
            repeated.set_slice(index * self.width, self);
        }
        repeated
    }

    /// `high` above `low`.
    pub fn concat(high: &Self, low: &Self) -> Self {
        let width = high.width + low.width;
        let high = high.extend(width, false).shl(low.width);
        low.extend(width, false).or(&high)
    }
}

fn word_count(width: u32) -> usize {
    width.div_ceil(64) as usize
}

/// Whether `value` is representable in `width` bits.
pub fn fits(value: &BigInt, width: u32, signed: bool) -> bool {
    let width = u64::from(width);
    match (value.sign(), signed) {
        (Sign::Minus, false) => false,
        (Sign::Minus, true) => (-value - BigInt::from(1)).bits() < width,
        (_, false) => value.bits() <= width,
        (_, true) => value.bits() < width,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_lays_copies_side_by_side() {
        for width in [1, 7, 63, 64, 65, 130] {
            let value = Bits::from_bigint(&BigInt::from(0x5a5a_5a5a_5a5a_5a5a_5a5a_u128), width);
            for count in [1, 2, 3, 5] {
                let repeated = value.repeat(count);
                assert_eq!(repeated.width(), width * count);
                for index in 0..count {
                    assert_eq!(
                        repeated.slice(index * width, width),
                        value,
                        "copy {index} of {count}, {width} bits wide"
                    );
                }
            }
        }
    }

    #[test]
    fn set_slice_writes_only_its_range() {
        for width in [1, 7, 63, 64, 65, 130] {
            for lo in [0, 1, 37, 63, 64, 100] {
                let mut bits = Bits::zero(lo + width + 70).not();
                let value =
                    Bits::from_bigint(&BigInt::from(0x5a5a_5a5a_5a5a_5a5a_5a5a_u128), width);
                bits.set_slice(lo, &value);
                assert_eq!(bits.slice(lo, width), value, "width {width} at {lo}");
                if lo > 0 {
                    assert_eq!(
                        bits.slice(0, lo),
                        Bits::zero(lo).not(),
                        "width {width} at {lo}"
                    );
                }
                let above = bits.width() - lo - width;
                assert_eq!(
                    bits.slice(lo + width, above),
                    Bits::zero(above).not(),
                    "width {width} at {lo}"
                );
            }
        }
    }

    fn power(exponent: u32) -> BigInt {
        BigInt::from(1) << exponent
    }

    /// Edge values for `width`, each in `0 .. 2^width`.
    fn samples(width: u32) -> Vec<BigInt> {
        let modulus = power(width);
        [
            BigInt::from(0),
            BigInt::from(1),
            BigInt::from(2),
            power(width - 1) - 1,
            power(width - 1),
            &modulus - 1,
            &modulus - 2,
            BigInt::from(0x1234_5678_9abc_def0_u64),
            BigInt::from(u64::MAX),
            power(64),
        ]
        .into_iter()
        .map(|value| ((value % &modulus) + &modulus) % &modulus)
        .collect()
    }

    #[test]
    fn arithmetic_matches_integers_modulo_the_width() {
        for width in [1, 7, 63, 64, 65, 100, 128, 129] {
            let wrap = |value: BigInt| Bits::from_bigint(&value, width);
            for a in &samples(width) {
                for b in &samples(width) {
                    let (x, y) = (wrap(a.clone()), wrap(b.clone()));
                    let context = format!("width {width}: {a} and {b}");

                    assert_eq!(x.to_bigint(false), *a, "{context}");
                    assert_eq!(x.add(&y), wrap(a + b), "{context}");
                    assert_eq!(x.sub(&y), wrap(a - b), "{context}");
                    assert_eq!(x.mul(&y), wrap(a * b), "{context}");
                    assert_eq!(x.and(&y), wrap(a & b), "{context}");
                    assert_eq!(x.lt_unsigned(&y), a < b, "{context}");
                    assert_eq!(
                        x.lt_signed(&y),
                        x.to_bigint(true) < y.to_bigint(true),
                        "{context}"
                    );
                }
            }
        }
    }

    #[test]
    fn division_matches_integers_modulo_the_width() {
        let width = 8;
        let wrap = |value: BigInt| Bits::from_bigint(&value, width);
        for a in &samples(width) {
            for b in samples(width).iter().filter(|b| b.sign() != Sign::NoSign) {
                let (x, y) = (wrap(a.clone()), wrap(b.clone()));
                let context = format!("{a} and {b}");

                assert_eq!(x.div(&y, false), wrap(a / b), "{context}");
                assert_eq!(x.rem(&y, false), wrap(a % b), "{context}");

                let (a, b) = (x.to_bigint(true), y.to_bigint(true));
                assert_eq!(x.div(&y, true), wrap(&a / &b), "signed {context}");
                assert_eq!(x.rem(&y, true), wrap(&a % &b), "signed {context}");
            }
        }
    }

    #[test]
    fn shifts_slices_and_extensions_cross_word_boundaries() {
        let width = 130;
        let value = power(129) | power(64) | BigInt::from(5);
        let x = Bits::from_bigint(&value, width);
        let wrap = |value: BigInt| Bits::from_bigint(&value, width);

        for amount in [0, 1, 63, 64, 65, 127, 129] {
            assert_eq!(x.shl(amount), wrap(&value << amount), "<< {amount}");
            assert_eq!(x.lshr(amount), wrap(&value >> amount), ">> {amount}");
            assert_eq!(
                x.ashr(amount),
                wrap(x.to_bigint(true) >> amount),
                ">>> {amount}"
            );
        }

        let low_ten = (&value >> 60) & (power(10) - 1);
        assert_eq!(x.slice(60, 10), Bits::from_bigint(&low_ten, 10));
        assert_eq!(x.extend(200, false).to_bigint(false), value);
        assert_eq!(x.extend(200, true).to_bigint(true), x.to_bigint(true));
        assert_eq!(
            Bits::concat(&x, &Bits::from_u64(3, 2)).to_bigint(false),
            (&value << 2) | BigInt::from(3)
        );
    }

    #[test]
    fn reverse_mirrors_every_bit() {
        for width in [1, 5, 63, 64, 65, 130] {
            assert_eq!(
                Bits::from_u64(1, width).reverse(),
                Bits::from_bigint(&power(width - 1), width),
                "width {width}"
            );
        }
        assert_eq!(
            Bits::from_u64(0b10110, 5).reverse(),
            Bits::from_u64(0b01101, 5)
        );
    }

    #[test]
    fn fits_checks_both_ends_of_the_range() {
        assert!(fits(&BigInt::from(15), 4, false));
        assert!(!fits(&BigInt::from(16), 4, false));
        assert!(!fits(&BigInt::from(-1), 4, false));
        assert!(fits(&BigInt::from(-8), 4, true));
        assert!(!fits(&BigInt::from(-9), 4, true));
        assert!(fits(&BigInt::from(7), 4, true));
        assert!(!fits(&BigInt::from(8), 4, true));
        assert!(fits(&(power(100) - 1), 100, false));
        assert!(!fits(&power(100), 100, false));
    }
}
